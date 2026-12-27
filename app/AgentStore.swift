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

enum AgentErrorPrimaryAction: Equatable {
    case retry
    case openSettings
    case none
}

struct AgentErrorBannerState: Equatable {
    let id: UUID
    let code: String
    let titleKey: String
    let hintKey: String
    let retryAfterSecs: Int?
    let primaryAction: AgentErrorPrimaryAction
    let technicalDetail: String?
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
    /// Memoized grouped turns — rebuilt only when `messages` or `toolRuns` change so
    /// historical `JSONSerialization` never re-runs per streaming token.
    @Published private(set) var groupedTurns: [AgentConversationTurn] = []

    @Published var composerText = ""
    @Published var attachedFiles: [String] = []
    @Published var workspaceDir: String = NSHomeDirectory()
    @Published var activeSkillSlug: String?

    @Published private(set) var activeRunID: String?
    @Published private(set) var runningSessionIDs: Set<String> = []
    @Published private(set) var pendingApprovalSessionIDs: Set<String> = []
    @Published private(set) var streamingText = ""
    @Published private(set) var streamingThinking = ""
    @Published private(set) var liveTools: [LiveToolActivity] = []
    @Published private(set) var pendingApproval: AgentApprovalPrompt?
    @Published private(set) var statusBanner: String?
    @Published private(set) var errorBanner: AgentErrorBannerState?
    @Published private(set) var terminalHandoffCopied = false

    @Published var memoryDraft = ""
    @Published private(set) var memoryPath = ""
    @Published private(set) var memoryMaxBytes = 12_288
    @Published private(set) var memorySavedNotice = false
    @Published private(set) var skills: [AgentSkillSummary] = []

    private struct FailedTurnRequest {
        let prompt: String
        let context: AgentContextPayload
        let sessionID: String?
        let workspaceDir: String
    }

    /// Per-run live state so background sessions never bleed events into the active session.
    private struct LiveRunState {
        let runID: String
        var sessionID: String?
        var turnRequest: FailedTurnRequest? = nil
        var streamingText: String = ""
        var streamingThinking: String = ""
        var liveTools: [LiveToolActivity] = []
        var pendingApproval: AgentApprovalPrompt? = nil
    }

    private var runsByID: [String: LiveRunState] = [:]
    private var lastFailedTurn: FailedTurnRequest?
    private var pendingTextDelta = ""
    private var pendingThinkingDelta = ""
    private var deltaFlushTask: Task<Void, Never>?

    private let bridge: AgentBridge
    private let resolveProvider: (UUID?, String?) -> AgentProviderPayload?
    private let listProviders: () -> [TranslationProvider]
    private let fetchModels: (UUID) async -> [String]
    private let resolveWebSearch: (Bool) -> AgentWebSearchPayload?
    var onRequestOpenWindow: (() -> Void)?
    var onOpenCitation: ((RagCitationPayload) -> Void)?
    var onReloadScripts: (() -> Void)?
    var searchIndexFiles: ((String, @escaping ([SearchHit]) -> Void) -> Void)?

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
        fetchModels: @escaping (UUID) async -> [String] = { _ in [] },
        resolveWebSearch: ((Bool) -> AgentWebSearchPayload?)? = nil
    ) {
        self.bridge = bridge
        self.resolveProvider = resolveProvider
        self.listProviders = listProviders
        self.fetchModels = fetchModels
        self.resolveWebSearch = resolveWebSearch ?? { allowLanHttp in
            AgentWebSearchSettings.resolvePayload(
                from: .standard,
                secrets: LocalTranslationSecrets(),
                allowLanHttp: allowLanHttp
            )
        }
    }

    var isRunning: Bool { activeRunID != nil }
    var canRetryLastError: Bool { lastFailedTurn != nil && activeRunID == nil }

    func dismissErrorBanner() {
        errorBanner = nil
    }

    func retryLastFailedTurn() {
        guard let failed = lastFailedTurn, activeRunID == nil else { return }
        if !failed.workspaceDir.isEmpty {
            workspaceDir = failed.workspaceDir
        }
        if let sid = failed.sessionID, !sid.isEmpty {
            activeSessionID = sid
        }
        sendMessage(overridePrompt: failed.prompt, context: failed.context, isRetry: true)
    }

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

    func attachFiles(_ paths: [String]) {
        for raw in paths {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, !attachedFiles.contains(trimmed) else { continue }
            attachedFiles.append(trimmed)
        }
    }

    func removeAttachedFile(_ path: String) {
        attachedFiles.removeAll { $0 == path }
    }

    func clearAttachedFiles() {
        attachedFiles.removeAll()
    }

    func openWithSelectedFiles(_ paths: [String], prompt: String? = nil, workspace: String? = nil) {
        startNewSession(workspace: workspace)
        attachFiles(paths)
        if let prompt, !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            composerText = prompt
        }
        onRequestOpenWindow?()
    }

    private func rebuildGroupedTurns() {
        groupedTurns = groupConversationTurns(messages: messages, toolRuns: toolRuns)
    }

    private func flushPendingDeltas() {
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        if !pendingTextDelta.isEmpty {
            let chunk = pendingTextDelta
            pendingTextDelta = ""
            streamingText += chunk
            if let rid = activeRunID, var run = runsByID[rid] {
                run.streamingText = streamingText
                runsByID[rid] = run
            }
        }
        if !pendingThinkingDelta.isEmpty {
            let chunk = pendingThinkingDelta
            pendingThinkingDelta = ""
            streamingThinking += chunk
            if let rid = activeRunID, var run = runsByID[rid] {
                run.streamingThinking = streamingThinking
                runsByID[rid] = run
            }
        }
    }

    private func scheduleDeltaFlush() {
        guard deltaFlushTask == nil else { return }
        deltaFlushTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(33))
            guard !Task.isCancelled, let self else { return }
            self.flushPendingDeltas()
        }
    }

    private func syncSessionActivityIndicators() {
        var nextRunning = Set<String>()
        var nextPendingApproval = Set<String>()
        for run in runsByID.values {
            guard let sid = run.sessionID, !sid.isEmpty else { continue }
            nextRunning.insert(sid)
            if run.pendingApproval != nil {
                nextPendingApproval.insert(sid)
            }
        }
        if runningSessionIDs != nextRunning {
            runningSessionIDs = nextRunning
        }
        if pendingApprovalSessionIDs != nextPendingApproval {
            pendingApprovalSessionIDs = nextPendingApproval
        }
    }

    func registerLiveRun(runID: String, sessionID: String?, makeActive: Bool = true) {
        runsByID[runID] = LiveRunState(
            runID: runID,
            sessionID: sessionID
        )
        if makeActive {
            activeRunID = runID
            if let sessionID, !sessionID.isEmpty {
                activeSessionID = sessionID
            }
        }
        syncSessionActivityIndicators()
    }

    private func syncVisibleLiveState(forSessionID sessionID: String?) {
        flushPendingDeltas()
        if let sid = sessionID,
           let matching = runsByID.values.first(where: { $0.sessionID == sid }) {
            activeRunID = matching.runID
            streamingText = matching.streamingText
            streamingThinking = matching.streamingThinking
            liveTools = matching.liveTools
            pendingApproval = matching.pendingApproval
        } else {
            activeRunID = nil
            streamingText = ""
            streamingThinking = ""
            liveTools = []
            pendingApproval = nil
        }
    }

    func selectSession(_ id: String) {
        flushPendingDeltas()
        struct Reply: Decodable { let detail: AgentSessionDetail? }
        guard let reply = try? bridge.rpc(["op": "get_session", "session_id": id], decode: Reply.self),
              let detail = reply.detail else { return }
        activeSessionID = detail.session.id
        messages = detail.messages
        toolRuns = detail.tool_runs
        rebuildGroupedTurns()
        if let ws = detail.session.workspace_dir, !ws.isEmpty {
            workspaceDir = ws
        }
        syncVisibleLiveState(forSessionID: detail.session.id)
        errorBanner = nil
        lastFailedTurn = nil
        statusBanner = nil
    }

    func startNewSession(workspace: String? = nil) {
        flushPendingDeltas()
        // If a run is still in-flight without a persisted session ID yet, cancel it cleanly
        // so its events can never bleed into the fresh draft.
        if let rid = activeRunID, let run = runsByID[rid], run.sessionID == nil {
            bridge.cancelRun(rid)
            runsByID.removeValue(forKey: rid)
            syncSessionActivityIndicators()
        }
        activeSessionID = nil
        activeRunID = nil
        messages = []
        toolRuns = []
        groupedTurns = []
        streamingText = ""
        streamingThinking = ""
        liveTools = []
        pendingApproval = nil
        errorBanner = nil
        lastFailedTurn = nil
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
            errorBanner = makeErrorBanner(
                code: classifyClientErrorCode(error.localizedDescription),
                message: error.localizedDescription,
                retryable: false,
                suggestedAction: "dismiss",
                retryAfterSecs: nil,
                technicalDetail: error.localizedDescription,
                hasRetryTurn: false
            )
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
            errorBanner = makeErrorBanner(
                code: classifyClientErrorCode(error.localizedDescription),
                message: error.localizedDescription,
                retryable: false,
                suggestedAction: "dismiss",
                retryAfterSecs: nil,
                technicalDetail: error.localizedDescription,
                hasRetryTurn: false
            )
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
            rebuildGroupedTurns()
            syncVisibleLiveState(forSessionID: reply.detail.session.id)
            if let ws = reply.detail.session.workspace_dir, !ws.isEmpty {
                workspaceDir = ws
            }
            loadSessions()
            onRequestOpenWindow?()
        }
    }

    func sendMessage(
        overridePrompt: String? = nil,
        context: AgentContextPayload = .init(),
        isRetry: Bool = false
    ) {
        let prompt = (overridePrompt ?? composerText).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !prompt.isEmpty, activeRunID == nil else { return }
        guard let provider = resolveProvider(selectedProviderID, selectedModelOverride) else {
            lastFailedTurn = FailedTurnRequest(
                prompt: prompt,
                context: context,
                sessionID: activeSessionID,
                workspaceDir: workspaceDir
            )
            errorBanner = makeErrorBanner(
                code: "provider_unconfigured",
                message: L10n.t("agent.configure_provider_hint"),
                retryable: false,
                suggestedAction: "open_settings",
                retryAfterSecs: nil,
                technicalDetail: nil,
                hasRetryTurn: false
            )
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
        if !attachedFiles.isEmpty {
            var merged = enrichedCtx.selected_files
            for path in attachedFiles where !merged.contains(path) {
                merged.append(path)
            }
            enrichedCtx.selected_files = merged
            attachedFiles = []
        }

        let turnRequest = FailedTurnRequest(
            prompt: prompt,
            context: enrichedCtx,
            sessionID: activeSessionID,
            workspaceDir: workspaceDir
        )

        let req = AgentRunRequestPayload(
            session_id: activeSessionID,
            prompt: prompt,
            mode: "workspace_agent",
            approval_policy: approvalPolicy.rawValue,
            thinking_level: thinkingLevel.rawValue,
            workspace_dir: workspaceDir,
            provider: provider,
            context: enrichedCtx,
            web_search: resolveWebSearch(provider.allow_lan_http),
            max_steps: nil,
            locale: L10n.current.rawValue
        )

        // Optimistically show user message in timeline before Rust persists it,
        // avoiding a duplicate bubble when retrying an already-visible failed turn.
        let alreadyHasTrailingUserPrompt =
            isRetry && messages.last?.role == "user" && messages.last?.content == prompt
        if !alreadyHasTrailingUserPrompt {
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
            rebuildGroupedTurns()
        }

        do {
            let runID = try bridge.startRun(req) { [weak self] event in
                Task { @MainActor [weak self] in
                    self?.handleWorkspaceEvent(event)
                }
            }
            lastFailedTurn = nil
            registerLiveRun(
                runID: runID,
                sessionID: activeSessionID,
                makeActive: true
            )
            runsByID[runID]?.turnRequest = turnRequest
        } catch {
            lastFailedTurn = turnRequest
            let rawMsg = error.localizedDescription
            let code = classifyClientErrorCode(rawMsg)
            errorBanner = makeErrorBanner(
                code: code,
                message: rawMsg,
                retryable: nil,
                suggestedAction: nil,
                retryAfterSecs: nil,
                technicalDetail: rawMsg,
                hasRetryTurn: true
            )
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
            web_search: resolveWebSearch(provider.allow_lan_http),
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
        runsByID[prompt.run_id]?.pendingApproval = nil
        syncSessionActivityIndicators()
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
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        cancelLauncherQuickRun()
        for rid in runsByID.keys {
            bridge.cancelRun(rid)
        }
        runsByID.removeAll()
        syncSessionActivityIndicators()
        cancelActiveRun()
        bridge.close()
    }

    // MARK: - Event Handling

    func handleQuickOrEscalatedEvent(_ event: AgentEventPayload) {
        // Once escalated to window, hand off all subsequent events cleanly to workspace handler.
        if quickRunID == nil {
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
            runsByID[runID] = LiveRunState(runID: runID, sessionID: sessionID)
            syncSessionActivityIndicators()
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
        case .toolDone(let runID, _, _, _):
            guard runID == quickRunID else { return }
            quickOnToolHint?(nil)
        case .turnDone(let runID, _, let answer, let cites, _, let transient, let cancelled):
            guard runID == quickRunID else { return }
            if !cites.isEmpty { quickOnCitations?(cites) }
            let finish = quickOnFinished
            quickRunID = nil
            clearQuickCallbacks()
            finish?(answer, transient, cancelled)
        case .error(let runID, _, let code, let message, _, _, _, _):
            guard runID == quickRunID else { return }
            let errCb = quickOnError
            quickRunID = nil
            clearQuickCallbacks()
            let banner = makeErrorBanner(
                code: code,
                message: message,
                retryable: nil,
                suggestedAction: nil,
                retryAfterSecs: nil,
                technicalDetail: message,
                hasRetryTurn: false
            )
            errCb?(L10n.t(banner.titleKey))
        default:
            break
        }
    }

    func handleWorkspaceEvent(_ event: AgentEventPayload) {
        switch event {
        case .runStarted(let runID, let sid, _):
            guard var run = runsByID[runID] else { return }
            if let sid {
                run.sessionID = sid
                runsByID[runID] = run
                syncSessionActivityIndicators()
                if runID == activeRunID {
                    activeSessionID = sid
                }
                loadSessions()
            }
        case .textDelta(let runID, let sid, let delta):
            guard var run = runsByID[runID] else { return }
            var sessionAssigned = false
            if let sid, run.sessionID == nil {
                run.sessionID = sid
                sessionAssigned = true
                if runID == activeRunID && activeSessionID == nil {
                    activeSessionID = sid
                }
            }
            if runID == activeRunID {
                runsByID[runID] = run
                pendingTextDelta += delta
                scheduleDeltaFlush()
            } else {
                run.streamingText += delta
                runsByID[runID] = run
            }
            if sessionAssigned {
                syncSessionActivityIndicators()
            }
        case .thinkingDelta(let runID, _, let delta):
            guard var run = runsByID[runID] else { return }
            if runID == activeRunID {
                pendingThinkingDelta += delta
                scheduleDeltaFlush()
            } else {
                run.streamingThinking += delta
                runsByID[runID] = run
            }
        case .toolStart(let runID, _, let callID, let name, let risk, let summary):
            guard var run = runsByID[runID] else { return }
            if runID == activeRunID { flushPendingDeltas(); run = runsByID[runID] ?? run }
            // Any text streamed immediately before a tool call is intermediate planning/thinking, not final reply.
            let preTool = run.streamingText.trimmingCharacters(in: .whitespacesAndNewlines)
            if !preTool.isEmpty {
                if !run.streamingThinking.isEmpty { run.streamingThinking += "\n\n" }
                run.streamingThinking += preTool
                run.streamingText = ""
            }
            run.liveTools.append(LiveToolActivity(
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
            runsByID[runID] = run
            if runID == activeRunID {
                streamingThinking = run.streamingThinking
                streamingText = run.streamingText
                liveTools = run.liveTools
            }
        case .approvalRequired(let prompt):
            guard var run = runsByID[prompt.run_id] else { return }
            if run.sessionID == nil, !prompt.session_id.isEmpty {
                run.sessionID = prompt.session_id
            }
            run.pendingApproval = prompt
            runsByID[prompt.run_id] = run
            syncSessionActivityIndicators()
            if prompt.run_id == activeRunID {
                pendingApproval = prompt
                terminalHandoffCopied = false
            } else if !prompt.session_id.isEmpty {
                selectSession(prompt.session_id)
            }
            onRequestOpenWindow?()
        case .toolOutputDelta(let runID, _, let callID, let chunk):
            guard var run = runsByID[runID] else { return }
            if let idx = run.liveTools.firstIndex(where: { $0.id == callID }) {
                run.liveTools[idx].output += chunk
                runsByID[runID] = run
                if runID == activeRunID {
                    liveTools = run.liveTools
                }
            }
        case .toolDone(let runID, _, let toolCallID, let tr):
            guard var run = runsByID[runID] else { return }
            let matchIdx: Int? = {
                if let cid = toolCallID, !cid.isEmpty,
                   let exact = run.liveTools.firstIndex(where: { $0.id == cid }) {
                    return exact
                }
                if let byRunID = run.liveTools.firstIndex(where: { !$0.id.isEmpty && $0.id == tr.id }) {
                    return byRunID
                }
                return run.liveTools.lastIndex(where: { $0.toolName == tr.tool_name && $0.status == "running" })
            }()
            if let idx = matchIdx {
                run.liveTools[idx].status = tr.status
                run.liveTools[idx].diffPreview = tr.diff_preview
                run.liveTools[idx].backupPath = tr.backup_path
                run.liveTools[idx].toolRunID = tr.id
                run.liveTools[idx].durationMs = tr.duration_ms
                if run.liveTools[idx].output.isEmpty {
                    run.liveTools[idx].output = tr.output_summary
                }
                runsByID[runID] = run
                if runID == activeRunID {
                    liveTools = run.liveTools
                }
            }
        case .memoryUpdated(let runID, _):
            guard runsByID[runID] != nil else { return }
            loadMemory()
        case .workflowSaved(let runID, let kind, let name, _):
            guard runsByID[runID] != nil else { return }
            loadSkills()
            if kind == "lumen_script" {
                onReloadScripts?()
            }
            if runID == activeRunID {
                statusBanner = L10n.t("agent.workflow_saved", ["name": name])
            }
        case .turnDone(let runID, let sid, _, _, _, _, _):
            guard let finished = runsByID.removeValue(forKey: runID) else { return }
            syncSessionActivityIndicators()
            let targetSID = sid ?? finished.sessionID
            if runID == activeRunID {
                flushPendingDeltas()
                activeRunID = nil
                pendingApproval = nil
                streamingText = ""
                streamingThinking = ""
                liveTools = []
                if let targetSID {
                    selectSession(targetSID)
                }
            } else if let targetSID, targetSID == activeSessionID {
                selectSession(targetSID)
            }
            loadSessions()
        case .error(
            let runID,
            let sid,
            let code,
            let message,
            let retryable,
            let suggestedAction,
            let retryAfterSecs,
            let technicalDetail
        ):
            guard let failed = runsByID.removeValue(forKey: runID) else { return }
            syncSessionActivityIndicators()
            let targetSID = sid ?? failed.sessionID
            let retryTurn = failed.turnRequest.map {
                FailedTurnRequest(
                    prompt: $0.prompt,
                    context: $0.context,
                    sessionID: targetSID ?? $0.sessionID,
                    workspaceDir: $0.workspaceDir
                )
            }
            if runID == activeRunID {
                flushPendingDeltas()
                activeRunID = nil
                pendingApproval = nil
                if let targetSID {
                    selectSession(targetSID)
                }
                lastFailedTurn = retryTurn
                errorBanner = makeErrorBanner(
                    code: code,
                    message: message,
                    retryable: retryable,
                    suggestedAction: suggestedAction,
                    retryAfterSecs: retryAfterSecs,
                    technicalDetail: technicalDetail ?? message,
                    hasRetryTurn: retryTurn != nil
                )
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

    private func classifyClientErrorCode(_ raw: String) -> String {
        let lower = raw.lowercased()
        if lower.contains("http 401") || lower.contains("http 403") || lower.contains("unauthorized") || lower.contains("invalid api key") {
            return "auth"
        }
        if lower.contains("http 429") || lower.contains("rate limit") || lower.contains("too many requests") {
            return "rate_limited"
        }
        if lower.contains("http 500") || lower.contains("http 502") || lower.contains("http 503") || lower.contains("http 504") || lower.contains("http 529") || lower.contains("service unavailable") {
            return "server_error"
        }
        if lower.contains("already has an active run") {
            return "active_run"
        }
        if lower.contains("requires native host transport") || lower.contains("unsupported provider url scheme") {
            return "unsupported_transport"
        }
        if lower.contains("provider model must not be empty") || lower.contains("configure an ai provider") || lower.contains("no provider") {
            return "provider_unconfigured"
        }
        if lower.contains("http 400") || lower.contains("http 404") || lower.contains("http 413") || lower.contains("http 422") || lower.contains("prompt must not be empty") || lower.contains("invalid request") {
            return "invalid_request"
        }
        if lower.contains("timed out") || lower.contains("timeout") {
            return "timeout"
        }
        if lower.contains("redirect") {
            return "redirected"
        }
        if lower.contains("connect") || lower.contains("transport") || lower.contains("network") {
            return "transport"
        }
        return "agent_error"
    }

    private func makeErrorBanner(
        code: String,
        message: String,
        retryable: Bool?,
        suggestedAction: String?,
        retryAfterSecs: Int?,
        technicalDetail: String?,
        hasRetryTurn: Bool
    ) -> AgentErrorBannerState {
        let normalizedCode: String
        switch code {
        case "no_provider":
            normalizedCode = "provider_unconfigured"
        case "start_failed", "agent_panic":
            normalizedCode = classifyClientErrorCode(message)
        default:
            normalizedCode = code.isEmpty ? "agent_error" : code
        }

        let (titleKey, hintKey, defaultAction): (String, String, AgentErrorPrimaryAction) = {
            switch normalizedCode {
            case "rate_limited":
                return ("agent.err_rate_limited_title", "agent.err_rate_limited_hint", .retry)
            case "server_error":
                return ("agent.err_server_error_title", "agent.err_server_error_hint", .retry)
            case "timeout":
                return ("agent.err_timeout_title", "agent.err_timeout_hint", .retry)
            case "transport":
                return ("agent.err_transport_title", "agent.err_transport_hint", .retry)
            case "redirected":
                return ("agent.err_redirected_title", "agent.err_redirected_hint", .retry)
            case "auth":
                return ("agent.err_auth_title", "agent.err_auth_hint", .openSettings)
            case "provider_unconfigured":
                return ("agent.err_provider_unconfigured_title", "agent.err_provider_unconfigured_hint", .openSettings)
            case "unsupported_transport":
                return ("agent.err_unsupported_transport_title", "agent.err_unsupported_transport_hint", .openSettings)
            case "active_run":
                return ("agent.err_active_run_title", "agent.err_active_run_hint", .retry)
            case "invalid_request":
                return ("agent.err_invalid_request_title", "agent.err_invalid_request_hint", .none)
            default:
                return ("agent.err_agent_error_title", "agent.err_agent_error_hint", .retry)
            }
        }()

        let isSettingsCode = normalizedCode == "auth"
            || normalizedCode == "provider_unconfigured"
            || normalizedCode == "unsupported_transport"

        let resolvedAction: AgentErrorPrimaryAction = {
            if isSettingsCode || suggestedAction == "open_settings" {
                return .openSettings
            }
            if suggestedAction == "dismiss" || retryable == false {
                return .none
            }
            if defaultAction == .retry && hasRetryTurn {
                return .retry
            }
            return .none
        }()

        let cleanedDetail = (technicalDetail ?? message).trimmingCharacters(in: .whitespacesAndNewlines)
        return AgentErrorBannerState(
            id: UUID(),
            code: normalizedCode,
            titleKey: titleKey,
            hintKey: hintKey,
            retryAfterSecs: retryAfterSecs,
            primaryAction: resolvedAction,
            technicalDetail: cleanedDetail.isEmpty ? nil : cleanedDetail
        )
    }

    private func shellSingleQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
