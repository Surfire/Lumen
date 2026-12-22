import AppKit
import ApplicationServices
import Carbon
import Combine
import Foundation

/// Opt-in macOS inline snippet expander backed by the shared Rust `SnippetTriggerMatcher`
/// (`lumen_snippet_matcher_*` FFI) and `ClipboardTemplateExpander`.
///
/// Guardrails:
/// - Disabled by default until explicitly enabled in Settings and granted Accessibility permission.
/// - Keystroke buffer lives strictly in volatile Rust memory and is never persisted or logged.
/// - Automatically pauses during macOS Secure Input, password fields, excluded apps, IME
///   composition, and Lumen shortcut recording.
/// - Self-injected synthetic CGEvents carry `selfInjectionTag` so they are never re-processed.
/// - Clipboard writes attach `ClipboardManager.internalType` so temporary snippet text never
///   enters clipboard history, and restore aborts if another app modifies the clipboard first.
/// - Remote desktop clients in `ClipboardManager.remoteDesktopBundleIdentifiers` skip clipboard
///   snapshot & restore to avoid stalling network clipboard sync.
@MainActor
final class InlineSnippetExpander: ObservableObject {
    static let enabledDefaultsKey = "snippets.inlineExpansionEnabled"
    static let excludedAppsDefaultsKey = "snippets.inlineExcludedApps"
    static let defaultIdleTimeoutMs: UInt64 = 5_000
    /// Magic `CGEventField.eventSourceUserData` tag attached to synthetic events emitted by Lumen.
    nonisolated static let selfInjectionTag: Int64 = 0x4C55_4D4E_534E_4950

    struct TriggerMatchPayload: Decodable, Equatable, Sendable {
        let snippet_id: String
        let alias: String
        let trigger_chars: Int
        let delimiter: String?
        let delete_count: Int
    }

    struct FrontmostContext: Equatable, Sendable {
        let pid: pid_t
        let bundleIdentifier: String?
        let localizedName: String?
    }

    struct PasteboardSnapshot: Sendable {
        let items: [[NSPasteboard.PasteboardType: Data]]
    }

    private struct TriggerRulePayload: Encodable {
        let id: String
        let alias: String
    }

    private struct KeyEventPayload: Encodable {
        let kind: String
        let text: String?
        let now_ms: UInt64
    }

    private struct MatchResponseEnvelope: Decodable {
        let result: TriggerMatchPayload?
    }

    @Published private(set) var enabled: Bool
    @Published private(set) var excludedApps: [String]
    @Published private(set) var isMonitoringActive = false

    private let defaults: UserDefaults
    private let pasteboard: NSPasteboard
    private let workspaceCenter: NotificationCenter
    private let isAccessibilityTrusted: () -> Bool
    private let isSecureInputEnabled: () -> Bool
    private let isFocusedElementPassword: () -> Bool
    private let isShortcutRecording: () -> Bool
    private let frontmostContextProvider: () -> FrontmostContext?
    private let customInjector: ((_ pid: pid_t, _ backspaces: Int, _ leftArrows: Int, _ text: String, _ skipClipboardRestore: Bool) -> Void)?
    private var matcherHandle: OpaquePointer?
    private var globalMonitor: Any?
    private var focusObserver: AnyCancellable?
    private var snippetChanges: AnyCancellable?
    private var restoreWorkItem: DispatchWorkItem?
    private var isInjecting = false
    private weak var library: SnippetLibrary?

    init(
        defaults: UserDefaults = .standard,
        pasteboard: NSPasteboard = .general,
        workspaceCenter: NotificationCenter = NSWorkspace.shared.notificationCenter,
        idleTimeoutMs: UInt64 = InlineSnippetExpander.defaultIdleTimeoutMs,
        isAccessibilityTrusted: @escaping () -> Bool = { AXIsProcessTrusted() },
        isSecureInputEnabled: @escaping () -> Bool = { IsSecureEventInputEnabled() },
        isFocusedElementPassword: @escaping () -> Bool = { InlineSnippetExpander.detectFocusedPasswordField() },
        isShortcutRecording: @escaping () -> Bool = { HotKeyRecorder.isAnyRecording },
        frontmostContextProvider: @escaping () -> FrontmostContext? = { InlineSnippetExpander.liveFrontmostContext() },
        customInjector: ((_ pid: pid_t, _ backspaces: Int, _ leftArrows: Int, _ text: String, _ skipClipboardRestore: Bool) -> Void)? = nil
    ) {
        self.defaults = defaults
        self.pasteboard = pasteboard
        self.workspaceCenter = workspaceCenter
        self.isAccessibilityTrusted = isAccessibilityTrusted
        self.isSecureInputEnabled = isSecureInputEnabled
        self.isFocusedElementPassword = isFocusedElementPassword
        self.isShortcutRecording = isShortcutRecording
        self.frontmostContextProvider = frontmostContextProvider
        self.enabled = defaults.bool(forKey: Self.enabledDefaultsKey)
        let savedExcluded = defaults.stringArray(forKey: Self.excludedAppsDefaultsKey) ?? []
        self.excludedApps = Self.normalizeExcludedApps(savedExcluded)
        self.matcherHandle = lumen_snippet_matcher_new(idleTimeoutMs)
        self.customInjector = customInjector
    }

    deinit {
        if let handle = matcherHandle {
            lumen_snippet_matcher_free(handle)
        }
    }

    func attach(library: SnippetLibrary) {
        self.library = library
        syncTriggers(from: library.snippets)
        snippetChanges = library.$snippets.dropFirst().sink { [weak self] snippets in
            self?.syncTriggers(from: snippets)
        }
        reconcileMonitoringState()
    }

    func setEnabled(_ value: Bool) {
        guard enabled != value else {
            reconcileMonitoringState()
            return
        }
        defaults.set(value, forKey: Self.enabledDefaultsKey)
        enabled = value
        reconcileMonitoringState()
    }

    func setExcludedApps(_ rawList: [String]) {
        let normalized = Self.normalizeExcludedApps(rawList)
        guard excludedApps != normalized else { return }
        defaults.set(normalized, forKey: Self.excludedAppsDefaultsKey)
        excludedApps = normalized
        resetBuffer()
    }

    func syncTriggers(from snippets: [SavedSnippet]) {
        guard let handle = matcherHandle else { return }
        let rules = snippets
            .filter(\.autoExpand)
            .map { TriggerRulePayload(id: $0.id.uuidString, alias: $0.alias) }
        guard let data = try? JSONEncoder().encode(rules),
              let json = String(data: data, encoding: .utf8) else {
            return
        }
        _ = json.withCString { cstr in
            lumen_snippet_matcher_set_triggers_json(handle, cstr)
        }
    }

    func resetBuffer() {
        if let handle = matcherHandle {
            lumen_snippet_matcher_reset(handle)
        }
    }

    func stop() {
        restoreWorkItem?.cancel()
        restoreWorkItem = nil
        if let monitor = globalMonitor {
            NSEvent.removeMonitor(monitor)
        }
        globalMonitor = nil
        focusObserver = nil
        isMonitoringActive = false
        resetBuffer()
    }

    func reconcileMonitoringState() {
        let shouldRun = enabled && isAccessibilityTrusted()
        guard shouldRun else {
            stop()
            return
        }
        guard globalMonitor == nil else {
            isMonitoringActive = true
            return
        }
        let mask: NSEvent.EventTypeMask = [.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown]
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: mask) { [weak self] event in
            if Thread.isMainThread {
                MainActor.assumeIsolated { self?.handleNSEvent(event) }
            } else {
                DispatchQueue.main.async { self?.handleNSEvent(event) }
            }
        }
        focusObserver = workspaceCenter.publisher(for: NSWorkspace.didActivateApplicationNotification)
            .sink { [weak self] _ in
                self?.resetBuffer()
            }
        isMonitoringActive = globalMonitor != nil
    }

    /// Returns `true` when `event` carries Lumen's synthetic self-injection tag.
    nonisolated static func isSelfInjectedEvent(_ event: CGEvent?) -> Bool {
        guard let event else { return false }
        return event.getIntegerValueField(.eventSourceUserData) == selfInjectionTag
    }

    /// Returns `true` when `context` matches an excluded bundle ID, app name, or Lumen itself.
    static func isExcludedFrontmostApp(
        _ context: FrontmostContext?,
        excludedApps: [String],
        ownBundleID: String? = Bundle.main.bundleIdentifier
    ) -> Bool {
        guard let context else { return false }
        if let bundle = context.bundleIdentifier?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           !bundle.isEmpty {
            if let own = ownBundleID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
               !own.isEmpty, bundle == own {
                return true
            }
            if excludedApps.contains(bundle) {
                return true
            }
        }
        if let name = context.localizedName?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           !name.isEmpty, excludedApps.contains(name) {
            return true
        }
        return false
    }

    static func isRemoteDesktopApp(_ context: FrontmostContext?) -> Bool {
        guard let bundle = context?.bundleIdentifier?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !bundle.isEmpty else {
            return false
        }
        return ClipboardManager.remoteDesktopBundleIdentifiers.contains(bundle)
    }

    static func normalizeExcludedApps(_ items: [String]) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        for raw in items {
            let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !cleaned.isEmpty, seen.insert(cleaned).inserted else { continue }
            result.append(cleaned)
        }
        return result
    }

    func handleNSEvent(_ event: NSEvent) {
        if Self.isSelfInjectedEvent(event.cgEvent) || isInjecting {
            return
        }
        if event.type == .leftMouseDown || event.type == .rightMouseDown || event.type == .otherMouseDown {
            resetBuffer()
            return
        }
        guard event.type == .keyDown else { return }

        let nowMs = UInt64(ProcessInfo.processInfo.systemUptime * 1000.0)
        let mods = event.modifierFlags.intersection([.command, .control, .option])
        if !mods.isEmpty {
            resetBuffer()
            return
        }

        switch Int(event.keyCode) {
        case kVK_Delete:
            _ = processKeystroke(kind: "backspace", text: nil, nowMs: nowMs, isComposingIME: false)
            return
        case kVK_Escape, kVK_LeftArrow, kVK_RightArrow, kVK_UpArrow, kVK_DownArrow,
             kVK_Home, kVK_End, kVK_PageUp, kVK_PageDown, kVK_ForwardDelete:
            resetBuffer()
            return
        default:
            break
        }

        let chars = event.characters ?? ""
        // Dead keys / active IME composition emit empty characters or multi-scalar marked sequences.
        let isComposing = chars.isEmpty
        _ = processKeystroke(kind: "char", text: chars, nowMs: nowMs, isComposingIME: isComposing)
    }

    /// Core testable entry point: enforces all privacy/pause guards and feeds the shared Rust matcher.
    @discardableResult
    func processKeystroke(
        kind: String,
        text: String?,
        nowMs: UInt64,
        isComposingIME: Bool = false
    ) -> TriggerMatchPayload? {
        guard enabled, isAccessibilityTrusted(), !isInjecting else {
            return nil
        }
        if isComposingIME || isSecureInputEnabled() || isShortcutRecording() || isFocusedElementPassword() {
            resetBuffer()
            return nil
        }
        let frontmost = frontmostContextProvider()
        if Self.isExcludedFrontmostApp(frontmost, excludedApps: excludedApps) {
            resetBuffer()
            return nil
        }
        guard let handle = matcherHandle else { return nil }
        let payload = KeyEventPayload(kind: kind, text: text, now_ms: nowMs)
        guard let encoded = try? JSONEncoder().encode(payload),
              let json = String(data: encoded, encoding: .utf8) else {
            return nil
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = json.withCString { cstr in
            lumen_snippet_matcher_push_key_json(handle, cstr)
        }
        guard let rawPtr else { return nil }
        defer { lumen_string_free(rawPtr) }
        let replyData = Data(String(cString: rawPtr).utf8)
        guard let matched = try? JSONDecoder().decode(MatchResponseEnvelope.self, from: replyData).result else {
            return nil
        }

        if let library,
           let snippetID = UUID(uuidString: matched.snippet_id),
           let snippet = library.snippets.first(where: { $0.id == snippetID && $0.autoExpand }),
           let pid = frontmost?.pid, pid > 0 {
            let safeClip = readableNonSensitiveClipboardText()
            let expanded = ClipboardTemplateExpander.expandWithCursor(snippet.content, clipboardText: safeClip)
            let skipRestore = Self.isRemoteDesktopApp(frontmost)
            library.noteUsed(snippet.id)
            if let customInjector {
                customInjector(pid, matched.delete_count, expanded.cursorLeftArrows, expanded.text, skipRestore)
            } else {
                performLiveReplacement(
                    pid: pid,
                    backspaces: matched.delete_count,
                    leftArrows: expanded.cursorLeftArrows,
                    expandedText: expanded.text,
                    skipClipboardRestore: skipRestore
                )
            }
        }
        return matched
    }

    private func readableNonSensitiveClipboardText() -> String? {
        guard let types = pasteboard.types,
              ClipboardManager.sensitiveClipboardTypes.isDisjoint(with: types),
              types.contains(.string) else {
            return nil
        }
        return pasteboard.string(forType: .string)
    }

    private func capturePasteboardSnapshot() -> PasteboardSnapshot? {
        guard let types = pasteboard.types,
              ClipboardManager.sensitiveClipboardTypes.isDisjoint(with: types),
              ClipboardManager.remoteClipboardTypes.isDisjoint(with: types),
              let pbItems = pasteboard.pasteboardItems, !pbItems.isEmpty else {
            return nil
        }
        var saved: [[NSPasteboard.PasteboardType: Data]] = []
        for item in pbItems {
            var map: [NSPasteboard.PasteboardType: Data] = [:]
            for type in item.types where type != ClipboardManager.internalType {
                if let data = item.data(forType: type) {
                    map[type] = data
                }
            }
            if !map.isEmpty {
                saved.append(map)
            }
        }
        return saved.isEmpty ? nil : PasteboardSnapshot(items: saved)
    }

    private func restorePasteboardSnapshot(_ snapshot: PasteboardSnapshot, expectedChangeCount: Int) {
        // Abort restore if another app modified the clipboard before the restore timer fired.
        guard pasteboard.changeCount == expectedChangeCount else { return }
        var restoredItems: [NSPasteboardItem] = []
        for map in snapshot.items {
            let item = NSPasteboardItem()
            for (type, data) in map {
                item.setData(data, forType: type)
            }
            item.setData(Data(), forType: ClipboardManager.internalType)
            restoredItems.append(item)
        }
        guard !restoredItems.isEmpty else { return }
        pasteboard.clearContents()
        _ = pasteboard.writeObjects(restoredItems)
    }

    private func performLiveReplacement(
        pid: pid_t,
        backspaces: Int,
        leftArrows: Int,
        expandedText: String,
        skipClipboardRestore: Bool
    ) {
        restoreWorkItem?.cancel()
        restoreWorkItem = nil

        let snapshot = skipClipboardRestore ? nil : capturePasteboardSnapshot()
        isInjecting = true

        // 1. Delete the matched trigger and its trailing delimiter.
        for _ in 0..<max(0, backspaces) {
            Self.postTaggedKey(to: pid, keyCode: CGKeyCode(kVK_Delete), flags: [])
        }

        // 2. Write expanded snippet text tagged with ClipboardManager.internalType.
        guard ClipboardManager.writeInternalString(expandedText, to: pasteboard) else {
            isInjecting = false
            return
        }
        let expectedChangeCount = pasteboard.changeCount

        // 3. Paste via Cmd+V (matching postPaste(to:) in LumenApp.swift).
        Self.postTaggedKey(to: pid, keyCode: CGKeyCode(kVK_ANSI_V), flags: .maskCommand)

        // 4. Move caret left by exact Unicode scalar count after paste settles.
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(60)) { [weak self] in
            guard let self else { return }
            for _ in 0..<max(0, leftArrows) {
                Self.postTaggedKey(to: pid, keyCode: CGKeyCode(kVK_LeftArrow), flags: [])
            }
            self.isInjecting = false
        }

        // 5. Restore prior clipboard if unmodified by another app (skipped for RDP clients).
        if let snapshot {
            let work = DispatchWorkItem { [weak self] in
                self?.restorePasteboardSnapshot(snapshot, expectedChangeCount: expectedChangeCount)
            }
            restoreWorkItem = work
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(200), execute: work)
        }
    }

    private static func postTaggedKey(to pid: pid_t, keyCode: CGKeyCode, flags: CGEventFlags) {
        guard let source = CGEventSource(stateID: .privateState),
              let down = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: false) else {
            return
        }
        down.flags = flags
        up.flags = flags
        down.setIntegerValueField(.eventSourceUserData, value: selfInjectionTag)
        up.setIntegerValueField(.eventSourceUserData, value: selfInjectionTag)
        down.postToPid(pid)
        up.postToPid(pid)
    }

    private static func liveFrontmostContext() -> FrontmostContext? {
        guard let app = NSWorkspace.shared.frontmostApplication else { return nil }
        return FrontmostContext(
            pid: app.processIdentifier,
            bundleIdentifier: app.bundleIdentifier,
            localizedName: app.localizedName
        )
    }

    private static func detectFocusedPasswordField() -> Bool {
        let systemWide = AXUIElementCreateSystemWide()
        var focusedObj: CFTypeRef?
        guard AXUIElementCopyAttributeValue(systemWide, kAXFocusedUIElementAttribute as CFString, &focusedObj) == .success,
              let focusedObj else {
            return false
        }
        let element = focusedObj as! AXUIElement
        var subroleObj: CFTypeRef?
        if AXUIElementCopyAttributeValue(element, kAXSubroleAttribute as CFString, &subroleObj) == .success,
           let subrole = subroleObj as? String,
           subrole == (kAXSecureTextFieldSubrole as String) {
            return true
        }
        var roleObj: CFTypeRef?
        if AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &roleObj) == .success,
           let role = roleObj as? String,
           role == "AXSecureTextField" {
            return true
        }
        return false
    }
}
