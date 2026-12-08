import AppKit
import Foundation

struct LiveToolActivity: Identifiable, Equatable {
    let id: String
    let toolName: String
    let riskLevel: String
    var summary: String
    var output: String
    var status: String // "running" | "ok" | "error" | "timeout" | "cancelled"
    var diffPreview: String?
    var backupPath: String?
    var toolRunID: String?
    var durationMs: UInt64
}

@MainActor
final class AgentStore: ObservableObject {
    enum SidebarTab: String, CaseIterable {
        case sessions
        case memory
        case skills
    }

    enum ApprovalPolicy: String, CaseIterable, Identifiable {
        case autoSafe = "auto_safe"
        case autoAll = "auto_all"
        case ask = "ask"

        var id: String { rawValue }

        var labelKey: String {
            switch self {
            case .autoSafe: return "agent.policy_auto_safe"
            case .autoAll: return "agent.policy_auto_all"
            case .ask: return "agent.policy_ask"
            }
        }

        var symbol: String {
            switch self {
            case .autoSafe: return "checkmark.shield"
            case .autoAll: return "bolt.shield"
            case .ask: return "lock.shield"
            }
        }
    }

    enum ThinkingLevel: String, CaseIterable, Identifiable {
        case auto = "auto"
        case off = "off"
        case low = "low"
        case medium = "medium"
        case high = "high"

        var id: String { rawValue }

        var labelKey: String {
            switch self {
            case .auto: return "agent.thinking_auto"
            case .off: return "agent.thinking_off"
            case .low: return "agent.thinking_low"
            case .medium: return "agent.thinking_medium"
            case .high: return "agent.thinking_high"
            }
        }
    }

    private static let approvalPolicyDefaultsKey = "agent.approvalPolicy.v1"
    private static let thinkingLevelDefaultsKey = "agent.thinkingLevel.v1"
    private static let selectedProviderDefaultsKey = "agent.selectedProviderID.v1"
    private static let selectedModelDefaultsKey = "agent.selectedModelOverride.v1"

    @Published var sidebarTab: SidebarTab = .sessions
    @Published var approvalPolicy: ApprovalPolicy = {
        if let raw = UserDefaults.standard.string(forKey: "agent.approvalPolicy.v1"),
           let parsed = ApprovalPolicy(rawValue: raw) {
            return parsed
        }
        return .autoSafe
    }() {
        didSet {
            UserDefaults.standard.set(approvalPolicy.rawValue, forKey: Self.approvalPolicyDefaultsKey)
        }
    }
    @Published var thinkingLevel: ThinkingLevel = {
        if let raw = UserDefaults.standard.string(forKey: "agent.thinkingLevel.v1"),
           let parsed = ThinkingLevel(rawValue: raw) {
            return parsed
        }
        return .auto
    }() {
        didSet {
            UserDefaults.standard.set(thinkingLevel.rawValue, forKey: Self.thinkingLevelDefaultsKey)
        }
    }
    @Published var selectedProviderID: UUID? = {
        UserDefaults.standard.string(forKey: "agent.selectedProviderID.v1").flatMap(UUID.init(uuidString:))
    }() {
        didSet {
            if let id = selectedProviderID {
                UserDefaults.standard.set(id.uuidString, forKey: Self.selectedProviderDefaultsKey)
            } else {
                UserDefaults.standard.removeObject(forKey: Self.selectedProviderDefaultsKey)
            }
        }
    }
    @Published var selectedModelOverride: String? = {
        UserDefaults.standard.string(forKey: "agent.selectedModelOverride.v1")
    }() {
        didSet {
            if let model = selectedModelOverride, !model.isEmpty {
                UserDefaults.standard.set(model, forKey: Self.selectedModelDefaultsKey)
            } else {
                UserDefaults.standard.removeObject(forKey: Self.selectedModelDefaultsKey)
            }
        }
    }
    @Published private(set) var availableProviders: [TranslationProvider] = []
    @Published private(set) var discoveredModelsByProvider: [UUID: [String]] = [:]
    @Published private(set) var fetchingModels = false
    @Published private(set) var sessions: [AgentSessionSummary] = []
    @Published var searchQuery = ""
    @Published private(set) var activeSessionID: String?
    @Published private(set) var messages: [AgentStoredMessage] = []
    @Published private(set) var toolRuns: [AgentStoredToolRun] = []

    @Published var composerText = ""
    @Published var workspaceDir: String = NSHomeDirectory()
    @Published var activeSkillSlug: String?

    @Published private(set) var activeRunID: String?
    @Published private(set) var streamingText = ""
    @Published private(set) var streamingThinking = ""
    @Published private(set) var liveTools: [LiveToolActivity] = []
    @Published private(set) var pendingApproval: AgentApprovalPrompt?
    @Published private(set) var statusBanner: String?
    @Published private(set) var errorBanner: String?
    @Published private(set) var terminalHandoffCopied = false

    @Published var memoryDraft = ""
    @Published private(set) var memoryPath = ""
    @Published private(set) var memoryMaxBytes = 12_288
    @Published private(set) var memorySavedNotice = false
    @Published private(set) var skills: [AgentSkillSummary] = []

    private let bridge: AgentBridge
    private let resolveProvider: (UUID?, String?) -> AgentProviderPayload?
    private let listProviders: () -> [TranslationProvider]
    private let fetchModels: (UUID) async -> [String]
    var onRequestOpenWindow: (() -> Void)?
    var onOpenCitation: ((RagCitationPayload) -> Void)?
    var onReloadScripts: (() -> Void)?

    // Quick-run hooks for floating launcher (`ai <prompt>` / `qa <prompt>`).
    private var quickRunID: String?
    private var quickOnDelta: ((String) -> Void)?
    private var quickOnCitations: (([RagCitationPayload]) -> Void)?
    private var quickOnToolHint: ((String?) -> Void)?
    private var quickOnFinished: ((String, AgentTransientSnapshot?, Bool) -> Void)?
    private var quickOnError: ((String) -> Void)?

    init(
        bridge: AgentBridge,
        resolveProvider: @escaping (UUID?, String?) -> AgentProviderPayload?,
        listProviders: @escaping () -> [TranslationProvider] = { [] },
        fetchModels: @escaping (UUID) async -> [String] = { _ in [] }
    ) {
        self.bridge = bridge
        self.resolveProvider = resolveProvider
        self.listProviders = listProviders
        self.fetchModels = fetchModels
    }

    var isRunning: Bool { activeRunID != nil }

    var activeProviderRecord: TranslationProvider? {
        if let id = selectedProviderID, let found = availableProviders.first(where: { $0.id == id }) {
            return found
        }
        return availableProviders.first
    }

    var currentProviderLabel: String {
        if let resolved = resolveProvider(selectedProviderID, selectedModelOverride) {
            let shortModel = resolved.model.split(separator: "/").last.map(String.init) ?? resolved.model
            return "\(resolved.name) · \(shortModel)"
        }
        return L10n.t("agent.select_model")
    }

    func refreshProviders() {
        let listed = listProviders()
        availableProviders = listed
        if let sid = selectedProviderID, !listed.contains(where: { $0.id == sid }) {
            selectedProviderID = nil
            selectedModelOverride = nil
        }
    }

    func selectProvider(_ providerID: UUID, model: String? = nil) {
        selectedProviderID = providerID
        selectedModelOverride = model
    }

    func refreshModelsForCurrentProvider() {
        refreshProviders()
        guard let target = activeProviderRecord, !fetchingModels else { return }
        fetchingModels = true
        let targetID = target.id
        Task { [weak self] in
            guard let self else { return }
            let models = await self.fetchModels(targetID)
            self.fetchingModels = false
            if !models.isEmpty {
                self.discoveredModelsByProvider[targetID] = models
            }
        }
    }

    func refreshAll() {
        refreshProviders()
        loadSessions()
        loadMemory()
        loadSkills()
    }

    func loadSessions() {
        struct Reply: Decodable { let sessions: [AgentSessionSummary] }
        let op: [String: Any] = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? ["op": "list_sessions", "limit": 80]
            : ["op": "search_sessions", "query": searchQuery, "limit": 50]
        if let reply = try? bridge.rpc(op, decode: Reply.self) {
            sessions = reply.sessions
        }
    }

    func selectSession(_ id: String) {
        struct Reply: Decodable { let detail: AgentSessionDetail? }
        guard let reply = try? bridge.rpc(["op": "get_session", "session_id": id], decode: Reply.self),
              let detail = reply.detail else { return }
        activeSessionID = detail.session.id
        messages = detail.messages
        toolRuns = detail.tool_runs
        if let ws = detail.session.workspace_dir, !ws.isEmpty {
            workspaceDir = ws
        }
        errorBanner = nil
        statusBanner = nil
    }

    func startNewSession(workspace: String? = nil) {
        activeSessionID = nil
        messages = []
        toolRuns = []
        streamingText = ""
        streamingThinking = ""
        liveTools = []
        pendingApproval = nil
        errorBanner = nil
        statusBanner = nil
        if let workspace, !workspace.isEmpty {
            workspaceDir = workspace
        }
    }

    func deleteSession(_ id: String) {
        struct Reply: Decodable { let deleted: Bool }
        _ = try? bridge.rpc(["op": "delete_session", "session_id": id], decode: Reply.self)
        if activeSessionID == id {
            startNewSession()
        }
        loadSessions()
    }

    func togglePin(_ session: AgentSessionSummary) {
        struct Reply: Decodable { let updated: Bool }
        _ = try? bridge.rpc(["op": "set_pinned", "session_id": session.id, "pinned": !session.pinned], decode: Reply.self)
        loadSessions()
    }

    func renameSession(_ id: String, title: String) {
        struct Reply: Decodable { let updated: Bool }
        _ = try? bridge.rpc(["op": "rename_session", "session_id": id, "title": title], decode: Reply.self)
        loadSessions()
    }

    func exportSessionMarkdown(_ id: String) -> String? {
        struct Reply: Decodable { let markdown: String }
        return (try? bridge.rpc(["op": "export_markdown", "session_id": id], decode: Reply.self))?.markdown
    }

    func loadMemory() {
        if let doc = try? bridge.rpc(["op": "get_memory"], decode: AgentMemoryDocument.self) {
            memoryDraft = doc.content
            memoryPath = doc.path
            memoryMaxBytes = doc.max_bytes
        }
    }

    func saveMemory() {
        errorBanner = nil
        do {
            let doc = try bridge.rpc(["op": "save_memory", "content": memoryDraft], decode: AgentMemoryDocument.self)
            memoryDraft = doc.content
            memoryPath = doc.path
            memorySavedNotice = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
                self?.memorySavedNotice = false
            }
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func loadSkills() {
        struct Reply: Decodable { let skills: [AgentSkillSummary] }
        if let reply = try? bridge.rpc(["op": "list_skills"], decode: Reply.self) {
            skills = reply.skills
        }
    }

    func deleteSkill(_ slug: String) {
        struct Reply: Decodable { let deleted: Bool }
        _ = try? bridge.rpc(["op": "delete_skill", "slug": slug], decode: Reply.self)
        if activeSkillSlug == slug { activeSkillSlug = nil }
        loadSkills()
    }

    func restoreBackup(toolRunID: String) {
        errorBanner = nil
        do {
            let res = try bridge.rpc(["op": "restore_backup", "tool_run_id": toolRunID], decode: AgentRestoreBackupResult.self)
            if res.restored {
                statusBanner = L10n.t("agent.backup_restored", ["path": URL(fileURLWithPath: res.target_path).lastPathComponent])
            }
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    /// Promotes a transient launcher QA/AI turn into a durable session and selects it in the AI window.
    func promoteTransientTurn(_ snapshot: AgentTransientSnapshot) {
        struct Reply: Decodable { let detail: AgentSessionDetail }
        guard let data = try? JSONEncoder().encode(snapshot),
              let snapObj = try? JSONSerialization.jsonObject(with: data) else { return }
        if let reply = try? bridge.rpc(["op": "promote_qa", "transient": snapObj], decode: Reply.self) {
            activeSessionID = reply.detail.session.id
            messages = reply.detail.messages
            toolRuns = reply.detail.tool_runs
            if let ws = reply.detail.session.workspace_dir, !ws.isEmpty {
                workspaceDir = ws
            }
            loadSessions()
            onRequestOpenWindow?()
        }
    }

    func sendMessage(overridePrompt: String? = nil, context: AgentContextPayload = .init()) {
        let prompt = (overridePrompt ?? composerText).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !prompt.isEmpty, activeRunID == nil else { return }
        guard let provider = resolveProvider(selectedProviderID, selectedModelOverride) else {
            errorBanner = L10n.t("agent.configure_provider_hint")
            return
        }
        if overridePrompt == nil { composerText = "" }
        errorBanner = nil
        statusBanner = nil
        streamingText = ""
        streamingThinking = ""
        liveTools = []
        pendingApproval = nil

        var enrichedCtx = context
        if enrichedCtx.active_skill == nil {
            enrichedCtx.active_skill = activeSkillSlug
        }

        let req = AgentRunRequestPayload(
            session_id: activeSessionID,
            prompt: prompt,
            mode: "workspace_agent",
            approval_policy: approvalPolicy.rawValue,
            thinking_level: thinkingLevel.rawValue,
            workspace_dir: workspaceDir,
            provider: provider,
            context: enrichedCtx,
            max_steps: nil,
            locale: L10n.current.rawValue
        )

        // Optimistically show user message in timeline before Rust persists it.
        let optimisticSeq = (messages.last?.seq ?? 0) + 1
        messages.append(AgentStoredMessage(
            id: -Int64(Date().timeIntervalSince1970 * 1000),
            session_id: activeSessionID ?? "pending",
            seq: optimisticSeq,
            role: "user",
            content: prompt,
            tool_calls_json: nil,
            tool_call_id: nil,
            context_json: nil,
            usage_json: nil,
            created_at: Int64(Date().timeIntervalSince1970 * 1000)
        ))

        do {
            let runID = try bridge.startRun(req) { [weak self] event in
                Task { @MainActor [weak self] in
                    self?.handleWorkspaceEvent(event)
                }
            }
            activeRunID = runID
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    /// Runs `ai <prompt>` / `qa <prompt>` inside the floating launcher card (`LauncherQuick` mode).
    /// Automatically escalates to the persistent AI window if an L1/L2 tool is requested.
    @discardableResult
    func startLauncherQuickRun(
        prompt: String,
        context: AgentContextPayload,
        onDelta: @escaping (String) -> Void,
        onCitations: @escaping ([RagCitationPayload]) -> Void,
        onToolHint: @escaping (String?) -> Void,
        onFinished: @escaping (String, AgentTransientSnapshot?, Bool) -> Void,
        onError: @escaping (String) -> Void
    ) -> Bool {
        cancelLauncherQuickRun()
        guard let provider = resolveProvider(selectedProviderID, selectedModelOverride) else {
            onError(L10n.t("agent.configure_provider_hint"))
            return false
        }
        let req = AgentRunRequestPayload(
            session_id: nil,
            prompt: prompt,
            mode: "launcher_quick",
            approval_policy: approvalPolicy.rawValue,
            thinking_level: thinkingLevel.rawValue,
            workspace_dir: context.scope_dir ?? workspaceDir,
            provider: provider,
            context: context,
            max_steps: nil,
            locale: L10n.current.rawValue
        )
        quickOnDelta = onDelta
        quickOnCitations = onCitations
        quickOnToolHint = onToolHint
        quickOnFinished = onFinished
        quickOnError = onError

        do {
            let runID = try bridge.startRun(req) { [weak self] event in
                Task { @MainActor [weak self] in
                    self?.handleQuickOrEscalatedEvent(event)
                }
            }
            quickRunID = runID
            return true
        } catch {
            clearQuickCallbacks()
            onError(error.localizedDescription)
            return false
        }
    }

    func cancelLauncherQuickRun() {
        if let qid = quickRunID {
            bridge.cancelRun(qid)
            quickRunID = nil
        }
        clearQuickCallbacks()
    }

    func cancelActiveRun() {
        if let rid = activeRunID {
            bridge.cancelRun(rid)
        }
    }

    func submitApproval(_ decision: String, note: String? = nil) {
        guard let prompt = pendingApproval else { return }
        pendingApproval = nil
        terminalHandoffCopied = false
        _ = bridge.submitApproval(runID: prompt.run_id, approvalID: prompt.approval_id, decision: decision, note: note)
    }

    func openApprovalCommandInTerminal() {
        guard let prompt = pendingApproval, let cmd = prompt.command_preview else { return }
        let full = if let cwd = prompt.cwd, !cwd.isEmpty {
            "cd \(shellSingleQuote(cwd)) && \(cmd)"
        } else {
            cmd
        }
        _ = ClipboardManager.writeInternalString(full, to: .general)
        terminalHandoffCopied = true
        let termURL = URL(fileURLWithPath: "/System/Applications/Utilities/Terminal.app")
        NSWorkspace.shared.openApplication(at: termURL, configuration: NSWorkspace.OpenConfiguration())
    }

    func shutdown() {
        cancelLauncherQuickRun()
        cancelActiveRun()
        bridge.close()
    }

    // MARK: - Event Handling

    private func handleQuickOrEscalatedEvent(_ event: AgentEventPayload) {
        // Once escalated to window, hand off all subsequent events cleanly to workspace handler.
        if activeRunID != nil, quickRunID == nil {
            handleWorkspaceEvent(event)
            return
        }
        switch event {
        case .runStarted:
            break
        case .escalatedToWindow(let runID, let sessionID, _, _):
            guard runID == quickRunID else { return }
            quickRunID = nil
            clearQuickCallbacks()
            activeRunID = runID
            activeSessionID = sessionID
            streamingText = ""
            streamingThinking = ""
            liveTools = []
            selectSession(sessionID)
            loadSessions()
            onRequestOpenWindow?()
        case .textDelta(let runID, _, let delta):
            guard runID == quickRunID else { return }
            quickOnToolHint?(nil)
            quickOnDelta?(delta)
        case .citations(let runID, _, let cites):
            guard runID == quickRunID else { return }
            quickOnCitations?(cites)
        case .toolStart(let runID, _, _, let toolName, _, let summary):
            guard runID == quickRunID else { return }
            quickOnToolHint?("\(toolName): \(summary)")
        case .toolDone(let runID, _, _):
            guard runID == quickRunID else { return }
            quickOnToolHint?(nil)
        case .turnDone(let runID, _, let answer, let cites, _, let transient, let cancelled):
            guard runID == quickRunID else { return }
            if !cites.isEmpty { quickOnCitations?(cites) }
            let finish = quickOnFinished
            quickRunID = nil
            clearQuickCallbacks()
            finish?(answer, transient, cancelled)
        case .error(let runID, _, _, let message):
            guard runID == quickRunID else { return }
            let errCb = quickOnError
            quickRunID = nil
            clearQuickCallbacks()
            errCb?(message)
        default:
            break
        }
    }

    private func handleWorkspaceEvent(_ event: AgentEventPayload) {
        switch event {
        case .runStarted(let runID, let sid, _):
            guard runID == activeRunID else { return }
            if let sid {
                activeSessionID = sid
                loadSessions()
            }
        case .textDelta(let runID, let sid, let delta):
            guard runID == activeRunID else { return }
            if let sid, activeSessionID == nil { activeSessionID = sid }
            streamingText += delta
        case .thinkingDelta(let runID, _, let delta):
            guard runID == activeRunID else { return }
            streamingThinking += delta
        case .toolStart(let runID, _, let callID, let name, let risk, let summary):
            guard runID == activeRunID else { return }
            // Any text streamed immediately before a tool call is intermediate planning/thinking, not final reply.
            let preTool = streamingText.trimmingCharacters(in: .whitespacesAndNewlines)
            if !preTool.isEmpty {
                if !streamingThinking.isEmpty { streamingThinking += "\n\n" }
                streamingThinking += preTool
                streamingText = ""
            }
            liveTools.append(LiveToolActivity(
                id: callID,
                toolName: name,
                riskLevel: risk,
                summary: summary,
                output: "",
                status: "running",
                diffPreview: nil,
                backupPath: nil,
                toolRunID: nil,
                durationMs: 0
            ))
        case .approvalRequired(let prompt):
            guard prompt.run_id == activeRunID else { return }
            pendingApproval = prompt
            terminalHandoffCopied = false
            onRequestOpenWindow?()
        case .toolOutputDelta(let runID, _, let callID, let chunk):
            guard runID == activeRunID else { return }
            if let idx = liveTools.firstIndex(where: { $0.id == callID }) {
                liveTools[idx].output += chunk
            }
        case .toolDone(let runID, _, let tr):
            guard runID == activeRunID else { return }
            if let idx = liveTools.lastIndex(where: { $0.toolName == tr.tool_name && $0.status == "running" }) {
                liveTools[idx].status = tr.status
                liveTools[idx].diffPreview = tr.diff_preview
                liveTools[idx].backupPath = tr.backup_path
                liveTools[idx].toolRunID = tr.id
                liveTools[idx].durationMs = tr.duration_ms
                if liveTools[idx].output.isEmpty {
                    liveTools[idx].output = tr.output_summary
                }
            }
        case .memoryUpdated(let runID, _):
            guard runID == activeRunID else { return }
            loadMemory()
        case .workflowSaved(let runID, let kind, let name, _):
            guard runID == activeRunID else { return }
            loadSkills()
            if kind == "lumen_script" {
                onReloadScripts?()
            }
            statusBanner = L10n.t("agent.workflow_saved", ["name": name])
        case .turnDone(let runID, let sid, _, _, _, _, _):
            guard runID == activeRunID else { return }
            activeRunID = nil
            pendingApproval = nil
            streamingText = ""
            streamingThinking = ""
            liveTools = []
            if let sid = sid ?? activeSessionID {
                selectSession(sid)
            }
            loadSessions()
        case .error(let runID, _, _, let message):
            guard runID == activeRunID else { return }
            activeRunID = nil
            pendingApproval = nil
            errorBanner = message
            if let sid = activeSessionID {
                selectSession(sid)
            }
            loadSessions()
        default:
            break
        }
    }

    private func clearQuickCallbacks() {
        quickOnDelta = nil
        quickOnCitations = nil
        quickOnToolHint = nil
        quickOnFinished = nil
        quickOnError = nil
    }

    private func shellSingleQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
