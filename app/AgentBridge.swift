import Foundation

// MARK: - Cross-Platform Agent Payloads (mirrors src/agent/types.rs)

struct AgentProviderPayload: Codable, Equatable, Sendable {
    var id: String
    var name: String
    var base_url: String
    var model: String
    var api_key: String?
    var api_format: String
    var allow_lan_http: Bool = false
}

struct AgentContextPayload: Codable, Equatable, Sendable {
    var selected_text: String?
    var scope_dir: String?
    var selected_files: [String]
    var rag_citations: [RagCitationPayload]
    var grounded_context: String?
    var active_skill: String?

    init(
        selectedText: String? = nil,
        scopeDir: String? = nil,
        selectedFiles: [String] = [],
        ragCitations: [RagCitationPayload] = [],
        groundedContext: String? = nil,
        activeSkill: String? = nil
    ) {
        self.selected_text = selectedText
        self.scope_dir = scopeDir
        self.selected_files = selectedFiles
        self.rag_citations = ragCitations
        self.grounded_context = groundedContext
        self.active_skill = activeSkill
    }
}

struct AgentRunRequestPayload: Codable, Sendable {
    var session_id: String?
    var prompt: String
    var mode: String
    var approval_policy: String
    var thinking_level: String
    var workspace_dir: String?
    var provider: AgentProviderPayload
    var context: AgentContextPayload
    var web_search: AgentWebSearchPayload? = nil
    var max_steps: Int?
    var locale: String?
}

@objc(LumenMiraDiscoveryFFIBridge)
final class LumenMiraDiscoveryFFIBridge: NSObject, LumenMiraDiscoveryFFIProviding {
    @objc static func discoverJSON(_ baseURL: NSString?, allowLanHttp: Bool) -> NSString? {
        let ptr: UnsafeMutablePointer<CChar>?
        if let raw = baseURL as String?, !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            ptr = raw.withCString { lumen_discover_mira_json($0, allowLanHttp) }
        } else {
            ptr = lumen_discover_mira_json(nil, allowLanHttp)
        }
        guard let ptr else { return nil }
        defer { lumen_string_free(ptr) }
        return String(cString: ptr) as NSString
    }
}

@objc(LumenTranslationPromptFFIBridge)
final class LumenTranslationPromptFFIBridge: NSObject, LumenTranslationPromptFFIProviding {
    @objc static func buildOrSanitizeJSON(_ requestJSON: NSString) -> NSString? {
        let raw = requestJSON as String
        guard let ptr = raw.withCString({ lumen_domain_translation_prompt_json($0) }) else {
            return nil
        }
        defer { lumen_string_free(ptr) }
        return String(cString: ptr) as NSString
    }
}

struct AgentSessionSummary: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let title: String
    let workspace_dir: String?
    let provider_id: String?
    let model_id: String?
    let pinned: Bool
    let archived: Bool
    let message_count: Int
    let created_at: Int64
    let updated_at: Int64
    let preview: String?
}

struct AgentStoredMessage: Codable, Equatable, Identifiable, Sendable {
    let id: Int64
    let session_id: String
    let seq: Int64
    let role: String
    let content: String
    let tool_calls_json: String?
    let tool_call_id: String?
    let context_json: String?
    let usage_json: String?
    let created_at: Int64
}

struct AgentStoredToolRun: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let session_id: String
    let message_id: Int64?
    let tool_name: String
    let risk_level: String
    let args_json: String
    let approval_state: String
    let status: String
    let exit_code: Int32?
    let output_summary: String
    let diff_preview: String?
    let backup_path: String?
    let duration_ms: UInt64
    let created_at: Int64
}

struct AgentSessionDetail: Codable, Equatable, Sendable {
    let session: AgentSessionSummary
    let messages: [AgentStoredMessage]
    let tool_runs: [AgentStoredToolRun]
}

struct AgentApprovalPrompt: Codable, Equatable, Identifiable, Sendable {
    var id: String { approval_id }
    let approval_id: String
    let run_id: String
    let session_id: String
    let tool_call_id: String
    let tool_name: String
    let risk_level: String
    let title: String
    let summary: String
    let args_json: String
    let diff_preview: String?
    let command_preview: String?
    let cwd: String?
    let requires_terminal_handoff: Bool
    let timeout_secs: UInt64?
}

struct AgentTransientSnapshot: Codable, Equatable, Sendable {
    let prompt: String
    let answer: String
    let workspace_dir: String?
    let provider_id: String?
    let model_id: String?
    let citations: [RagCitationPayload]?
    let tool_runs: [AgentStoredToolRun]?
}

struct AgentTokenUsage: Codable, Equatable, Sendable {
    let prompt_tokens: UInt64
    let completion_tokens: UInt64
}

struct AgentMemoryDocument: Codable, Equatable, Sendable {
    let path: String
    let content: String
    let bytes: Int
    let max_bytes: Int
}

struct AgentSkillSummary: Codable, Equatable, Identifiable, Sendable {
    var id: String { slug }
    let slug: String
    let title: String
    let description: String
    let path: String
    let body: String
}

struct AgentRestoreBackupResult: Codable, Equatable, Sendable {
    let target_path: String
    let backup_path: String
    let restored: Bool
}

enum AgentEventPayload: Sendable {
    case runStarted(runID: String, sessionID: String?, mode: String)
    case escalatedToWindow(runID: String, sessionID: String, toolName: String, riskLevel: String)
    case textDelta(runID: String, sessionID: String?, delta: String)
    case thinkingDelta(runID: String, sessionID: String?, delta: String)
    case citations(runID: String, sessionID: String?, citations: [RagCitationPayload])
    case toolStart(runID: String, sessionID: String?, toolCallID: String, toolName: String, riskLevel: String, summary: String)
    case approvalRequired(prompt: AgentApprovalPrompt)
    case toolOutputDelta(runID: String, sessionID: String?, toolCallID: String, chunk: String)
    case toolDone(runID: String, sessionID: String?, toolCallID: String?, toolRun: AgentStoredToolRun)
    case memoryUpdated(runID: String, bytes: Int)
    case workflowSaved(runID: String, kind: String, name: String, path: String)
    case turnDone(runID: String, sessionID: String?, answer: String, citations: [RagCitationPayload], usage: AgentTokenUsage?, transient: AgentTransientSnapshot?, cancelled: Bool)
    case error(
        runID: String,
        sessionID: String?,
        code: String,
        message: String,
        retryable: Bool? = nil,
        suggestedAction: String? = nil,
        retryAfterSecs: Int? = nil,
        technicalDetail: String? = nil
    )

    static func decode(from data: Data) -> Self? {
        struct Raw: Decodable {
            let type: String
            let run_id: String?
            let session_id: String?
            let mode: String?
            let tool_name: String?
            let risk_level: String?
            let delta: String?
            let citations: [RagCitationPayload]?
            let tool_call_id: String?
            let summary: String?
            let prompt: AgentApprovalPrompt?
            let chunk: String?
            let tool_run: AgentStoredToolRun?
            let bytes: Int?
            let kind: String?
            let name: String?
            let path: String?
            let answer: String?
            let usage: AgentTokenUsage?
            let transient: AgentTransientSnapshot?
            let cancelled: Bool?
            let code: String?
            let message: String?
            let retryable: Bool?
            let suggested_action: String?
            let retry_after_secs: Int?
            let technical_detail: String?
        }
        guard let raw = try? JSONDecoder().decode(Raw.self, from: data) else { return nil }
        switch raw.type {
        case "run_started":
            return .runStarted(runID: raw.run_id ?? "", sessionID: raw.session_id, mode: raw.mode ?? "launcher_quick")
        case "escalated_to_window":
            guard let sid = raw.session_id else { return nil }
            return .escalatedToWindow(runID: raw.run_id ?? "", sessionID: sid, toolName: raw.tool_name ?? "", riskLevel: raw.risk_level ?? "L1")
        case "text_delta":
            return .textDelta(runID: raw.run_id ?? "", sessionID: raw.session_id, delta: raw.delta ?? "")
        case "thinking_delta":
            return .thinkingDelta(runID: raw.run_id ?? "", sessionID: raw.session_id, delta: raw.delta ?? "")
        case "citations":
            return .citations(runID: raw.run_id ?? "", sessionID: raw.session_id, citations: raw.citations ?? [])
        case "tool_start":
            return .toolStart(
                runID: raw.run_id ?? "",
                sessionID: raw.session_id,
                toolCallID: raw.tool_call_id ?? "",
                toolName: raw.tool_name ?? "",
                riskLevel: raw.risk_level ?? "L0",
                summary: raw.summary ?? ""
            )
        case "approval_required":
            guard let prompt = raw.prompt else { return nil }
            return .approvalRequired(prompt: prompt)
        case "tool_output_delta":
            return .toolOutputDelta(runID: raw.run_id ?? "", sessionID: raw.session_id, toolCallID: raw.tool_call_id ?? "", chunk: raw.chunk ?? "")
        case "tool_done":
            guard let tr = raw.tool_run else { return nil }
            return .toolDone(runID: raw.run_id ?? "", sessionID: raw.session_id, toolCallID: raw.tool_call_id, toolRun: tr)
        case "memory_updated":
            return .memoryUpdated(runID: raw.run_id ?? "", bytes: raw.bytes ?? 0)
        case "workflow_saved":
            return .workflowSaved(runID: raw.run_id ?? "", kind: raw.kind ?? "skill", name: raw.name ?? "", path: raw.path ?? "")
        case "turn_done":
            return .turnDone(
                runID: raw.run_id ?? "",
                sessionID: raw.session_id,
                answer: raw.answer ?? "",
                citations: raw.citations ?? [],
                usage: raw.usage,
                transient: raw.transient,
                cancelled: raw.cancelled ?? false
            )
        case "error":
            return .error(
                runID: raw.run_id ?? "",
                sessionID: raw.session_id,
                code: raw.code ?? "agent_error",
                message: raw.message ?? "Unknown agent error",
                retryable: raw.retryable,
                suggestedAction: raw.suggested_action,
                retryAfterSecs: raw.retry_after_secs,
                technicalDetail: raw.technical_detail
            )
        default:
            return nil
        }
    }
}

// MARK: - Native Persistent URLSession Streaming Bridge for Rust FFI

private final class AgentHttpStreamTaskState: @unchecked Sendable {
    let sink: LumenHttpChunkSink
    let sinkCtx: UnsafeMutableRawPointer?
    let isCancelled: LumenCancelCheck
    let cancelCtx: UnsafeMutableRawPointer?
    private let done = DispatchSemaphore(value: 0)
    private let lock = NSLock()
    private var finished = false
    private var _statusCode: Int32 = -1
    private var _errorMessage: String = ""

    init(
        sink: LumenHttpChunkSink,
        sinkCtx: UnsafeMutableRawPointer?,
        isCancelled: LumenCancelCheck,
        cancelCtx: UnsafeMutableRawPointer?
    ) {
        self.sink = sink
        self.sinkCtx = sinkCtx
        self.isCancelled = isCancelled
        self.cancelCtx = cancelCtx
    }

    var statusCode: Int32 {
        lock.lock()
        defer { lock.unlock() }
        return _statusCode
    }

    var errorMessage: String {
        lock.lock()
        defer { lock.unlock() }
        return _errorMessage
    }

    func setStatus(_ code: Int32, error: String? = nil) {
        lock.lock()
        _statusCode = code
        if let error { _errorMessage = error }
        lock.unlock()
    }

    func setErrorIfUnset(_ code: Int32, error: String) {
        lock.lock()
        if _statusCode < 0 || _statusCode == 0 {
            _statusCode = code
            _errorMessage = error
        }
        lock.unlock()
    }

    func wait() {
        done.wait()
    }

    func signalDone() {
        lock.lock()
        let shouldSignal = !finished
        finished = true
        lock.unlock()
        if shouldSignal { done.signal() }
    }
}

/// Shared persistent URLSession pool so consecutive agent turns reuse TLS/HTTP2 connections
/// instead of allocating and tearing down a fresh URLSession per request.
private final class AgentNativeHttpSessionPool: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    static let shared = AgentNativeHttpSessionPool()

    private let lock = NSLock()
    private var states: [Int: AgentHttpStreamTaskState] = [:]
    private let delegateQueue: OperationQueue
    private lazy var session: URLSession = {
        let config = TranslationClient.sessionConfiguration(timeout: 300)
        return URLSession(configuration: config, delegate: self, delegateQueue: delegateQueue)
    }()

    private override init() {
        let queue = OperationQueue()
        queue.name = "io.github.surfire.lumen.agent-http"
        queue.maxConcurrentOperationCount = 4
        self.delegateQueue = queue
        super.init()
    }

    func perform(
        request: URLRequest,
        sink: LumenHttpChunkSink,
        sinkCtx: UnsafeMutableRawPointer?,
        isCancelled: LumenCancelCheck,
        cancelCtx: UnsafeMutableRawPointer?
    ) -> (statusCode: Int32, errorMessage: String) {
        let state = AgentHttpStreamTaskState(
            sink: sink,
            sinkCtx: sinkCtx,
            isCancelled: isCancelled,
            cancelCtx: cancelCtx
        )
        let task = session.dataTask(with: request)
        lock.lock()
        states[task.taskIdentifier] = state
        lock.unlock()
        task.resume()

        // Poll cancel flag lightly so cancellation interrupts stalled TLS connects promptly.
        let cancelTimer = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .utility))
        cancelTimer.schedule(deadline: .now() + .milliseconds(100), repeating: .milliseconds(100))
        cancelTimer.setEventHandler {
            if isCancelled(cancelCtx) {
                task.cancel()
            }
        }
        cancelTimer.resume()

        state.wait()
        cancelTimer.cancel()

        lock.lock()
        states.removeValue(forKey: task.taskIdentifier)
        lock.unlock()

        return (state.statusCode, state.errorMessage)
    }

    private func state(for task: URLSessionTask) -> AgentHttpStreamTaskState? {
        lock.lock()
        defer { lock.unlock() }
        return states[task.taskIdentifier]
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        state(for: task)?.setStatus(-2, error: "provider redirected request; configure final URL directly")
        completionHandler(nil)
    }

    func urlSession(
        _ session: URLSession,
        dataTask: URLSessionDataTask,
        didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        guard let st = state(for: dataTask) else {
            completionHandler(.cancel)
            return
        }
        if st.isCancelled(st.cancelCtx) {
            st.setStatus(0)
            completionHandler(.cancel)
            return
        }
        if let http = response as? HTTPURLResponse {
            st.setStatus(Int32(http.statusCode))
        }
        completionHandler(.allow)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard let st = state(for: dataTask) else {
            dataTask.cancel()
            return
        }
        if st.isCancelled(st.cancelCtx) {
            st.setStatus(0)
            dataTask.cancel()
            return
        }
        let keepGoing = data.withUnsafeBytes { raw -> Bool in
            guard let base = raw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return true }
            return st.sink(base, raw.count, st.sinkCtx)
        }
        if !keepGoing {
            dataTask.cancel()
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let st = state(for: task) else { return }
        if let error {
            let nsErr = error as NSError
            if st.isCancelled(st.cancelCtx) {
                st.setStatus(0)
            } else if nsErr.domain == NSURLErrorDomain && nsErr.code == NSURLErrorCancelled {
                // Early cancel after `[DONE]` or redirect rejection: preserve recorded statusCode.
            } else if nsErr.domain == NSURLErrorDomain && nsErr.code == NSURLErrorTimedOut {
                st.setStatus(-3, error: "HTTPS request timed out")
            } else {
                st.setErrorIfUnset(-4, error: error.localizedDescription)
            }
        }
        st.signalDone()
    }
}

struct HostHttpRequest: Decodable, Equatable {
    let method: String?
    let url: String
    let headers: [[String]]
    let body: String
    let timeout_secs: Double

    var resolvedMethod: String {
        let trimmed = (method ?? "").trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        return trimmed.isEmpty ? "POST" : trimmed
    }
}

func makeHostHttpsURLRequest(from data: Data) -> URLRequest? {
    guard let decoded = try? JSONDecoder().decode(HostHttpRequest.self, from: data),
          let url = URL(string: decoded.url),
          url.scheme?.lowercased() == "https" else {
        return nil
    }
    let method = decoded.resolvedMethod
    guard method == "GET" || method == "POST" else {
        return nil
    }
    let timeout = max(10, decoded.timeout_secs)
    var request = URLRequest(url: url, timeoutInterval: timeout)
    request.httpMethod = method
    if method != "GET" {
        request.httpBody = Data(decoded.body.utf8)
    }
    for pair in decoded.headers where pair.count == 2 {
        request.setValue(pair[1], forHTTPHeaderField: pair[0])
    }
    return request
}

private let agentNativeHttpsCallback: LumenHttpPostStreamCallback = { reqPtr, sink, sinkCtx, isCancelled, cancelCtx, errBuf, errBufLen, _ in
    func writeErr(_ msg: String) {
        guard let errBuf, errBufLen > 1 else { return }
        let bytes = Array(msg.utf8.prefix(errBufLen - 1))
        for i in 0..<bytes.count {
            errBuf[i] = CChar(bitPattern: bytes[i])
        }
        errBuf[bytes.count] = 0
    }
    guard let reqPtr, let sink, let isCancelled else {
        writeErr("invalid FFI HTTP callback arguments")
        return -1
    }
    let data = Data(String(cString: reqPtr).utf8)
    guard let request = makeHostHttpsURLRequest(from: data) else {
        writeErr("invalid HTTPS request payload")
        return -1
    }

    let result = AgentNativeHttpSessionPool.shared.perform(
        request: request,
        sink: sink,
        sinkCtx: sinkCtx,
        isCancelled: isCancelled,
        cancelCtx: cancelCtx
    )
    if result.statusCode < 0 && !result.errorMessage.isEmpty {
        writeErr(result.errorMessage)
    }
    return result.statusCode
}

// MARK: - Swift Wrapper over LumenAgentHandle

final class AgentBridge: @unchecked Sendable {
    private final class CallbackBox {
        let handler: @Sendable (AgentEventPayload) -> Void
        private let lock = NSLock()
        private var released = false

        init(_ handler: @escaping @Sendable (AgentEventPayload) -> Void) {
            self.handler = handler
        }

        func claimRelease() -> Bool {
            lock.lock()
            defer { lock.unlock() }
            if released { return false }
            released = true
            return true
        }
    }

    private let condition = NSCondition()
    private var handle: OpaquePointer?
    private var activeCalls: Int = 0
    private var closing: Bool = false
    private let agentDbPath: String
    private let indexDbPath: String?
    private let agentHomeDir: String
    private let scriptsDir: String?

    init(
        agentDbPath: String? = nil,
        indexDbPath: String? = nil,
        agentHomeDir: String? = nil,
        scriptsDir: String? = nil
    ) {
        _ = LumenMiraDiscoveryFFIBridge.self
        _ = LumenTranslationPromptFFIBridge.self
        let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support", isDirectory: true)
        let defaultHome = appSupport.appendingPathComponent("Lumen/agent", isDirectory: true)
        self.agentHomeDir = agentHomeDir ?? defaultHome.path
        self.agentDbPath = agentDbPath ?? defaultHome.appendingPathComponent("agent.db").path
        self.indexDbPath = indexDbPath
        self.scriptsDir = scriptsDir ?? appSupport.appendingPathComponent("Lumen/scripts", isDirectory: true).path
    }

    deinit {
        close()
    }

    func close() {
        condition.lock()
        if closing {
            while closing {
                condition.wait()
            }
            condition.unlock()
            return
        }
        closing = true
        while activeCalls > 0 {
            condition.wait()
        }
        let h = handle
        handle = nil
        condition.unlock()

        if let h {
            lumen_agent_close(h)
        }

        condition.lock()
        closing = false
        condition.broadcast()
        condition.unlock()
    }

    private struct RpcEnvelope<Inner: Decodable>: Decodable {
        let result: Inner?
        let error: String?
    }

    /// Acquires a live FFI handle while holding an active-call reference count so concurrent
    /// `close()` must wait for all in-flight FFI calls to return before freeing the pointer.
    private func withActiveHandle<R>(
        openIfNeeded: Bool = true,
        _ body: (OpaquePointer) throws -> R
    ) throws -> R? {
        condition.lock()
        if closing {
            condition.unlock()
            return nil
        }
        if handle == nil, openIfNeeded {
            let scripts = self.scriptsDir
            let opened: OpaquePointer? = agentDbPath.withCString { dbPtr in
                agentHomeDir.withCString { homePtr in
                    let withScripts: (UnsafePointer<CChar>?) -> OpaquePointer? = { idxPtr in
                        if let scripts {
                            return scripts.withCString { sPtr in
                                lumen_agent_open(dbPtr, idxPtr, homePtr, sPtr, agentNativeHttpsCallback, nil)
                            }
                        }
                        return lumen_agent_open(dbPtr, idxPtr, homePtr, nil, agentNativeHttpsCallback, nil)
                    }
                    if let indexDbPath {
                        return indexDbPath.withCString { idxPtr in withScripts(idxPtr) }
                    }
                    return withScripts(nil)
                }
            }
            handle = opened
        }
        guard let h = handle else {
            condition.unlock()
            return nil
        }
        activeCalls += 1
        condition.unlock()

        defer {
            condition.lock()
            activeCalls -= 1
            if activeCalls == 0 {
                condition.broadcast()
            }
            condition.unlock()
        }
        return try body(h)
    }

    func rpc<T: Decodable>(_ payload: [String: Any], decode type: T.Type) throws -> T {
        let data = try JSONSerialization.data(withJSONObject: payload)
        guard let reqStr = String(data: data, encoding: .utf8) else {
            throw NSError(domain: "LumenAgent", code: 2, userInfo: [NSLocalizedDescriptionKey: "Invalid RPC UTF-8"])
        }
        let result: T? = try withActiveHandle { h in
            let replyPtr = reqStr.withCString { lumen_agent_rpc_json(h, $0) }
            guard let replyPtr else {
                throw NSError(domain: "LumenAgent", code: 3, userInfo: [NSLocalizedDescriptionKey: "Null agent RPC reply"])
            }
            defer { lumen_string_free(replyPtr) }
            let replyData = Data(String(cString: replyPtr).utf8)
            let env = try JSONDecoder().decode(RpcEnvelope<T>.self, from: replyData)
            if let err = env.error {
                throw NSError(domain: "LumenAgent", code: 4, userInfo: [NSLocalizedDescriptionKey: err])
            }
            guard let value = env.result else {
                throw NSError(domain: "LumenAgent", code: 5, userInfo: [NSLocalizedDescriptionKey: "Missing RPC result"])
            }
            return value
        }
        guard let result else {
            throw NSError(domain: "LumenAgent", code: 1, userInfo: [NSLocalizedDescriptionKey: "Failed to initialize Rust agent runtime"])
        }
        return result
    }

    func startRun(
        _ request: AgentRunRequestPayload,
        onEvent: @escaping @Sendable (AgentEventPayload) -> Void
    ) throws -> String {
        let reqData = try JSONEncoder().encode(request)
        guard let reqStr = String(data: reqData, encoding: .utf8) else {
            throw NSError(domain: "LumenAgent", code: 2, userInfo: [NSLocalizedDescriptionKey: "Invalid RunRequest UTF-8"])
        }

        let box = CallbackBox(onEvent)
        let boxPtr = Unmanaged.passRetained(box).toOpaque()

        let cb: LumenAgentEventCallback = { jsonPtr, ctx in
            guard let jsonPtr, let ctx else { return }
            let box = Unmanaged<CallbackBox>.fromOpaque(ctx).takeUnretainedValue()
            let data = Data(String(cString: jsonPtr).utf8)
            guard let ev = AgentEventPayload.decode(from: data) else { return }
            box.handler(ev)
            let isTerminal: Bool = {
                switch ev {
                case .turnDone, .error: return true
                default: return false
                }
            }()
            if isTerminal && box.claimRelease() {
                Unmanaged<CallbackBox>.fromOpaque(ctx).release()
            }
        }

        let runID: String?
        do {
            runID = try withActiveHandle { h in
                let replyPtr = reqStr.withCString { lumen_agent_start_run_json(h, $0, cb, boxPtr) }
                guard let replyPtr else {
                    throw NSError(domain: "LumenAgent", code: 3, userInfo: [NSLocalizedDescriptionKey: "Null start_run reply"])
                }
                defer { lumen_string_free(replyPtr) }

                struct StartReply: Decodable {
                    let run_id: String?
                    let error: String?
                }
                let reply = try JSONDecoder().decode(StartReply.self, from: Data(String(cString: replyPtr).utf8))
                if let err = reply.error {
                    throw NSError(domain: "LumenAgent", code: 4, userInfo: [NSLocalizedDescriptionKey: err])
                }
                guard let startedID = reply.run_id else {
                    throw NSError(domain: "LumenAgent", code: 5, userInfo: [NSLocalizedDescriptionKey: "Missing run_id"])
                }
                return startedID
            }
        } catch {
            if box.claimRelease() { Unmanaged<CallbackBox>.fromOpaque(boxPtr).release() }
            throw error
        }
        guard let runID else {
            if box.claimRelease() { Unmanaged<CallbackBox>.fromOpaque(boxPtr).release() }
            throw NSError(domain: "LumenAgent", code: 1, userInfo: [NSLocalizedDescriptionKey: "Failed to initialize Rust agent runtime"])
        }
        return runID
    }

    @discardableResult
    func submitApproval(runID: String, approvalID: String, decision: String, note: String? = nil) -> Bool {
        var obj: [String: Any] = [
            "run_id": runID,
            "approval_id": approvalID,
            "decision": decision
        ]
        if let note, !note.isEmpty { obj["note"] = note }
        guard let data = try? JSONSerialization.data(withJSONObject: obj),
              let str = String(data: data, encoding: .utf8) else {
            return false
        }
        return (try? withActiveHandle(openIfNeeded: false) { h -> Bool in
            guard let replyPtr = str.withCString({ lumen_agent_approve_json(h, $0) }) else {
                return false
            }
            defer { lumen_string_free(replyPtr) }
            struct Reply: Decodable { let accepted: Bool? }
            let decoded = try? JSONDecoder().decode(Reply.self, from: Data(String(cString: replyPtr).utf8))
            return decoded?.accepted == true
        }) ?? false
    }

    @discardableResult
    func cancelRun(_ runID: String) -> Bool {
        (try? withActiveHandle(openIfNeeded: false) { h in
            runID.withCString { lumen_agent_cancel_run(h, $0) }
        }) ?? false
    }
}
