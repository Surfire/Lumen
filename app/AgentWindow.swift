import AppKit
import Combine
import SwiftUI
import UniformTypeIdentifiers

// MARK: - Unbounded Multi-Model Menu Layout (#153, replaces models.prefix(20) cap)

struct AgentModelMenuGroup: Equatable, Identifiable {
    var id: String { title }
    let title: String
    let models: [String]
}

struct AgentModelMenuPlan: Equatable {
    static let groupingThreshold = 25
    static let safetyCap = 200

    let pinnedActiveModel: String?
    let totalCount: Int
    let flatModels: [String]
    let groups: [AgentModelMenuGroup]

    var isGrouped: Bool { !groups.isEmpty }

    var allSelectableModels: [String] {
        var out: [String] = []
        if let pinned = pinnedActiveModel {
            out.append(pinned)
        }
        if isGrouped {
            for group in groups {
                for m in group.models where !out.contains(m) {
                    out.append(m)
                }
            }
        } else {
            for m in flatModels where !out.contains(m) {
                out.append(m)
            }
        }
        return out
    }

    static func build(discoveredModels: [String], activeModel: String?) -> AgentModelMenuPlan {
        var seen = Set<String>()
        var unique: [String] = []
        unique.reserveCapacity(discoveredModels.count)
        for raw in discoveredModels {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            unique.append(trimmed)
        }
        let totalCount = unique.count
        let trimmedActive = activeModel?.trimmingCharacters(in: .whitespacesAndNewlines)
        let pinned = (trimmedActive?.isEmpty == false) ? trimmedActive : nil

        var bounded = Array(unique.prefix(safetyCap))
        if let pinned, unique.contains(pinned), !bounded.contains(pinned) {
            if bounded.count >= safetyCap {
                bounded.removeLast()
            }
            bounded.append(pinned)
        }

        guard bounded.count > groupingThreshold else {
            return AgentModelMenuPlan(
                pinnedActiveModel: pinned,
                totalCount: totalCount,
                flatModels: bounded,
                groups: []
            )
        }

        var buckets: [String: [String]] = [:]
        var bucketOrder: [String] = []
        for modelID in bounded {
            let prefix = groupPrefix(for: modelID)
            if buckets[prefix] == nil {
                bucketOrder.append(prefix)
                buckets[prefix] = []
            }
            buckets[prefix]?.append(modelID)
        }

        if bucketOrder.count <= 1 {
            return AgentModelMenuPlan(
                pinnedActiveModel: pinned,
                totalCount: totalCount,
                flatModels: bounded,
                groups: []
            )
        }

        let sortedGroups = bucketOrder.sorted { a, b in
            if a == "other" { return false }
            if b == "other" { return true }
            return a.localizedCaseInsensitiveCompare(b) == .orderedAscending
        }.compactMap { key -> AgentModelMenuGroup? in
            guard let items = buckets[key], !items.isEmpty else { return nil }
            return AgentModelMenuGroup(title: key, models: items)
        }

        return AgentModelMenuPlan(
            pinnedActiveModel: pinned,
            totalCount: totalCount,
            flatModels: [],
            groups: sortedGroups
        )
    }

    private static func groupPrefix(for modelID: String) -> String {
        let slashIdx = modelID.firstIndex(of: "/")
        let colonIdx = modelID.firstIndex(of: ":")
        let splitIdx: String.Index? = {
            switch (slashIdx, colonIdx) {
            case let (s?, c?): return s < c ? s : c
            case let (s?, nil): return s
            case let (nil, c?): return c
            case (nil, nil): return nil
            }
        }()
        guard let idx = splitIdx else { return "other" }
        let head = String(modelID[..<idx]).trimmingCharacters(in: .whitespacesAndNewlines)
        return head.isEmpty ? "other" : head
    }
}

// MARK: - Dedicated Persistent macOS AI Window Controller

@MainActor
final class AgentWindowController: NSObject, NSWindowDelegate {
    private var window: NSWindow?
    private let store: AgentStore
    private let openSettings: () -> Void
    private let localeState: LumenLocaleState
    private var localeCancellable: AnyCancellable?

    init(store: AgentStore, openSettings: @escaping () -> Void, localeState: LumenLocaleState) {
        self.store = store
        self.openSettings = openSettings
        self.localeState = localeState
        super.init()
        self.localeCancellable = localeState.$locale.sink { [weak self] nextLocale in
            self?.window?.title = L10n.t("agent.window_title", locale: nextLocale)
        }
    }

    var isVisible: Bool { window?.isVisible == true }
    var currentWindowTitle: String? { window?.title }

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
            win.title = L10n.t("agent.window_title", locale: localeState.locale)
            win.titlebarAppearsTransparent = true
            win.titleVisibility = .hidden
            win.isReleasedWhenClosed = false
            win.delegate = self
            win.center()
            win.contentView = NSHostingView(rootView: AgentWorkspaceView(
                store: store,
                localeState: localeState,
                openSettings: openSettings
            ))
            window = win
        }
        guard let window else { return }
        window.title = L10n.t("agent.window_title", locale: localeState.locale)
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

// MARK: - Scroll Position Tracking Preference Key

private struct AgentBottomAnchorMaxYKey: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
        value = nextValue()
    }
}

// MARK: - SwiftUI Workspace View

@MainActor
struct AgentWorkspaceView: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ObservedObject var store: AgentStore
    @ObservedObject var localeState: LumenLocaleState
    let openSettings: () -> Void

    private var locale: LumenLocale { localeState.locale }
    private func tr(_ key: String, _ args: [String: String] = [:]) -> String {
        L10n.t(key, locale: locale, args)
    }
    @State private var showSidebar = true
    @State private var renamingSessionID: String?
    @State private var renameDraft = ""
    @State private var timelineViewportHeight: CGFloat = 0
    @State private var isNearBottom = true
    @State private var mentionSuggestions: [SearchHit] = []
    @State private var mentionSearchTask: Task<Void, Never>?
    @State private var isComposerDropTargeted = false
    @State private var showErrorDetails = false
    @State private var errorDetailsCopied = false

    private static let readingMaxWidth: CGFloat = 720
    private static let scrollCoordSpace = "agent-timeline-scroll"

    var body: some View {
        HStack(spacing: 0) {
            if showSidebar {
                sidebar
                    .frame(width: 248)
                LumenSettingsHairline()
                    .frame(width: 1)
                    .frame(maxHeight: .infinity)
            }
            mainArea
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(LumenTheme.canvasBackground)
        .onAppear { store.refreshAll() }
    }

    // MARK: - Sidebar

    private var sidebar: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Text(tr("agent.window_title"))
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .lineLimit(1)
                Spacer()
                Button {
                    store.sidebarTab = .sessions
                    store.startNewSession()
                } label: {
                    Image(systemName: "square.and.pencil")
                        .font(.system(size: 13))
                        .foregroundStyle(LumenTheme.textSecondary)
                }
                .buttonStyle(.borderless)
                .help(tr("agent.new_session"))
                .accessibilityLabel(tr("agent.new_session"))
                .accessibilityIdentifier("agent-new-session")
            }
            .padding(.horizontal, 12)
            .padding(.top, 36)
            .padding(.bottom, 8)

            Picker("", selection: $store.sidebarTab) {
                Text(tr("agent.tab_sessions")).tag(AgentStore.SidebarTab.sessions)
                Text(tr("agent.tab_memory")).tag(AgentStore.SidebarTab.memory)
                Text(tr("agent.tab_skills")).tag(AgentStore.SidebarTab.skills)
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
        .background(LumenSidebarVisualEffect(material: .sidebar, blendingMode: .behindWindow))
    }

    private var sessionsSidebar: some View {
        VStack(spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 11))
                    .foregroundStyle(LumenTheme.textTertiary)
                    .accessibilityHidden(true)
                TextField(tr("agent.search_sessions"), text: $store.searchQuery)
                    .textFieldStyle(.plain)
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .onChange(of: store.searchQuery) { _, _ in store.loadSessions() }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(LumenTheme.wellBackground.opacity(0.85), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: 0.75)
                    .allowsHitTesting(false)
            )
            .padding(.horizontal, 10)

            if store.sessions.isEmpty {
                VStack(spacing: 6) {
                    Spacer()
                    Text(tr("agent.no_sessions"))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textSecondary)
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
        let isRunning = store.runningSessionIDs.contains(session.id)
        let needsApproval = store.pendingApprovalSessionIDs.contains(session.id)
        let rowA11yLabel: String = {
            var parts: [String] = [session.title]
            if session.pinned { parts.append(tr("agent.pin")) }
            if needsApproval { parts.append(tr("agent.policy_ask")) }
            else if isRunning { parts.append(tr("agent.running_step")) }
            if let preview = session.preview, !preview.isEmpty { parts.append(preview) }
            return parts.joined(separator: ", ")
        }()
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
                    isNearBottom = true
                    store.selectSession(session.id)
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 4) {
                            if session.pinned {
                                Image(systemName: "pin.fill")
                                    .font(.system(size: 9))
                                    .foregroundStyle(LumenTheme.amber)
                                    .accessibilityHidden(true)
                            }
                            Text(verbatim: session.title)
                                .font(.system(size: 12.5, weight: isSelected ? .semibold : .medium))
                                .foregroundStyle(LumenTheme.textPrimary)
                                .lineLimit(1)
                            Spacer(minLength: 4)
                            if needsApproval {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(LumenTheme.amber)
                                    .help(tr("agent.policy_ask"))
                                    .accessibilityHidden(true)
                            } else if isRunning {
                                ProgressView()
                                    .controlSize(.mini)
                                    .scaleEffect(0.75)
                                    .frame(width: 12, height: 12)
                                    .help(tr("agent.running_step"))
                                    .accessibilityHidden(true)
                            }
                        }
                        if let preview = session.preview, !preview.isEmpty {
                            Text(verbatim: preview)
                                .font(.system(size: 11))
                                .foregroundStyle(LumenTheme.textSecondary)
                                .lineLimit(1)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        isSelected ? LumenTheme.navActiveBackground : Color.clear,
                        in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                    )
                    .overlay(alignment: .leading) {
                        if isSelected {
                            RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                                .fill(LumenTheme.navActiveIndicator)
                                .frame(width: 3, height: 18)
                                .padding(.leading, 2)
                                .accessibilityHidden(true)
                        }
                    }
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(rowA11yLabel)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
                .contextMenu {
                    Button(session.pinned ? tr("agent.unpin") : tr("agent.pin")) {
                        store.togglePin(session)
                    }
                    Button(tr("agent.rename")) {
                        renameDraft = session.title
                        renamingSessionID = session.id
                    }
                    Button(tr("agent.export_markdown")) {
                        if let md = store.exportSessionMarkdown(session.id) {
                            _ = ClipboardManager.writeInternalString(md, to: .general)
                        }
                    }
                    Divider()
                    Button(tr("agent.delete"), role: .destructive) {
                        store.deleteSession(session.id)
                    }
                }
            }
        }
    }

    private var memorySidebar: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(tr("agent.memory_hint"))
                .font(.system(size: 11))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            TextEditor(text: $store.memoryDraft)
                .font(.system(size: 12, design: .monospaced))
                .padding(4)
                .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(LumenTheme.inputBorder(contrast: contrast)))

            HStack {
                Text("\(store.memoryDraft.utf8.count) / \(store.memoryMaxBytes) B")
                    .font(.system(size: 10.5, design: .monospaced))
                    .foregroundStyle(LumenTheme.textTertiary)
                Spacer()
                if store.memorySavedNotice {
                    Text(tr("agent.saved"))
                        .font(.system(size: 11))
                        .foregroundStyle(LumenTheme.green)
                }
                Button(tr("agent.save_memory")) { store.saveMemory() }
                    .buttonStyle(LumenPrimaryButtonStyle())
            }
        }
        .padding(10)
    }

    private var skillsSidebar: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(tr("agent.skills_hint"))
                .font(.system(size: 11))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 10)

            if store.skills.isEmpty {
                Spacer()
                Text(tr("agent.no_skills"))
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.textSecondary)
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
                                            .foregroundStyle(LumenTheme.textPrimary)
                                            .lineLimit(1)
                                        if !skill.description.isEmpty {
                                            Text(verbatim: skill.description)
                                                .font(.system(size: 10.5))
                                                .foregroundStyle(LumenTheme.textSecondary)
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
                                        .foregroundStyle(LumenTheme.textSecondary)
                                }
                                .buttonStyle(.borderless)
                                .accessibilityLabel(tr("agent.delete"))
                            }
                            .padding(7)
                            .background(
                                active ? LumenTheme.navActiveBackground : LumenTheme.wellBackground.opacity(0.6),
                                in: RoundedRectangle(cornerRadius: 7, style: .continuous)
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
            // Top Toolbar — pads >= 72pt on leading edge when sidebar is collapsed to clear macOS traffic lights
            HStack(spacing: 10) {
                Button {
                    withAnimation(LumenMotion.quickFade(reduceMotion: reduceMotion)) {
                        showSidebar.toggle()
                    }
                } label: {
                    Image(systemName: "sidebar.left")
                        .foregroundStyle(LumenTheme.textSecondary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(t(showSidebar ? "隐藏侧边栏" : "显示侧边栏", showSidebar ? "Hide Sidebar" : "Show Sidebar"))
                .help(t(showSidebar ? "隐藏侧边栏" : "显示侧边栏", showSidebar ? "Hide Sidebar" : "Show Sidebar"))

                Button {
                    pickWorkspaceDirectory()
                } label: {
                    Label(URL(fileURLWithPath: store.workspaceDir).lastPathComponent, systemImage: "folder")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(LumenTheme.wellBackground, in: Capsule())
                        .overlay(Capsule().strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help(store.workspaceDir)
                .accessibilityLabel(t("切换工作目录：\(URL(fileURLWithPath: store.workspaceDir).lastPathComponent)",
                                      "Choose workspace folder: \(URL(fileURLWithPath: store.workspaceDir).lastPathComponent)"))

                if let slug = store.activeSkillSlug {
                    HStack(spacing: 4) {
                        Text("/\(slug)")
                            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(LumenTheme.textPrimary)
                        Button { store.activeSkillSlug = nil } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 10))
                                .foregroundStyle(LumenTheme.textSecondary)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(t("移除当前技能", "Clear active skill"))
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(LumenTheme.amber.opacity(0.15), in: Capsule())
                }

                Spacer()

                Menu {
                    ForEach(AgentStore.ApprovalPolicy.allCases) { policy in
                        Button {
                            store.approvalPolicy = policy
                        } label: {
                            HStack {
                                Label(tr(policy.labelKey), systemImage: policy.symbol)
                                if store.approvalPolicy == policy {
                                    Image(systemName: "checkmark")
                                }
                            }
                        }
                    }
                } label: {
                    Label(tr(store.approvalPolicy.labelKey), systemImage: store.approvalPolicy.symbol)
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(store.approvalPolicy == .autoAll ? LumenTheme.amber : LumenTheme.textPrimary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(
                            store.approvalPolicy == .autoAll
                                ? LumenTheme.amber.opacity(0.14)
                                : LumenTheme.wellBackground,
                            in: Capsule()
                        )
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .help(tr("agent.policy_help"))
                .accessibilityIdentifier("agent-approval-policy")

                Button {
                    openSettings()
                } label: {
                    Image(systemName: "gearshape")
                        .foregroundStyle(LumenTheme.textSecondary)
                }
                .buttonStyle(.borderless)
                .help(tr("agent.provider_settings"))
                .accessibilityLabel(tr("agent.provider_settings"))
            }
            .padding(.leading, showSidebar ? 14 : 78)
            .padding(.trailing, 14)
            .padding(.top, 10)
            .padding(.bottom, 8)

            LumenSettingsHairline()

            // Message Timeline with centered 720pt max reading width + smart auto-scroll tracking
            ScrollViewReader { proxy in
                ZStack(alignment: .bottomTrailing) {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 18) {
                            if store.groupedTurns.isEmpty && store.streamingText.isEmpty && store.liveTools.isEmpty && store.streamingThinking.isEmpty {
                                emptyState
                            } else {
                                ForEach(store.groupedTurns) { turn in
                                    turnView(turn)
                                }
                                if store.isRunning || !store.liveTools.isEmpty || !store.streamingThinking.isEmpty || !store.streamingText.isEmpty {
                                    liveTurnView
                                }
                            }
                            Color.clear
                                .frame(height: 1)
                                .background(GeometryReader { anchorProxy in
                                    Color.clear.preference(
                                        key: AgentBottomAnchorMaxYKey.self,
                                        value: anchorProxy.frame(in: .named(Self.scrollCoordSpace)).maxY
                                    )
                                })
                                .id("bottom-anchor")
                        }
                        .frame(maxWidth: Self.readingMaxWidth, alignment: .leading)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.horizontal, 22)
                        .padding(.vertical, 18)
                    }
                    .coordinateSpace(name: Self.scrollCoordSpace)
                    .background(GeometryReader { viewportProxy in
                        Color.clear
                            .onAppear { timelineViewportHeight = viewportProxy.size.height }
                            .onChange(of: viewportProxy.size.height) { _, h in timelineViewportHeight = h }
                    })
                    .onPreferenceChange(AgentBottomAnchorMaxYKey.self) { bottomMaxY in
                        guard timelineViewportHeight > 0 else { return }
                        let near = bottomMaxY <= timelineViewportHeight + 56
                        if near != isNearBottom {
                            isNearBottom = near
                        }
                    }
                    .onChange(of: store.streamingText) { _, _ in
                        if isNearBottom {
                            proxy.scrollTo("bottom-anchor", anchor: .bottom)
                        }
                    }
                    .onChange(of: store.liveTools.count) { _, _ in
                        if isNearBottom {
                            proxy.scrollTo("bottom-anchor", anchor: .bottom)
                        }
                    }
                    .onChange(of: store.messages.count) { oldCount, newCount in
                        if newCount > oldCount && store.messages.last?.role == "user" {
                            isNearBottom = true
                        }
                        if isNearBottom {
                            proxy.scrollTo("bottom-anchor", anchor: .bottom)
                        }
                    }

                    if !isNearBottom && (!store.groupedTurns.isEmpty || store.isRunning) {
                        Button {
                            isNearBottom = true
                            withAnimation(LumenMotion.quickFade(reduceMotion: reduceMotion)) {
                                proxy.scrollTo("bottom-anchor", anchor: .bottom)
                            }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "arrow.down")
                                    .font(.system(size: 10.5, weight: .semibold))
                                Text(t("回到底部", "Jump to bottom"))
                                    .font(.system(size: 11, weight: .medium))
                            }
                            .foregroundStyle(LumenTheme.textPrimary)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(LumenTheme.cardBackground, in: Capsule())
                            .overlay(Capsule().strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 1))
                            .shadow(color: Color.black.opacity(0.12), radius: 6, y: 2)
                        }
                        .buttonStyle(.plain)
                        .padding(.trailing, 18)
                        .padding(.bottom, 12)
                        .accessibilityLabel(t("滚动到对话底部", "Scroll to bottom of conversation"))
                        .accessibilityIdentifier("agent-jump-to-bottom")
                    }
                }
            }

            if let err = store.errorBanner {
                recoveryErrorBanner(err)
                    .frame(maxWidth: Self.readingMaxWidth)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 10)
                    .onChange(of: err.id) { _, _ in
                        showErrorDetails = false
                        errorDetailsCopied = false
                    }
            } else if let notice = store.statusBanner {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(LumenTheme.green)
                        .accessibilityHidden(true)
                    Text(verbatim: notice)
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .lineLimit(2)
                    Spacer()
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(LumenTheme.green.opacity(0.09))
            }

            if let approval = store.pendingApproval {
                approvalCard(approval)
                    .frame(maxWidth: Self.readingMaxWidth)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
            }

            LumenSettingsHairline()

            composerContainer
        }
        .onDrop(of: [.fileURL], isTargeted: $isComposerDropTargeted) { providers in
            handleFileDrop(providers)
        }
    }

    private func recoveryErrorBanner(_ err: AgentErrorBannerState) -> some View {
        let hintText: String = {
            if err.code == "rate_limited", let secs = err.retryAfterSecs, secs > 0 {
                return tr("agent.err_rate_limited_hint_secs", ["seconds": String(secs)])
            }
            return tr(err.hintKey)
        }()

        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(LumenTheme.red)
                        .padding(.top, 1)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: tr(err.titleKey))
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: hintText)
                            .font(.system(size: 11.5))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                HStack(spacing: 6) {
                    if err.primaryAction == .retry && store.canRetryLastError {
                        Button(tr("agent.error_retry")) {
                            store.retryLastFailedTurn()
                        }
                        .buttonStyle(LumenPrimaryButtonStyle())
                    } else if err.primaryAction == .openSettings {
                        Button(tr("agent.provider_settings"), action: openSettings)
                            .buttonStyle(LumenPrimaryButtonStyle())
                    }

                    if err.technicalDetail != nil {
                        Button {
                            showErrorDetails.toggle()
                        } label: {
                            HStack(spacing: 4) {
                                Text(tr("agent.error_details"))
                                Image(systemName: showErrorDetails ? "chevron.up" : "chevron.down")
                                    .font(.system(size: 9.5, weight: .semibold))
                            }
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                        .accessibilityIdentifier("agent-error-details-toggle")
                    }

                    Button {
                        store.dismissErrorBanner()
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .frame(width: 24, height: 24)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(tr("agent.error_dismiss"))
                    .accessibilityLabel(tr("agent.error_dismiss"))
                    .accessibilityIdentifier("agent-error-dismiss")
                }
            }

            if showErrorDetails, let detail = err.technicalDetail {
                Divider()
                    .overlay(LumenTheme.red.opacity(0.2))
                VStack(alignment: .leading, spacing: 6) {
                    ScrollView {
                        Text(verbatim: detail)
                            .font(.system(size: 11.5, design: .monospaced))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxHeight: 140)
                    HStack {
                        Spacer()
                        Button(errorDetailsCopied ? tr("agent.copied") : tr("agent.error_copy_details")) {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(detail, forType: .string)
                            errorDetailsCopied = true
                            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                                errorDetailsCopied = false
                            }
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                    }
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(
            LumenTheme.red.opacity(0.08),
            in: RoundedRectangle(cornerRadius: 10, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(LumenTheme.red.opacity(0.28), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent-error-banner")
    }

    // MARK: - Composer with @file Autocomplete, Drop Attachments, Model & Thinking Pickers

    private var composerContainer: some View {
        VStack(spacing: 6) {
            if !mentionSuggestions.isEmpty {
                mentionAutocompleteCard
            }
            composerBar
        }
        .frame(maxWidth: Self.readingMaxWidth + 28)
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private var mentionAutocompleteCard: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Image(systemName: "at")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(LumenTheme.amber)
                    .accessibilityHidden(true)
                Text(t("附加索引文件", "Attach Indexed File"))
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(LumenTheme.textTertiary)
                Spacer()
                Button {
                    mentionSuggestions = []
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 9.5, weight: .semibold))
                        .foregroundStyle(LumenTheme.textTertiary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(t("关闭文件补全", "Dismiss file suggestions"))
            }
            .padding(.horizontal, 8)
            .padding(.top, 5)
            .padding(.bottom, 2)

            ForEach(mentionSuggestions.prefix(6), id: \.path) { hit in
                Button {
                    applyMentionSelection(hit)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: hit.kind == "directory" ? "folder.fill" : "doc.text")
                            .font(.system(size: 11.5))
                            .foregroundStyle(hit.kind == "directory" ? LumenTheme.amber : LumenTheme.textSecondary)
                            .accessibilityHidden(true)
                        Text(verbatim: hit.name)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(1)
                        Text(verbatim: ((hit.path as NSString).deletingLastPathComponent as NSString).abbreviatingWithTildeInPath)
                            .font(.system(size: 11))
                            .foregroundStyle(LumenTheme.textTertiary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer(minLength: 4)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.bottom, 4)
        .background(LumenTheme.cardBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent-mention-popover")
    }

    private var composerBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !store.attachedFiles.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(store.attachedFiles, id: \.self) { path in
                            HStack(spacing: 5) {
                                Image(systemName: "paperclip")
                                    .font(.system(size: 10))
                                    .foregroundStyle(LumenTheme.amber)
                                    .accessibilityHidden(true)
                                Text(verbatim: (path as NSString).lastPathComponent)
                                    .font(.system(size: 11, weight: .medium))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                    .lineLimit(1)
                                    .help(path)
                                Button {
                                    store.removeAttachedFile(path)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.system(size: 10))
                                        .foregroundStyle(LumenTheme.textTertiary)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(t("移除附件 \((path as NSString).lastPathComponent)",
                                                      "Remove attachment \((path as NSString).lastPathComponent)"))
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3.5)
                            .background(LumenTheme.wellBackground, in: Capsule())
                            .overlay(Capsule().strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: 0.75))
                        }
                    }
                }
            }

            TextField(tr("agent.composer_placeholder"), text: $store.composerText, axis: .vertical)
                .lineLimit(1...6)
                .textFieldStyle(.plain)
                .font(.system(size: 13.5))
                .foregroundStyle(LumenTheme.textPrimary)
                .onChange(of: store.composerText) { _, newValue in
                    updateMentionAutocomplete(for: newValue)
                }
                .onSubmit {
                    if !NSEvent.modifierFlags.contains(.shift) {
                        if let firstMention = mentionSuggestions.first, activeMentionToken(in: store.composerText) != nil {
                            applyMentionSelection(firstMention)
                        } else {
                            mentionSuggestions = []
                            isNearBottom = true
                            store.sendMessage()
                        }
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
                        Label(tr("agent.stop"), systemImage: "stop.fill")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(LumenTheme.red)
                    .controlSize(.small)
                    .accessibilityIdentifier("agent-stop")
                } else {
                    Button {
                        mentionSuggestions = []
                        isNearBottom = true
                        store.sendMessage()
                    } label: {
                        Label(tr("agent.send"), systemImage: "arrow.up.circle.fill")
                            .font(.system(size: 12, weight: .semibold))
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .disabled(store.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("agent-send")
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous)
                .strokeBorder(
                    isComposerDropTargeted ? LumenTheme.amber : LumenTheme.inputBorder(contrast: contrast),
                    lineWidth: isComposerDropTargeted ? 1.5 : 1
                )
        )
    }

    private func activeMentionToken(in text: String) -> (range: Range<String.Index>, query: String)? {
        guard !text.isEmpty, text.last?.isWhitespace == false else { return nil }
        let start: String.Index
        if let lastWS = text.lastIndex(where: \.isWhitespace) {
            start = text.index(after: lastWS)
        } else {
            start = text.startIndex
        }
        guard start < text.endIndex, text[start] == "@" else { return nil }
        let queryStart = text.index(after: start)
        let query = String(text[queryStart...])
        guard !query.isEmpty, query.count <= 64 else { return nil }
        return (start..<text.endIndex, query)
    }

    private func updateMentionAutocomplete(for text: String) {
        mentionSearchTask?.cancel()
        guard let token = activeMentionToken(in: text), let search = store.searchIndexFiles else {
            if !mentionSuggestions.isEmpty { mentionSuggestions = [] }
            return
        }
        let query = token.query
        mentionSearchTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(80))
            guard !Task.isCancelled else { return }
            search(query) { hits in
                guard self.activeMentionToken(in: self.store.composerText)?.query == query else { return }
                self.mentionSuggestions = Array(hits.prefix(6))
            }
        }
    }

    private func applyMentionSelection(_ hit: SearchHit) {
        store.attachFiles([hit.path])
        if let token = activeMentionToken(in: store.composerText) {
            store.composerText.replaceSubrange(token.range, with: "@\(hit.name) ")
        }
        mentionSuggestions = []
    }

    private func handleFileDrop(_ providers: [NSItemProvider]) -> Bool {
        var accepted = false
        for provider in providers where provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            accepted = true
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                let url: URL? = {
                    if let data = item as? Data {
                        return URL(dataRepresentation: data, relativeTo: nil)
                    }
                    if let u = item as? URL { return u }
                    if let s = item as? String { return URL(string: s) }
                    return nil
                }()
                guard let url, url.isFileURL else { return }
                let path = url.path
                Task { @MainActor in
                    self.store.attachFiles([path])
                }
            }
        }
        return accepted
    }

    private func trFallback(_ key: String, zh: String, en: String, _ args: [String: String] = [:]) -> String {
        LumenLocale.tr(key, locale: locale, args: args, fallbackZh: zh, fallbackEn: en)
    }

    @ViewBuilder
    private func modelChoiceButtons(
        provider: TranslationProvider,
        plan: AgentModelMenuPlan,
        effectiveModel: String,
        isSelectedProvider: Bool
    ) -> some View {
        if let pinned = plan.pinnedActiveModel {
            Button {
                let overrideVal: String? = (pinned == provider.model) ? nil : pinned
                store.selectProvider(provider.id, model: overrideVal)
            } label: {
                HStack {
                    if pinned == provider.model {
                        Text(verbatim: "\(pinned) (\(tr("agent.model_default")))")
                    } else {
                        Text(verbatim: pinned)
                    }
                    if isSelectedProvider && effectiveModel == pinned {
                        Image(systemName: "checkmark")
                    }
                }
            }
            if isSelectedProvider, store.selectedModelOverride != nil, !provider.model.isEmpty, provider.model != pinned {
                Button {
                    store.selectProvider(provider.id, model: nil)
                } label: {
                    Text(verbatim: "\(provider.model) (\(tr("agent.model_default")))")
                }
            }
            Divider()
        }

        if plan.isGrouped {
            ForEach(plan.groups) { group in
                Menu("\(group.title) (\(group.models.count))") {
                    ForEach(group.models, id: \.self) { modelID in
                        Button {
                            let overrideVal: String? = (modelID == provider.model) ? nil : modelID
                            store.selectProvider(provider.id, model: overrideVal)
                        } label: {
                            HStack {
                                Text(verbatim: modelID)
                                if isSelectedProvider && effectiveModel == modelID {
                                    Image(systemName: "checkmark")
                                }
                            }
                        }
                    }
                }
            }
        } else {
            ForEach(plan.flatModels, id: \.self) { modelID in
                if modelID != plan.pinnedActiveModel {
                    Button {
                        let overrideVal: String? = (modelID == provider.model) ? nil : modelID
                        store.selectProvider(provider.id, model: overrideVal)
                    } label: {
                        HStack {
                            Text(verbatim: modelID)
                            if isSelectedProvider && effectiveModel == modelID {
                                Image(systemName: "checkmark")
                            }
                        }
                    }
                }
            }
        }
    }

    private var providerModelMenu: some View {
        Menu {
            if store.availableProviders.isEmpty {
                Button(tr("agent.configure_provider_hint"), action: openSettings)
            } else {
                ForEach(store.availableProviders, id: \.id) { prov in
                    let isSelectedProv = (store.activeProviderRecord?.id == prov.id)
                    let models = store.discoveredModelsByProvider[prov.id] ?? []
                    let effectiveModel = isSelectedProv ? (store.selectedModelOverride ?? prov.model) : prov.model
                    if models.count > 1 {
                        let plan = AgentModelMenuPlan.build(discoveredModels: models, activeModel: effectiveModel)
                        Menu {
                            modelChoiceButtons(
                                provider: prov,
                                plan: plan,
                                effectiveModel: effectiveModel,
                                isSelectedProvider: isSelectedProv
                            )
                        } label: {
                            HStack {
                                Text(verbatim: "\(prov.name) · \(effectiveModel.isEmpty ? prov.model : effectiveModel)")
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
                if let active = store.activeProviderRecord {
                    let models = store.discoveredModelsByProvider[active.id] ?? []
                    let effectiveModel = store.selectedModelOverride ?? active.model
                    if store.fetchingModels {
                        Divider()
                        Text(trFallback("agent.models_loading", zh: "正在拉取模型…", en: "Loading models…"))
                    } else if models.count > 1 {
                        let plan = AgentModelMenuPlan.build(discoveredModels: models, activeModel: effectiveModel)
                        let countLabel = trFallback(
                            "agent.models_count",
                            zh: "{count} 个可用模型",
                            en: "{count} models available",
                            ["count": String(plan.totalCount)]
                        )
                        Divider()
                        Section("\(tr("agent.models_section")) · \(countLabel)") {
                            modelChoiceButtons(
                                provider: active,
                                plan: plan,
                                effectiveModel: effectiveModel,
                                isSelectedProvider: true
                            )
                        }
                    }
                }
                Divider()
                Button {
                    store.refreshModelsForCurrentProvider()
                } label: {
                    Label(
                        trFallback("agent.refresh_models", zh: "刷新模型", en: "Refresh Models"),
                        systemImage: "arrow.clockwise"
                    )
                }
                .disabled(store.fetchingModels)
                Button {
                    openSettings()
                } label: {
                    Label(tr("agent.provider_settings"), systemImage: "slider.horizontal.3")
                }
            }
        } label: {
            HStack(spacing: 4) {
                if store.fetchingModels {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: "cpu")
                        .font(.system(size: 11))
                        .accessibilityHidden(true)
                }
                Text(verbatim: store.currentProviderLabel)
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .foregroundStyle(LumenTheme.textSecondary)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(LumenTheme.wellBackground, in: Capsule())
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help(tr("agent.select_model"))
        .accessibilityIdentifier("agent-model-picker")
    }

    private var thinkingLevelMenu: some View {
        Menu {
            ForEach(AgentStore.ThinkingLevel.allCases) { level in
                Button {
                    store.thinkingLevel = level
                } label: {
                    HStack {
                        Text(tr(level.labelKey))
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
                    .accessibilityHidden(true)
                Text(tr(store.thinkingLevel.labelKey))
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
            }
            .foregroundStyle(store.thinkingLevel == .off ? LumenTheme.textSecondary : LumenTheme.textPrimary)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(
                store.thinkingLevel == .high
                    ? LumenTheme.amber.opacity(0.16)
                    : LumenTheme.wellBackground,
                in: Capsule()
            )
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help(tr("agent.thinking_help"))
        .accessibilityIdentifier("agent-thinking-picker")
    }

    // MARK: - Timeline Views

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(tr("agent.welcome_title"))
                .font(.system(size: 19, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(tr("agent.welcome_subtitle"))
                .font(.system(size: 13.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .lineSpacing(4)
            HStack(spacing: 8) {
                quickSuggestion(tr("agent.suggest_inspect"))
                quickSuggestion(tr("agent.suggest_search"))
                quickSuggestion(tr("agent.suggest_install"))
            }
            .padding(.top, 6)
        }
        .padding(.top, 36)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func quickSuggestion(_ text: String) -> some View {
        Button {
            isNearBottom = true
            store.sendMessage(overridePrompt: text)
        } label: {
            Text(verbatim: text)
                .font(.system(size: 12))
                .foregroundStyle(LumenTheme.textPrimary)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(LumenTheme.wellBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                        .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: 0.75)
                )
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
                        .foregroundStyle(LumenTheme.textPrimary)
                        .lineSpacing(3.5)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .background(LumenTheme.amber.opacity(0.16), in: RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous))
                }
            }

            if turn.hasProcessDetails {
                AgentProcessDisclosureCard(
                    thinkingBlocks: turn.thinkingBlocks,
                    storedTools: turn.toolRuns,
                    liveTools: [],
                    isRunning: false,
                    locale: locale,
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
                    locale: locale,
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
                    .foregroundStyle(LumenTheme.textSecondary)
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
                            .foregroundStyle(LumenTheme.textSecondary)
                    }
                    .buttonStyle(.borderless)
                    .help(tr("agent.copy_reply"))
                    .accessibilityLabel(tr("agent.copy_reply"))
                }
            }
            AgentMarkdownView(markdown: text)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .background(LumenTheme.cardBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous)
                .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 1)
        )
    }

    private func approvalCard(_ prompt: AgentApprovalPrompt) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                AgentRiskBadge(level: prompt.risk_level, locale: locale)
                Text(verbatim: prompt.title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                Spacer()
                if let secs = prompt.timeout_secs {
                    Text("\(secs)s")
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(LumenTheme.textSecondary)
                }
            }

            if let cmd = prompt.command_preview {
                VStack(alignment: .leading, spacing: 3) {
                    if let cwd = prompt.cwd {
                        Text("cwd: \(cwd)")
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(LumenTheme.textSecondary)
                    }
                    Text(verbatim: cmd)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
                }
            }

            if let diff = prompt.diff_preview {
                ScrollView {
                    Text(verbatim: diff)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 160)
                .padding(8)
                .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
            }

            HStack(spacing: 8) {
                if prompt.tool_name == "run_shell" {
                    Button(tr("agent.open_in_terminal")) {
                        store.openApprovalCommandInTerminal()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    if store.terminalHandoffCopied || prompt.requires_terminal_handoff {
                        Button(tr("agent.ran_in_terminal_verify")) {
                            store.submitApproval("ran_in_terminal")
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                    }
                }
                Spacer()
                Button(tr("agent.deny"), role: .destructive) {
                    store.submitApproval("deny")
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .accessibilityIdentifier("agent-approve-deny")

                if !prompt.requires_terminal_handoff {
                    Button(tr("agent.allow_session")) {
                        store.submitApproval("allow_session")
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .accessibilityIdentifier("agent-approve-session")
                }

                Button(tr("agent.allow_once")) {
                    store.submitApproval("allow_once")
                }
                .buttonStyle(LumenPrimaryButtonStyle())
                .accessibilityIdentifier("agent-approve-allow")
            }
        }
        .padding(12)
        .background(LumenTheme.amber.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(LumenTheme.amber.opacity(0.35), lineWidth: 1))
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

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, locale: locale) }
}

// MARK: - Collapsible Process Card (Thinking + Tool Execution Steps)

@MainActor
private struct AgentProcessDisclosureCard: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let thinkingBlocks: [String]
    let storedTools: [AgentStoredToolRun]
    let liveTools: [LiveToolActivity]
    let isRunning: Bool
    let locale: LumenLocale
    let onRestoreBackup: (String) -> Void
    @State private var expanded = false

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String {
        L10n.t(key, locale: locale, args)
    }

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
                return "\(tr("agent.running_step")) \(active.toolName)…"
            }
            if !thinkingBlocks.isEmpty {
                return tr("agent.thinking_live")
            }
            return tr("agent.working_live")
        }
        if totalToolCount > 0 && !thinkingBlocks.isEmpty {
            return tr("agent.process_thinking_and_tools", ["count": "\(totalToolCount)"])
        } else if totalToolCount > 0 {
            return tr("agent.process_tools_only", ["count": "\(totalToolCount)"])
        } else {
            return tr("agent.process_thinking_only")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(LumenMotion.quickFade(reduceMotion: reduceMotion)) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: 7) {
                    if isRunning {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: totalToolCount > 0 ? "wrench.and.screwdriver" : "brain")
                            .font(.system(size: 11))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .accessibilityHidden(true)
                    }
                    Text(verbatim: summaryTitle)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .lineLimit(1)
                    if totalDurationMs > 0 && !isRunning {
                        Text(formatDuration(totalDurationMs))
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(LumenTheme.textTertiary)
                    }
                    if hasBackup {
                        Text(tr("agent.backup_available"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(LumenTheme.amber)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(LumenTheme.amber.opacity(0.12), in: Capsule())
                    }
                    Spacer()
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(LumenTheme.textTertiary)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 11)
                .padding(.vertical, 7)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if expanded {
                LumenSettingsHairline()
                VStack(alignment: .leading, spacing: 8) {
                    if !thinkingBlocks.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Label(tr("agent.thinking_label"), systemImage: "brain")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(LumenTheme.textSecondary)
                            Text(verbatim: thinkingBlocks.joined(separator: "\n\n"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.textSecondary)
                                .lineSpacing(3.5)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(9)
                        .background(LumenTheme.cardBackground.opacity(0.6), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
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
        .background(LumenTheme.wellBackground.opacity(0.75), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: 1)
        )
    }

    private func storedToolRow(_ tr: AgentStoredToolRun) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                if let diff = tr.diff_preview, !diff.isEmpty {
                    ScrollView(.horizontal) {
                        Text(verbatim: diff)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .textSelection(.enabled)
                    }
                    .padding(7)
                    .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
                }
                if !tr.output_summary.isEmpty {
                    ScrollView {
                        Text(verbatim: tr.output_summary)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 160)
                    .padding(7)
                    .background(LumenTheme.inputBackground.opacity(0.85), in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
                }
                if tr.backup_path != nil {
                    Button(self.tr("agent.restore_backup")) {
                        onRestoreBackup(tr.id)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                }
            }
            .padding(.top, 4)
        } label: {
            HStack(spacing: 6) {
                AgentRiskBadge(level: tr.risk_level, locale: locale)
                Text(verbatim: tr.tool_name)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                    .foregroundStyle(LumenTheme.textPrimary)
                if let hint = toolArgPreview(tr.args_json) {
                    Text(verbatim: hint)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Text(verbatim: tr.status)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(tr.status == "ok" ? LumenTheme.green : LumenTheme.amber)
                Spacer()
                Text("\(tr.duration_ms) ms")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(LumenTheme.textTertiary)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(LumenTheme.cardBackground.opacity(0.65), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    private func liveToolRow(_ tool: LiveToolActivity) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                AgentRiskBadge(level: tool.riskLevel, locale: locale)
                Text(verbatim: tool.toolName)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                    .foregroundStyle(LumenTheme.textPrimary)
                Text(verbatim: tool.summary)
                    .font(.system(size: 11))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                if tool.status == "running" {
                    ProgressView().controlSize(.mini)
                } else {
                    Text(verbatim: tool.status)
                        .font(.system(size: 10.5))
                        .foregroundStyle(tool.status == "ok" ? LumenTheme.green : LumenTheme.amber)
                }
            }
            if !tool.output.isEmpty {
                ScrollView {
                    Text(verbatim: tool.output)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 140)
                .padding(6)
                .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(LumenTheme.cardBackground.opacity(0.65), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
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
    let locale: LumenLocale

    private var accessibilityDescription: String {
        switch level {
        case "L2":
            return L10n.pick("高风险系统操作（L2）", "High risk system action (L2)", locale: locale)
        case "L1":
            return L10n.pick("中风险写入操作（L1）", "Moderate risk write action (L1)", locale: locale)
        default:
            return L10n.pick("低风险只读操作（L0）", "Low risk read-only action (L0)", locale: locale)
        }
    }

    var body: some View {
        let color: Color = level == "L2" ? LumenTheme.red : (level == "L1" ? LumenTheme.amber : LumenTheme.infoBlue)
        return Text(verbatim: level)
            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1.5)
            .background(color.opacity(0.15), in: Capsule())
            .accessibilityLabel(accessibilityDescription)
    }
}
