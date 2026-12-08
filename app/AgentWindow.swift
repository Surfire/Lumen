import AppKit
import SwiftUI

// MARK: - Dedicated Persistent macOS AI Window Controller

@MainActor
final class AgentWindowController: NSObject, NSWindowDelegate {
    private var window: NSWindow?
    private let store: AgentStore
    private let openSettings: () -> Void
    private let chineseProvider: () -> Bool

    init(store: AgentStore, openSettings: @escaping () -> Void, chinese: @escaping () -> Bool) {
        self.store = store
        self.openSettings = openSettings
        self.chineseProvider = chinese
    }

    var isVisible: Bool { window?.isVisible == true }

    func show(initialPrompt: String? = nil, workspace: String? = nil) {
        store.refreshAll()
        if let workspace, !workspace.isEmpty, store.activeSessionID == nil {
            store.workspaceDir = workspace
        }
        if window == nil {
            let win = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 960, height: 690),
                styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            win.minSize = NSSize(width: 700, height: 500)
            win.title = L10n.t("agent.window_title")
            win.titlebarAppearsTransparent = true
            win.isReleasedWhenClosed = false
            win.delegate = self
            win.center()
            win.contentView = NSHostingView(rootView: AgentWorkspaceView(
                store: store,
                chinese: chineseProvider(),
                openSettings: openSettings
            ))
            window = win
        }
        guard let window else { return }
        window.title = L10n.t("agent.window_title")
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        if let initialPrompt, !initialPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            store.startNewSession(workspace: workspace)
            store.sendMessage(overridePrompt: initialPrompt)
        }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        // Hide rather than destroy so long-running tasks (e.g. brew install) continue cleanly.
        sender.orderOut(nil)
        return false
    }
}

// MARK: - Conversation Turn Grouping (separates Thinking + Tool Steps cleanly from Final Answer)

struct AgentConversationTurn: Identifiable {
    let id: String
    let userMessage: AgentStoredMessage?
    let thinkingBlocks: [String]
    let toolRuns: [AgentStoredToolRun]
    let finalAnswers: [AgentStoredMessage]

    var hasProcessDetails: Bool {
        !thinkingBlocks.isEmpty || !toolRuns.isEmpty
    }
}

private func extractStoredThinking(from contextJSON: String?) -> String? {
    guard let contextJSON, let data = contextJSON.data(using: .utf8),
          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let thinking = obj["thinking"] as? String else { return nil }
    let trimmed = thinking.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.isEmpty ? nil : trimmed
}

func groupConversationTurns(
    messages: [AgentStoredMessage],
    toolRuns: [AgentStoredToolRun]
) -> [AgentConversationTurn] {
    let runsByMessage = Dictionary(grouping: toolRuns, by: { $0.message_id ?? -1 })
    var turns: [AgentConversationTurn] = []

    var curUser: AgentStoredMessage? = nil
    var curThinking: [String] = []
    var curTools: [AgentStoredToolRun] = []
    var curFinals: [AgentStoredMessage] = []

    func flush() {
        if curUser != nil || !curThinking.isEmpty || !curTools.isEmpty || !curFinals.isEmpty {
            let tid = curUser.map { "u_\($0.id)" }
                ?? curFinals.first.map { "a_\($0.id)" }
                ?? "turn_\(turns.count)"
            turns.append(AgentConversationTurn(
                id: tid,
                userMessage: curUser,
                thinkingBlocks: curThinking,
                toolRuns: curTools,
                finalAnswers: curFinals
            ))
        }
        curUser = nil
        curThinking = []
        curTools = []
        curFinals = []
    }

    for msg in messages {
        if msg.role == "user" {
            flush()
            curUser = msg
        } else if msg.role == "assistant" {
            let attachedRuns = runsByMessage[msg.id] ?? []
            if !attachedRuns.isEmpty {
                curTools.append(contentsOf: attachedRuns)
            }
            if let ctxThinking = extractStoredThinking(from: msg.context_json) {
                curThinking.append(ctxThinking)
            }
            // Only intermediate tool-calling steps carry `tool_calls_json`.
            // Promoted launcher QA turns attach their `tool_runs` directly to the final assistant message
            // (which has `tool_calls_json == nil`), so their content MUST still render as the final answer.
            let trimmedCalls = msg.tool_calls_json?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let isToolCallStep = !trimmedCalls.isEmpty && trimmedCalls != "[]"
            let trimmedContent = msg.content.trimmingCharacters(in: .whitespacesAndNewlines)
            if isToolCallStep {
                // Intermediate step chatter belongs inside the collapsible process card, never as a final answer bubble.
                if !trimmedContent.isEmpty {
                    curThinking.append(trimmedContent)
                }
            } else if !trimmedContent.isEmpty {
                curFinals.append(msg)
            }
        }
    }
    flush()
    return turns
}

// MARK: - SwiftUI Workspace View

@MainActor
struct AgentWorkspaceView: View {
    @ObservedObject var store: AgentStore
    let chinese: Bool
    let openSettings: () -> Void
    @State private var showSidebar = true
    @State private var renamingSessionID: String?
    @State private var renameDraft = ""

    private var groupedTurns: [AgentConversationTurn] {
        groupConversationTurns(messages: store.messages, toolRuns: store.toolRuns)
    }

    var body: some View {
        HStack(spacing: 0) {
            if showSidebar {
                sidebar
                    .frame(width: 248)
                Divider()
            }
            mainArea
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .onAppear { store.refreshAll() }
    }

    // MARK: - Sidebar

    private var sidebar: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Text(L10n.t("agent.window_title"))
                    .font(.system(size: 13.5, weight: .semibold))
                    .lineLimit(1)
                Spacer()
                Button {
                    store.sidebarTab = .sessions
                    store.startNewSession()
                } label: {
                    Image(systemName: "square.and.pencil")
                        .font(.system(size: 13))
                }
                .buttonStyle(.borderless)
                .help(L10n.t("agent.new_session"))
                .accessibilityIdentifier("agent-new-session")
            }
            .padding(.horizontal, 12)
            .padding(.top, 34)
            .padding(.bottom, 8)

            Picker("", selection: $store.sidebarTab) {
                Text(L10n.t("agent.tab_sessions")).tag(AgentStore.SidebarTab.sessions)
                Text(L10n.t("agent.tab_memory")).tag(AgentStore.SidebarTab.memory)
                Text(L10n.t("agent.tab_skills")).tag(AgentStore.SidebarTab.skills)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 10)
            .padding(.bottom, 8)

            switch store.sidebarTab {
            case .sessions:
                sessionsSidebar
            case .memory:
                memorySidebar
            case .skills:
                skillsSidebar
            }
        }
        .background(Color.primary.opacity(0.025))
    }

    private var sessionsSidebar: some View {
        VStack(spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                TextField(L10n.t("agent.search_sessions"), text: $store.searchQuery)
                    .textFieldStyle(.plain)
                    .font(.system(size: 12))
                    .onChange(of: store.searchQuery) { _, _ in store.loadSessions() }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 7))
            .padding(.horizontal, 10)

            if store.sessions.isEmpty {
                VStack(spacing: 6) {
                    Spacer()
                    Text(L10n.t("agent.no_sessions"))
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                    Spacer()
                }
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 3) {
                        ForEach(store.sessions) { session in
                            sessionRow(session)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                }
            }
        }
    }

    private func sessionRow(_ session: AgentSessionSummary) -> some View {
        let isSelected = store.activeSessionID == session.id
        return Group {
            if renamingSessionID == session.id {
                HStack(spacing: 4) {
                    TextField("", text: $renameDraft)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12))
                        .onSubmit {
                            store.renameSession(session.id, title: renameDraft)
                            renamingSessionID = nil
                        }
                    Button("OK") {
                        store.renameSession(session.id, title: renameDraft)
                        renamingSessionID = nil
                    }
                    .controlSize(.small)
                }
                .padding(6)
            } else {
                Button {
                    store.selectSession(session.id)
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 4) {
                            if session.pinned {
                                Image(systemName: "pin.fill")
                                    .font(.system(size: 9))
                                    .foregroundStyle(.orange)
                            }
                            Text(verbatim: session.title)
                                .font(.system(size: 12.5, weight: isSelected ? .semibold : .medium))
                                .lineLimit(1)
                            Spacer(minLength: 4)
                        }
                        if let preview = session.preview, !preview.isEmpty {
                            Text(verbatim: preview)
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        isSelected ? Color.accentColor.opacity(0.16) : Color.clear,
                        in: RoundedRectangle(cornerRadius: 7)
                    )
                }
                .buttonStyle(.plain)
                .contextMenu {
                    Button(session.pinned ? L10n.t("agent.unpin") : L10n.t("agent.pin")) {
                        store.togglePin(session)
                    }
                    Button(L10n.t("agent.rename")) {
                        renameDraft = session.title
                        renamingSessionID = session.id
                    }
                    Button(L10n.t("agent.export_markdown")) {
                        if let md = store.exportSessionMarkdown(session.id) {
                            _ = ClipboardManager.writeInternalString(md, to: .general)
                        }
                    }
                    Divider()
                    Button(L10n.t("agent.delete"), role: .destructive) {
                        store.deleteSession(session.id)
                    }
                }
            }
        }
    }

    private var memorySidebar: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(L10n.t("agent.memory_hint"))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            TextEditor(text: $store.memoryDraft)
                .font(.system(size: 12, design: .monospaced))
                .padding(4)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).stroke(Color.primary.opacity(0.08)))

            HStack {
                Text("\(store.memoryDraft.utf8.count) / \(store.memoryMaxBytes) B")
                    .font(.system(size: 10.5, design: .monospaced))
                    .foregroundStyle(.secondary)
                Spacer()
                if store.memorySavedNotice {
                    Text(L10n.t("agent.saved"))
                        .font(.system(size: 11))
                        .foregroundStyle(.green)
                }
                Button(L10n.t("agent.save_memory")) { store.saveMemory() }
                    .controlSize(.small)
                    .buttonStyle(.borderedProminent)
            }
        }
        .padding(10)
    }

    private var skillsSidebar: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(L10n.t("agent.skills_hint"))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 10)

            if store.skills.isEmpty {
                Spacer()
                Text(L10n.t("agent.no_skills"))
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                Spacer()
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(store.skills) { skill in
                            let active = store.activeSkillSlug == skill.slug
                            HStack {
                                Button {
                                    store.activeSkillSlug = active ? nil : skill.slug
                                } label: {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(verbatim: "/\(skill.slug) · \(skill.title)")
                                            .font(.system(size: 12, weight: .medium))
                                            .lineLimit(1)
                                        if !skill.description.isEmpty {
                                            Text(verbatim: skill.description)
                                                .font(.system(size: 10.5))
                                                .foregroundStyle(.secondary)
                                                .lineLimit(2)
                                        }
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .buttonStyle(.plain)
                                Button(role: .destructive) {
                                    store.deleteSkill(skill.slug)
                                } label: {
                                    Image(systemName: "trash")
                                        .font(.system(size: 11))
                                }
                                .buttonStyle(.borderless)
                            }
                            .padding(7)
                            .background(
                                active ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.03),
                                in: RoundedRectangle(cornerRadius: 7)
                            )
                        }
                    }
                    .padding(.horizontal, 8)
                }
            }
        }
        .padding(.vertical, 4)
    }

    // MARK: - Main Conversation Area

    private var mainArea: some View {
        VStack(spacing: 0) {
            // Top Toolbar
            HStack(spacing: 10) {
                Button {
                    showSidebar.toggle()
                } label: {
                    Image(systemName: "sidebar.left")
                }
                .buttonStyle(.borderless)

                Button {
                    pickWorkspaceDirectory()
                } label: {
                    Label(URL(fileURLWithPath: store.workspaceDir).lastPathComponent, systemImage: "folder")
                        .font(.system(size: 12, weight: .medium))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color.primary.opacity(0.06), in: Capsule())
                }
                .buttonStyle(.plain)
                .help(store.workspaceDir)

                if let slug = store.activeSkillSlug {
                    HStack(spacing: 4) {
                        Text("/\(slug)")
                            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                        Button { store.activeSkillSlug = nil } label: {
                            Image(systemName: "xmark.circle.fill").font(.system(size: 10))
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Color.accentColor.opacity(0.14), in: Capsule())
                }

                Spacer()

                Menu {
                    ForEach(AgentStore.ApprovalPolicy.allCases) { policy in
                        Button {
                            store.approvalPolicy = policy
                        } label: {
                            HStack {
                                Label(L10n.t(policy.labelKey), systemImage: policy.symbol)
                                if store.approvalPolicy == policy {
                                    Image(systemName: "checkmark")
                                }
                            }
                        }
                    }
                } label: {
                    Label(L10n.t(store.approvalPolicy.labelKey), systemImage: store.approvalPolicy.symbol)
                        .font(.system(size: 11.5, weight: .medium))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(
                            store.approvalPolicy == .autoAll
                                ? Color.orange.opacity(0.14)
                                : Color.primary.opacity(0.06),
                            in: Capsule()
                        )
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .help(L10n.t("agent.policy_help"))
                .accessibilityIdentifier("agent-approval-policy")

                Button {
                    openSettings()
                } label: {
                    Image(systemName: "gearshape")
                }
                .buttonStyle(.borderless)
                .help(L10n.t("agent.provider_settings"))
            }
            .padding(.horizontal, 14)
            .padding(.top, 10)
            .padding(.bottom, 8)

            Divider()

            // Message Timeline
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 18) {
                        if groupedTurns.isEmpty && store.streamingText.isEmpty && store.liveTools.isEmpty && store.streamingThinking.isEmpty {
                            emptyState
                        } else {
                            ForEach(groupedTurns) { turn in
                                turnView(turn)
                            }
                            if store.isRunning || !store.liveTools.isEmpty || !store.streamingThinking.isEmpty || !store.streamingText.isEmpty {
                                liveTurnView
                            }
                        }
                        Color.clear.frame(height: 1).id("bottom-anchor")
                    }
                    .padding(.horizontal, 22)
                    .padding(.vertical, 18)
                }
                .onChange(of: store.streamingText) { _, _ in
                    proxy.scrollTo("bottom-anchor", anchor: .bottom)
                }
                .onChange(of: store.liveTools.count) { _, _ in
                    proxy.scrollTo("bottom-anchor", anchor: .bottom)
                }
                .onChange(of: store.messages.count) { _, _ in
                    proxy.scrollTo("bottom-anchor", anchor: .bottom)
                }
            }

            if let err = store.errorBanner {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                    Text(verbatim: err).font(.system(size: 12)).lineLimit(2)
                    Spacer()
                    Button(L10n.t("agent.provider_settings"), action: openSettings)
                        .controlSize(.small)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(Color.red.opacity(0.09))
            } else if let notice = store.statusBanner {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                    Text(verbatim: notice).font(.system(size: 12)).lineLimit(2)
                    Spacer()
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(Color.green.opacity(0.09))
            }

            if let approval = store.pendingApproval {
                approvalCard(approval)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
            }

            Divider()

            composerBar
        }
    }

    // MARK: - Composer with Model & Thinking Level Pickers

    private var composerBar: some View {
        VStack(spacing: 8) {
            TextField(L10n.t("agent.composer_placeholder"), text: $store.composerText, axis: .vertical)
                .lineLimit(1...6)
                .textFieldStyle(.plain)
                .font(.system(size: 13.5))
                .onSubmit {
                    if !NSEvent.modifierFlags.contains(.shift) {
                        store.sendMessage()
                    }
                }
                .accessibilityIdentifier("agent-composer")

            HStack(spacing: 8) {
                providerModelMenu
                thinkingLevelMenu
                Spacer()
                if store.isRunning {
                    Button {
                        store.cancelActiveRun()
                    } label: {
                        Label(L10n.t("agent.stop"), systemImage: "stop.fill")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.red)
                    .controlSize(.small)
                    .accessibilityIdentifier("agent-stop")
                } else {
                    Button {
                        store.sendMessage()
                    } label: {
                        Label(L10n.t("agent.send"), systemImage: "arrow.up.circle.fill")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(store.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("agent-send")
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color.primary.opacity(0.11)))
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private var providerModelMenu: some View {
        Menu {
            if store.availableProviders.isEmpty {
                Button(L10n.t("agent.configure_provider_hint"), action: openSettings)
            } else {
                ForEach(store.availableProviders, id: \.id) { prov in
                    let isSelectedProv = (store.activeProviderRecord?.id == prov.id)
                    let models = store.discoveredModelsByProvider[prov.id] ?? []
                    if models.count > 1 {
                        Menu {
                            Button {
                                store.selectProvider(prov.id, model: nil)
                            } label: {
                                HStack {
                                    Text(verbatim: "\(prov.model) (\(L10n.t("agent.model_default")))")
                                    if isSelectedProv && store.selectedModelOverride == nil {
                                        Image(systemName: "checkmark")
                                    }
                                }
                            }
                            Divider()
                            ForEach(models, id: \.self) { modelID in
                                Button {
                                    store.selectProvider(prov.id, model: modelID)
                                } label: {
                                    HStack {
                                        Text(verbatim: modelID)
                                        if isSelectedProv && store.selectedModelOverride == modelID {
                                            Image(systemName: "checkmark")
                                        }
                                    }
                                }
                            }
                        } label: {
                            HStack {
                                Text(verbatim: "\(prov.name) · \(prov.model)")
                                if isSelectedProv { Image(systemName: "checkmark") }
                            }
                        }
                    } else {
                        Button {
                            store.selectProvider(prov.id, model: nil)
                        } label: {
                            HStack {
                                Text(verbatim: "\(prov.name) · \(prov.model)")
                                if isSelectedProv { Image(systemName: "checkmark") }
                            }
                        }
                    }
                }
                if let active = store.activeProviderRecord,
                   let models = store.discoveredModelsByProvider[active.id],
                   models.count > 1 {
                    Divider()
                    Section(L10n.t("agent.models_section")) {
                        ForEach(models.prefix(20), id: \.self) { modelID in
                            Button {
                                store.selectProvider(active.id, model: modelID)
                            } label: {
                                HStack {
                                    Text(verbatim: modelID)
                                    let effectiveModel = store.selectedModelOverride ?? active.model
                                    if effectiveModel == modelID {
                                        Image(systemName: "checkmark")
                                    }
                                }
                            }
                        }
                    }
                }
                Divider()
                Button {
                    store.refreshModelsForCurrentProvider()
                } label: {
                    Label(L10n.t("agent.refresh_models"), systemImage: "arrow.clockwise")
                }
                Button {
                    openSettings()
                } label: {
                    Label(L10n.t("agent.provider_settings"), systemImage: "slider.horizontal.3")
                }
            }
        } label: {
            HStack(spacing: 4) {
                if store.fetchingModels {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: "cpu")
                        .font(.system(size: 11))
                }
                Text(verbatim: store.currentProviderLabel)
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .foregroundStyle(.secondary)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(Color.primary.opacity(0.055), in: Capsule())
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help(L10n.t("agent.select_model"))
        .accessibilityIdentifier("agent-model-picker")
    }

    private var thinkingLevelMenu: some View {
        Menu {
            ForEach(AgentStore.ThinkingLevel.allCases) { level in
                Button {
                    store.thinkingLevel = level
                } label: {
                    HStack {
                        Text(L10n.t(level.labelKey))
                        if store.thinkingLevel == level {
                            Image(systemName: "checkmark")
                        }
                    }
                }
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: store.thinkingLevel == .off ? "bolt" : "brain")
                    .font(.system(size: 11))
                Text(L10n.t(store.thinkingLevel.labelKey))
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
            }
            .foregroundStyle(store.thinkingLevel == .off ? Color.secondary : Color.primary.opacity(0.82))
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(
                store.thinkingLevel == .high
                    ? Color.accentColor.opacity(0.14)
                    : Color.primary.opacity(0.055),
                in: Capsule()
            )
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help(L10n.t("agent.thinking_help"))
        .accessibilityIdentifier("agent-thinking-picker")
    }

    // MARK: - Timeline Views

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L10n.t("agent.welcome_title"))
                .font(.system(size: 19, weight: .semibold))
            Text(L10n.t("agent.welcome_subtitle"))
                .font(.system(size: 13.5))
                .foregroundStyle(.secondary)
                .lineSpacing(4)
            HStack(spacing: 8) {
                quickSuggestion(L10n.t("agent.suggest_inspect"))
                quickSuggestion(L10n.t("agent.suggest_search"))
                quickSuggestion(L10n.t("agent.suggest_install"))
            }
            .padding(.top, 6)
        }
        .padding(.top, 36)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func quickSuggestion(_ text: String) -> some View {
        Button {
            store.sendMessage(overridePrompt: text)
        } label: {
            Text(verbatim: text)
                .font(.system(size: 12))
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func turnView(_ turn: AgentConversationTurn) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let userMsg = turn.userMessage {
                HStack {
                    Spacer(minLength: 64)
                    Text(verbatim: userMsg.content)
                        .textSelection(.enabled)
                        .font(.system(size: 13.5))
                        .lineSpacing(3.5)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .background(Color.accentColor.opacity(0.16), in: RoundedRectangle(cornerRadius: 12))
                }
            }

            if turn.hasProcessDetails {
                AgentProcessDisclosureCard(
                    thinkingBlocks: turn.thinkingBlocks,
                    storedTools: turn.toolRuns,
                    liveTools: [],
                    isRunning: false,
                    onRestoreBackup: { store.restoreBackup(toolRunID: $0) }
                )
            }

            ForEach(turn.finalAnswers) { answerMsg in
                assistantBubble(answerMsg.content, streaming: false)
            }
        }
    }

    private var liveTurnView: some View {
        VStack(alignment: .leading, spacing: 10) {
            let liveThinking = store.streamingThinking.trimmingCharacters(in: .whitespacesAndNewlines)
            if store.isRunning || !store.liveTools.isEmpty || !liveThinking.isEmpty {
                AgentProcessDisclosureCard(
                    thinkingBlocks: liveThinking.isEmpty ? [] : [liveThinking],
                    storedTools: [],
                    liveTools: store.liveTools,
                    isRunning: store.isRunning,
                    onRestoreBackup: { store.restoreBackup(toolRunID: $0) }
                )
            }
            if !store.streamingText.isEmpty {
                assistantBubble(store.streamingText, streaming: true)
            }
        }
    }

    private func assistantBubble(_ text: String, streaming: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Label("Lumen AI", systemImage: "sparkles")
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                if streaming {
                    ProgressView().controlSize(.mini)
                }
                Spacer()
                if !streaming {
                    Button {
                        _ = ClipboardManager.writeInternalString(text, to: .general)
                    } label: {
                        Image(systemName: "doc.on.doc")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.borderless)
                    .help(L10n.t("agent.copy_reply"))
                }
            }
            AgentMarkdownView(markdown: text)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color.primary.opacity(0.06), lineWidth: 1))
    }

    private func approvalCard(_ prompt: AgentApprovalPrompt) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                AgentRiskBadge(level: prompt.risk_level)
                Text(verbatim: prompt.title)
                    .font(.system(size: 13, weight: .semibold))
                Spacer()
                if let secs = prompt.timeout_secs {
                    Text("\(secs)s")
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }

            if let cmd = prompt.command_preview {
                VStack(alignment: .leading, spacing: 3) {
                    if let cwd = prompt.cwd {
                        Text("cwd: \(cwd)")
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                    Text(verbatim: cmd)
                        .font(.system(size: 12, design: .monospaced))
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                }
            }

            if let diff = prompt.diff_preview {
                ScrollView {
                    Text(verbatim: diff)
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 160)
                .padding(8)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
            }

            HStack(spacing: 8) {
                if prompt.tool_name == "run_shell" {
                    Button(L10n.t("agent.open_in_terminal")) {
                        store.openApprovalCommandInTerminal()
                    }
                    .controlSize(.small)
                    if store.terminalHandoffCopied || prompt.requires_terminal_handoff {
                        Button(L10n.t("agent.ran_in_terminal_verify")) {
                            store.submitApproval("ran_in_terminal")
                        }
                        .controlSize(.small)
                    }
                }
                Spacer()
                Button(L10n.t("agent.deny"), role: .destructive) {
                    store.submitApproval("deny")
                }
                .controlSize(.small)
                .accessibilityIdentifier("agent-approve-deny")

                if !prompt.requires_terminal_handoff {
                    Button(L10n.t("agent.allow_session")) {
                        store.submitApproval("allow_session")
                    }
                    .controlSize(.small)
                    .accessibilityIdentifier("agent-approve-session")
                }

                Button(L10n.t("agent.allow_once")) {
                    store.submitApproval("allow_once")
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .accessibilityIdentifier("agent-approve-allow")
            }
        }
        .padding(12)
        .background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.orange.opacity(0.35), lineWidth: 1))
    }

    private func pickWorkspaceDirectory() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.directoryURL = URL(fileURLWithPath: store.workspaceDir)
        if panel.runModal() == .OK, let url = panel.url {
            store.workspaceDir = url.path
        }
    }
}

// MARK: - Collapsible Process Card (Thinking + Tool Execution Steps)

@MainActor
private struct AgentProcessDisclosureCard: View {
    let thinkingBlocks: [String]
    let storedTools: [AgentStoredToolRun]
    let liveTools: [LiveToolActivity]
    let isRunning: Bool
    let onRestoreBackup: (String) -> Void
    @State private var expanded = false

    private var totalToolCount: Int { storedTools.count + liveTools.count }
    private var totalDurationMs: UInt64 {
        storedTools.reduce(0) { $0 + $1.duration_ms } + liveTools.reduce(0) { $0 + $1.durationMs }
    }
    private var hasBackup: Bool {
        storedTools.contains { $0.backup_path != nil } || liveTools.contains { $0.backupPath != nil }
    }

    private var summaryTitle: String {
        if isRunning {
            if let active = liveTools.last(where: { $0.status == "running" }) {
                return "\(L10n.t("agent.running_step")) \(active.toolName)…"
            }
            if !thinkingBlocks.isEmpty {
                return L10n.t("agent.thinking_live")
            }
            return L10n.t("agent.working_live")
        }
        if totalToolCount > 0 && !thinkingBlocks.isEmpty {
            return L10n.t("agent.process_thinking_and_tools", ["count": "\(totalToolCount)"])
        } else if totalToolCount > 0 {
            return L10n.t("agent.process_tools_only", ["count": "\(totalToolCount)"])
        } else {
            return L10n.t("agent.process_thinking_only")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.16)) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: 7) {
                    if isRunning {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: totalToolCount > 0 ? "wrench.and.screwdriver" : "brain")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }
                    Text(verbatim: summaryTitle)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    if totalDurationMs > 0 && !isRunning {
                        Text(formatDuration(totalDurationMs))
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(.tertiary)
                    }
                    if hasBackup {
                        Text(L10n.t("agent.backup_available"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(.orange)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(Color.orange.opacity(0.12), in: Capsule())
                    }
                    Spacer()
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.tertiary)
                }
                .padding(.horizontal, 11)
                .padding(.vertical, 7)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if expanded {
                Divider().opacity(0.35)
                VStack(alignment: .leading, spacing: 8) {
                    if !thinkingBlocks.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Label(L10n.t("agent.thinking_label"), systemImage: "brain")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(.secondary)
                            Text(verbatim: thinkingBlocks.joined(separator: "\n\n"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(.secondary)
                                .lineSpacing(3.5)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(9)
                        .background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 7))
                    }

                    ForEach(storedTools) { tr in
                        storedToolRow(tr)
                    }
                    ForEach(liveTools) { tool in
                        liveToolRow(tool)
                    }
                }
                .padding(10)
            }
        }
        .background(Color.primary.opacity(0.028), in: RoundedRectangle(cornerRadius: 9))
        .overlay(RoundedRectangle(cornerRadius: 9).stroke(Color.primary.opacity(0.07), lineWidth: 1))
    }

    private func storedToolRow(_ tr: AgentStoredToolRun) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                if let diff = tr.diff_preview, !diff.isEmpty {
                    ScrollView(.horizontal) {
                        Text(verbatim: diff)
                            .font(.system(size: 11, design: .monospaced))
                            .textSelection(.enabled)
                    }
                    .padding(7)
                    .background(Color(nsColor: .textBackgroundColor).opacity(0.8), in: RoundedRectangle(cornerRadius: 6))
                }
                if !tr.output_summary.isEmpty {
                    ScrollView {
                        Text(verbatim: tr.output_summary)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 160)
                    .padding(7)
                    .background(Color(nsColor: .textBackgroundColor).opacity(0.65), in: RoundedRectangle(cornerRadius: 6))
                }
                if tr.backup_path != nil {
                    Button(L10n.t("agent.restore_backup")) {
                        onRestoreBackup(tr.id)
                    }
                    .controlSize(.small)
                }
            }
            .padding(.top, 4)
        } label: {
            HStack(spacing: 6) {
                AgentRiskBadge(level: tr.risk_level)
                Text(verbatim: tr.tool_name)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                if let hint = toolArgPreview(tr.args_json) {
                    Text(verbatim: hint)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Text(verbatim: tr.status)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(tr.status == "ok" ? .green : .orange)
                Spacer()
                Text("\(tr.duration_ms) ms")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.primary.opacity(0.025), in: RoundedRectangle(cornerRadius: 7))
    }

    private func liveToolRow(_ tool: LiveToolActivity) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                AgentRiskBadge(level: tool.riskLevel)
                Text(verbatim: tool.toolName)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                Text(verbatim: tool.summary)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                if tool.status == "running" {
                    ProgressView().controlSize(.mini)
                } else {
                    Text(verbatim: tool.status)
                        .font(.system(size: 10.5))
                        .foregroundStyle(tool.status == "ok" ? .green : .orange)
                }
            }
            if !tool.output.isEmpty {
                ScrollView {
                    Text(verbatim: tool.output)
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 140)
                .padding(6)
                .background(Color(nsColor: .textBackgroundColor).opacity(0.75), in: RoundedRectangle(cornerRadius: 6))
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 7))
    }

    private func toolArgPreview(_ argsJSON: String) -> String? {
        guard let data = argsJSON.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        for key in ["command", "query", "path", "slug", "name"] {
            if let s = obj[key] as? String {
                let single = s.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
                if !single.isEmpty {
                    return single.count > 64 ? String(single.prefix(64)) + "…" : single
                }
            }
        }
        return nil
    }

    private func formatDuration(_ ms: UInt64) -> String {
        if ms >= 1000 {
            return String(format: "%.1fs", Double(ms) / 1000.0)
        }
        return "\(ms)ms"
    }
}

private struct AgentRiskBadge: View {
    let level: String
    var body: some View {
        let color: Color = level == "L2" ? .red : (level == "L1" ? .orange : .blue)
        return Text(verbatim: level)
            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1.5)
            .background(color.opacity(0.15), in: Capsule())
    }
}
