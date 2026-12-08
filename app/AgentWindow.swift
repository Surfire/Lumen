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
                contentRect: NSRect(x: 0, y: 0, width: 920, height: 660),
                styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            win.minSize = NSSize(width: 680, height: 480)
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

// MARK: - SwiftUI Workspace View

@MainActor
struct AgentWorkspaceView: View {
    @ObservedObject var store: AgentStore
    let chinese: Bool
    let openSettings: () -> Void
    @State private var showSidebar = true
    @State private var renamingSessionID: String?
    @State private var renameDraft = ""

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
                    LazyVStack(alignment: .leading, spacing: 12) {
                        if store.messages.isEmpty && store.streamingText.isEmpty && store.liveTools.isEmpty {
                            emptyState
                        } else {
                            ForEach(store.messages.filter { $0.role == "user" || $0.role == "assistant" }) { msg in
                                messageView(msg)
                            }
                            ForEach(store.liveTools) { tool in
                                liveToolCard(tool)
                            }
                            if !store.streamingThinking.isEmpty {
                                Text(verbatim: store.streamingThinking)
                                    .font(.system(size: 11.5, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .padding(8)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                            }
                            if !store.streamingText.isEmpty {
                                assistantBubble(store.streamingText, streaming: true)
                            }
                        }
                        Color.clear.frame(height: 1).id("bottom-anchor")
                    }
                    .padding(16)
                }
                .onChange(of: store.streamingText) { _, _ in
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
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
            }

            Divider()

            // Composer
            HStack(alignment: .bottom, spacing: 8) {
                TextField(L10n.t("agent.composer_placeholder"), text: $store.composerText, axis: .vertical)
                    .lineLimit(1...6)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 9))
                    .overlay(RoundedRectangle(cornerRadius: 9).stroke(Color.primary.opacity(0.1)))
                    .onSubmit {
                        if !NSEvent.modifierFlags.contains(.shift) {
                            store.sendMessage()
                        }
                    }
                    .accessibilityIdentifier("agent-composer")

                if store.isRunning {
                    Button {
                        store.cancelActiveRun()
                    } label: {
                        Label(L10n.t("agent.stop"), systemImage: "stop.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.red)
                    .accessibilityIdentifier("agent-stop")
                } else {
                    Button {
                        store.sendMessage()
                    } label: {
                        Label(L10n.t("agent.send"), systemImage: "arrow.up.circle.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(store.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("agent-send")
                }
            }
            .padding(12)
        }
    }

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L10n.t("agent.welcome_title"))
                .font(.system(size: 18, weight: .semibold))
            Text(L10n.t("agent.welcome_subtitle"))
                .font(.system(size: 13))
                .foregroundStyle(.secondary)
            HStack(spacing: 8) {
                quickSuggestion(L10n.t("agent.suggest_inspect"))
                quickSuggestion(L10n.t("agent.suggest_search"))
                quickSuggestion(L10n.t("agent.suggest_install"))
            }
            .padding(.top, 4)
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
    private func messageView(_ msg: AgentStoredMessage) -> some View {
        if msg.role == "user" {
            HStack {
                Spacer(minLength: 48)
                Text(verbatim: msg.content)
                    .textSelection(.enabled)
                    .font(.system(size: 13))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(Color.accentColor.opacity(0.16), in: RoundedRectangle(cornerRadius: 10))
            }
        } else {
            let relatedTools = store.toolRuns.filter { $0.message_id == msg.id }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(relatedTools) { tr in
                    storedToolCard(tr)
                }
                if !msg.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    assistantBubble(msg.content, streaming: false)
                }
            }
        }
    }

    private func assistantBubble(_ text: String, streaming: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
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
                            .font(.system(size: 11))
                    }
                    .buttonStyle(.borderless)
                }
            }
            Text(verbatim: text)
                .textSelection(.enabled)
                .font(.system(size: 13))
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(12)
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 10))
    }

    private func storedToolCard(_ tr: AgentStoredToolRun) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                if let diff = tr.diff_preview, !diff.isEmpty {
                    ScrollView(.horizontal) {
                        Text(verbatim: diff)
                            .font(.system(size: 11, design: .monospaced))
                            .textSelection(.enabled)
                    }
                    .padding(8)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                }
                if !tr.output_summary.isEmpty {
                    Text(verbatim: tr.output_summary)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if tr.backup_path != nil {
                    Button(L10n.t("agent.restore_backup")) {
                        store.restoreBackup(toolRunID: tr.id)
                    }
                    .controlSize(.small)
                }
            }
            .padding(.top, 4)
        } label: {
            HStack(spacing: 6) {
                riskBadge(tr.risk_level)
                Text(verbatim: tr.tool_name)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                Text(verbatim: tr.status)
                    .font(.system(size: 11))
                    .foregroundStyle(tr.status == "ok" ? .green : .orange)
                Spacer()
                Text("\(tr.duration_ms) ms")
                    .font(.system(size: 10.5, design: .monospaced))
                    .foregroundStyle(.secondary)
            }
        }
        .padding(8)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
    }

    private func liveToolCard(_ tool: LiveToolActivity) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                riskBadge(tool.riskLevel)
                Text(verbatim: tool.toolName)
                    .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                Text(verbatim: tool.summary)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer()
                if tool.status == "running" {
                    ProgressView().controlSize(.mini)
                } else {
                    Text(verbatim: tool.status)
                        .font(.system(size: 11))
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
                .frame(maxHeight: 150)
                .padding(6)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
            }
        }
        .padding(8)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
    }

    private func approvalCard(_ prompt: AgentApprovalPrompt) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                riskBadge(prompt.risk_level)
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

    private func riskBadge(_ level: String) -> some View {
        let color: Color = level == "L2" ? .red : (level == "L1" ? .orange : .blue)
        return Text(verbatim: level)
            .font(.system(size: 10, weight: .bold, design: .monospaced))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1.5)
            .background(color.opacity(0.15), in: Capsule())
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
