import AppKit
import Carbon

enum DoubleTapModifier: String, Codable, CaseIterable, Equatable, Sendable, Identifiable {
    case control
    case option
    case shift
    case command

    var id: Self { self }

    var ffiValue: UInt8 {
        switch self {
        case .control: return UInt8(LUMEN_DT_MOD_CONTROL)
        case .option: return UInt8(LUMEN_DT_MOD_ALT)
        case .shift: return UInt8(LUMEN_DT_MOD_SHIFT)
        case .command: return UInt8(LUMEN_DT_MOD_SUPER)
        }
    }

    var label: String {
        switch self {
        case .control: return "⌃⌃"
        case .option: return "⌥⌥"
        case .shift: return "⇧⇧"
        case .command: return "⌘⌘"
        }
    }

    var modifierFlag: NSEvent.ModifierFlags {
        switch self {
        case .control: return .control
        case .option: return .option
        case .shift: return .shift
        case .command: return .command
        }
    }

    var keyCodes: Set<UInt16> {
        switch self {
        case .control: return [59, 62]
        case .option: return [58, 61]
        case .shift: return [56, 60]
        case .command: return [55, 54]
        }
    }

    var titleKey: String {
        switch self {
        case .control: return "settings.hotkey.double_tap_ctrl"
        case .option: return "settings.hotkey.double_tap_option"
        case .shift: return "settings.hotkey.double_tap_shift"
        case .command: return "settings.hotkey.double_tap_cmd"
        }
    }
}

struct HotKey: Codable, Equatable, Sendable {
    static let mask = UInt32(cmdKey | optionKey | controlKey | shiftKey)
    static let standard = HotKey(code: UInt32(kVK_Space), modifiers: UInt32(optionKey), key: "␣")
    private static let digits = [kVK_ANSI_0, kVK_ANSI_1, kVK_ANSI_2, kVK_ANSI_3, kVK_ANSI_4,
                                 kVK_ANSI_5, kVK_ANSI_6, kVK_ANSI_7, kVK_ANSI_8, kVK_ANSI_9]
    private static let functionKeys: [Int: String] = [
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4",
        kVK_F5: "F5", kVK_F6: "F6", kVK_F7: "F7", kVK_F8: "F8",
        kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
    ]

    let code: UInt32
    let modifiers: UInt32
    let key: String
    let doubleTap: DoubleTapModifier?

    private enum CodingKeys: String, CodingKey {
        case code, modifiers, key, doubleTap
    }

    init(code: UInt32, modifiers: UInt32, key: String, doubleTap: DoubleTapModifier? = nil) {
        self.code = code
        self.modifiers = modifiers
        self.key = key
        self.doubleTap = doubleTap
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        code = try container.decode(UInt32.self, forKey: .code)
        modifiers = try container.decode(UInt32.self, forKey: .modifiers)
        key = try container.decode(String.self, forKey: .key)
        doubleTap = try container.decodeIfPresent(DoubleTapModifier.self, forKey: .doubleTap)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(code, forKey: .code)
        try container.encode(modifiers, forKey: .modifiers)
        try container.encode(key, forKey: .key)
        try container.encodeIfPresent(doubleTap, forKey: .doubleTap)
    }

    static func doubleTap(_ modifier: DoubleTapModifier) -> HotKey {
        HotKey(code: 0, modifiers: 0, key: modifier.label, doubleTap: modifier)
    }

    init(event: NSEvent) throws {
        let flags = event.modifierFlags
        let code = UInt32(event.keyCode)
        let functionKeyName = Self.functionKeys[Int(code)]
        if flags.contains(.function) && functionKeyName == nil { throw HotKeyIssue.invalid }
        var modifiers = 0
        if flags.contains(.command) { modifiers |= cmdKey }
        if flags.contains(.option) { modifiers |= optionKey }
        if flags.contains(.control) { modifiers |= controlKey }
        if flags.contains(.shift) { modifiers |= shiftKey }
        let key: String
        if let functionKeyName { key = functionKeyName }
        else if code == kVK_Space { key = "␣" }
        else if let digit = Self.digits.firstIndex(of: Int(code)) { key = String(digit) }
        else { key = (event.charactersIgnoringModifiers ?? "").uppercased() }
        self.init(code: code, modifiers: UInt32(modifiers), key: key)
    }

    var label: String {
        if let doubleTap { return doubleTap.label }
        var prefix = ""
        if modifiers & UInt32(controlKey) != 0 { prefix += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { prefix += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { prefix += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { prefix += "⌘" }
        return prefix + key
    }

    var cyclesMacWindows: Bool { doubleTap == nil && modifiers == UInt32(cmdKey) && (code == kVK_ANSI_Grave || key == "`") }

    func checkSystemShortcut() throws {
        try checkSystemShortcut(panelConflictAction: nil, panelConflictTitle: nil, enforceDefaultCommaGuard: true)
    }

    func checkSystemShortcut(
        panelConflictAction: PanelShortcutAction?,
        panelConflictTitle: String?,
        conflictingHotKey: HotKey? = nil,
        conflictingHotKeyTitle: String? = nil,
        enforceDefaultCommaGuard: Bool = false
    ) throws {
        if let doubleTap {
            if let conflictingHotKey, conflictingHotKey.doubleTap == doubleTap {
                throw HotKeyIssue.panelConflict(conflictingHotKeyTitle ?? "")
            }
            return
        }
        if let conflictingHotKey,
           conflictingHotKey.doubleTap == nil,
           conflictingHotKey.code == code,
           conflictingHotKey.modifiers == modifiers {
            throw HotKeyIssue.panelConflict(conflictingHotKeyTitle ?? "")
        }
        if panelConflictAction == .openSettings { throw HotKeyIssue.app }
        if let panelConflictTitle { throw HotKeyIssue.panelConflict(panelConflictTitle) }
        if enforceDefaultCommaGuard, modifiers == UInt32(cmdKey), code == kVK_ANSI_Comma || key == "," {
            throw HotKeyIssue.app
        }
        let permittedKeys = CharacterSet.alphanumerics.union(.punctuationCharacters).union(.symbols)
        let isFunctionKey = Self.functionKeys[Int(code)] != nil
        guard modifiers & ~Self.mask == 0,
              (modifiers & UInt32(cmdKey | controlKey | optionKey) != 0) || isFunctionKey,
              isFunctionKey || key == "␣" || (key.count == 1 && key.unicodeScalars.allSatisfy(permittedKeys.contains))
        else { throw HotKeyIssue.invalid }
        // This is an explicit choice, never a default. Let Carbon return the real registration result.
        if cyclesMacWindows { return }
        let keys = try symbolicHotKeys()
        if keys.contains(where: { entry in
            guard (entry["kHISymbolicHotKeyEnabled"] as? NSNumber)?.boolValue == true else { return false }
            return matchesSymbolicEntry(entry)
        }) { throw HotKeyIssue.system }
    }

    func hasDisabledSystemSymbolicEntry() -> Bool {
        guard let keys = try? symbolicHotKeys() else { return false }
        return hasDisabledSystemSymbolicEntry(in: keys)
    }

    func hasDisabledSystemSymbolicEntry(in entries: [[String: Any]]) -> Bool {
        var foundDisabled = false
        for entry in entries where matchesSymbolicEntry(entry) {
            guard let enabled = (entry["kHISymbolicHotKeyEnabled"] as? NSNumber)?.boolValue else { continue }
            if enabled { return false }
            foundDisabled = true
        }
        return foundDisabled
    }

    func matchesSymbolicEntry(_ entry: [String: Any]) -> Bool {
        let entryCode: UInt32?
        let entryModifiers: UInt32?
        if let code = (entry["kHISymbolicHotKeyCode"] as? NSNumber)?.uint32Value,
           let modifiers = (entry["kHISymbolicHotKeyModifiers"] as? NSNumber)?.uint32Value {
            entryCode = code
            entryModifiers = Self.normalizeSymbolicModifiers(modifiers)
        } else if let params = entry["kHISymbolicHotKeyParameters"] as? [NSNumber], params.count >= 3 {
            entryCode = params[1].uint32Value
            entryModifiers = Self.normalizeSymbolicModifiers(params[2].uint32Value)
        } else {
            return false
        }
        return entryCode == code && entryModifiers == modifiers
    }

    private static func normalizeSymbolicModifiers(_ raw: UInt32) -> UInt32 {
        let carbon = raw & Self.mask
        if carbon != 0 || raw == 0 { return carbon }
        var converted: UInt32 = 0
        if raw & UInt32(NSEvent.ModifierFlags.command.rawValue) != 0 { converted |= UInt32(cmdKey) }
        if raw & UInt32(NSEvent.ModifierFlags.option.rawValue) != 0 { converted |= UInt32(optionKey) }
        if raw & UInt32(NSEvent.ModifierFlags.control.rawValue) != 0 { converted |= UInt32(controlKey) }
        if raw & UInt32(NSEvent.ModifierFlags.shift.rawValue) != 0 { converted |= UInt32(shiftKey) }
        return converted
    }

    private func symbolicHotKeys() throws -> [[String: Any]] {
        var keys: Unmanaged<CFArray>?
        let status = CopySymbolicHotKeys(&keys)
        guard status == noErr, let keys else { throw HotKeyIssue.registration(status) }
        guard let entries = keys.takeRetainedValue() as? [[String: Any]] else {
            throw HotKeyIssue.registration(OSStatus(paramErr))
        }
        return entries
    }

    /// Config-time OS conflict probe for Settings keybinding rows (never called on hot paths).
    /// Checks enabled macOS System Symbolic HotKeys (`CopySymbolicHotKeys`) plus transient
    /// Carbon exclusive registration (`RegisterEventHotKey` + immediate `UnregisterEventHotKey`)
    /// to surface global shortcuts occupied by macOS or other running apps.
    @MainActor
    static func probeExternalConflicts(
        candidates: [(id: String, code: UInt32, modifiers: UInt32)],
        excludingGlobalHotKey: HotKey?,
        excludingClipboardHotKey: HotKey? = nil
    ) -> [String: ExternalHotKeyConflict] {
        guard !candidates.isEmpty else { return [:] }
        var keysRef: Unmanaged<CFArray>?
        let symbolicEntries: [[String: Any]]
        if CopySymbolicHotKeys(&keysRef) == noErr,
           let entries = keysRef?.takeRetainedValue() as? [[String: Any]] {
            symbolicEntries = entries
        } else {
            symbolicEntries = []
        }

        var conflicts: [String: ExternalHotKeyConflict] = [:]
        var probeSerial: UInt32 = 1
        let probeSignature: OSType = 0x4C505242 // LPRB

        for item in candidates {
            if let global = excludingGlobalHotKey,
               global.doubleTap == nil,
               global.code == item.code,
               global.modifiers == item.modifiers {
                continue
            }
            if let clipboard = excludingClipboardHotKey,
               clipboard.doubleTap == nil,
               clipboard.code == item.code,
               clipboard.modifiers == item.modifiers {
                continue
            }
            let probeKey = HotKey(code: item.code, modifiers: item.modifiers, key: "")
            let matchesEnabledSymbolic = symbolicEntries.contains { entry in
                guard (entry["kHISymbolicHotKeyEnabled"] as? NSNumber)?.boolValue == true else { return false }
                return probeKey.matchesSymbolicEntry(entry)
            }
            if matchesEnabledSymbolic {
                conflicts[item.id] = .systemSymbolic
                continue
            }

            let isFunctionKey = Self.functionKeys[Int(item.code)] != nil
            let hasGlobalModifier = (item.modifiers & UInt32(cmdKey | controlKey | optionKey)) != 0
            guard hasGlobalModifier || isFunctionKey else { continue }

            var ref: EventHotKeyRef?
            let probeID = EventHotKeyID(signature: probeSignature, id: probeSerial)
            probeSerial &+= 1
            let status = RegisterEventHotKey(
                item.code,
                item.modifiers,
                probeID,
                GetApplicationEventTarget(),
                UInt32(kEventHotKeyExclusive),
                &ref
            )
            if let ref {
                UnregisterEventHotKey(ref)
            }
            if status == eventHotKeyExistsErr, !probeKey.hasDisabledSystemSymbolicEntry(in: symbolicEntries) {
                conflicts[item.id] = .occupiedGlobally
            }
        }
        return conflicts
    }
}

enum ExternalHotKeyConflict: String, Equatable, Sendable {
    case systemSymbolic = "system"
    case occupiedGlobally = "occupied"
}

enum HotKeyIssue: Error, Equatable {
    case invalid, system, app, panelConflict(String), occupied, registration(OSStatus)
}

/// Zero-allocation wrapper over the shared Rust `LumenDoubleTapState` C ABI (`lumen-domain::double_tap`).
struct DoubleTapDetector {
    private static let trackedModifierMask: NSEvent.ModifierFlags = [.control, .option, .shift, .command]

    let modifier: DoubleTapModifier
    private var state = LumenDoubleTapState()
    private var targetIsDown = false

    init(modifier: DoubleTapModifier) {
        self.modifier = modifier
        _ = lumen_double_tap_init(&state, modifier.ffiValue)
    }

    mutating func reset() {
        targetIsDown = false
        lumen_double_tap_reset(&state)
    }

    /// Feeds one raw event into the shared Rust double-tap state machine.
    mutating func step(eventKind: UInt8, nowMs: UInt64, otherModifierOrMouseDown: Bool) -> Bool {
        lumen_double_tap_step(&state, eventKind, nowMs, otherModifierOrMouseDown) == UInt8(LUMEN_DT_ACTION_TRIGGER)
    }

    /// Processes a macOS `.flagsChanged` event snapshot.
    mutating func handleFlagsChanged(
        keyCode: UInt16,
        modifierFlags: NSEvent.ModifierFlags,
        mouseButtonsDown: Bool,
        nowMs: UInt64
    ) -> Bool {
        let isNowDown = modifierFlags.contains(modifier.modifierFlag)
        let otherMask = Self.trackedModifierMask.subtracting(modifier.modifierFlag)
        let otherModDown = !modifierFlags.intersection(otherMask).isEmpty
        let otherDown = otherModDown || mouseButtonsDown

        if isNowDown != targetIsDown {
            targetIsDown = isNowDown
            let kind = isNowDown ? UInt8(LUMEN_DT_EVENT_TARGET_DOWN) : UInt8(LUMEN_DT_EVENT_TARGET_UP)
            return step(eventKind: kind, nowMs: nowMs, otherModifierOrMouseDown: otherDown)
        }

        // Target state did not flip: a non-target modifier changed (e.g. Shift/Cmd/Fn/CapsLock)
        // or another modifier/mouse button is held concurrently.
        if !modifier.keyCodes.contains(keyCode) || otherDown {
            return step(eventKind: UInt8(LUMEN_DT_EVENT_INTERRUPT), nowMs: nowMs, otherModifierOrMouseDown: otherDown)
        }
        return false
    }

    /// Processes an interrupting keyboard or mouse-down event (`Ctrl+C`, `Cmd+Click`, etc.).
    mutating func handleInterrupt(
        modifierFlags: NSEvent.ModifierFlags = [],
        mouseButtonsDown: Bool = false,
        nowMs: UInt64
    ) -> Bool {
        let otherMask = Self.trackedModifierMask.subtracting(modifier.modifierFlag)
        let otherDown = !modifierFlags.intersection(otherMask).isEmpty || mouseButtonsDown
        return step(eventKind: UInt8(LUMEN_DT_EVENT_INTERRUPT), nowMs: nowMs, otherModifierOrMouseDown: otherDown)
    }

    /// Processes a live AppKit `NSEvent` from global or local event monitors.
    mutating func handleEvent(_ event: NSEvent, nowMs: UInt64, pressedMouseButtons: Int) -> Bool {
        let mouseDown = pressedMouseButtons != 0
        switch event.type {
        case .flagsChanged:
            return handleFlagsChanged(
                keyCode: event.keyCode,
                modifierFlags: event.modifierFlags,
                mouseButtonsDown: mouseDown,
                nowMs: nowMs
            )
        case .keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown:
            let isMouseEvent = event.type == .leftMouseDown || event.type == .rightMouseDown || event.type == .otherMouseDown
            return handleInterrupt(
                modifierFlags: event.modifierFlags,
                mouseButtonsDown: mouseDown || isMouseEvent,
                nowMs: nowMs
            )
        default:
            return false
        }
    }
}

@MainActor
final class GlobalHotKey {
    nonisolated static let defaultSignature: OSType = 0x4c756d6e // Lumn
    nonisolated static let clipboardSignature: OSType = 0x4c636c70 // Lclp
    private static let doubleTapEventMask: NSEvent.EventTypeMask = [
        .flagsChanged, .keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown,
    ]

    private let action: () -> Void
    private var handler: EventHandlerRef?
    private var registration: EventHotKeyRef?
    private var doubleTapDetector: DoubleTapDetector?
    private var globalMonitor: Any?
    private var localMonitor: Any?
    private var serial: UInt32 = 0
    private var suspended = false
    private(set) var shortcut: HotKey?
    let signature: OSType
    var identifier: EventHotKeyID? {
        guard let shortcut, shortcut.doubleTap == nil else { return nil }
        return EventHotKeyID(signature: signature, id: serial)
    }
    var hasActiveDoubleTapMonitors: Bool {
        globalMonitor != nil || localMonitor != nil
    }

    init(signature: OSType = GlobalHotKey.defaultSignature, action: @escaping () -> Void) {
        self.signature = signature
        self.action = action
    }

    func set(
        _ shortcut: HotKey,
        panelConflictAction: PanelShortcutAction? = nil,
        panelConflictTitle: String? = nil,
        conflictingHotKey: HotKey? = nil,
        conflictingHotKeyTitle: String? = nil,
        enforceDefaultCommaGuard: Bool = true
    ) throws {
        try shortcut.checkSystemShortcut(panelConflictAction: panelConflictAction,
                                         panelConflictTitle: panelConflictTitle,
                                         conflictingHotKey: conflictingHotKey,
                                         conflictingHotKeyTitle: conflictingHotKeyTitle,
                                         enforceDefaultCommaGuard: enforceDefaultCommaGuard)

        if let doubleTap = shortcut.doubleTap {
            if !suspended,
               doubleTapDetector?.modifier == doubleTap,
               hasActiveDoubleTapMonitors {
                self.shortcut = shortcut
                return
            }
            if let registration { UnregisterEventHotKey(registration) }
            registration = nil
            removeDoubleTapMonitors()
            doubleTapDetector = DoubleTapDetector(modifier: doubleTap)
            installDoubleTapMonitors()
            suspended = false
            self.shortcut = shortcut
            return
        }

        if !suspended, registration != nil, self.shortcut?.doubleTap == nil,
           self.shortcut?.code == shortcut.code, self.shortcut?.modifiers == shortcut.modifiers {
            self.shortcut = shortcut
            return
        }
        if handler == nil { try installHandler() }

        // Keep the working binding until the OS accepts its replacement.
        let next = serial &+ 1
        var candidate: EventHotKeyRef?
        let identifier = EventHotKeyID(signature: signature, id: next)
        var status = RegisterEventHotKey(shortcut.code, shortcut.modifiers, identifier,
                                         GetApplicationEventTarget(), UInt32(kEventHotKeyExclusive), &candidate)
        if status == eventHotKeyExistsErr, shortcut.hasDisabledSystemSymbolicEntry() {
            candidate = nil
            status = RegisterEventHotKey(shortcut.code, shortcut.modifiers, identifier,
                                         GetApplicationEventTarget(), 0, &candidate)
        }
        if status == eventHotKeyExistsErr { throw HotKeyIssue.occupied }
        guard status == noErr, let candidate else { throw HotKeyIssue.registration(status) }
        disable()
        suspended = false
        registration = candidate
        serial = next
        self.shortcut = shortcut
    }

    /// Temporarily unregisters the active OS hotkey while a Settings shortcut recorder has focus
    /// so pressing the current global shortcut reaches the recorder instead of summoning SearchPanel.
    func suspend() {
        guard !suspended else { return }
        suspended = true
        if let registration { UnregisterEventHotKey(registration) }
        registration = nil
        removeDoubleTapMonitors()
        doubleTapDetector?.reset()
    }

    /// Restores the suspended global hotkey registration immediately after recording finishes.
    func resume() {
        guard suspended else { return }
        suspended = false
        guard let saved = shortcut else { return }
        try? set(saved, panelConflictTitle: nil, enforceDefaultCommaGuard: false)
    }

    func disable() {
        if let registration { UnregisterEventHotKey(registration) }
        registration = nil
        removeDoubleTapMonitors()
        doubleTapDetector = nil
        suspended = false
        shortcut = nil
    }

    func close() {
        disable()
        if let handler { RemoveEventHandler(handler) }
        handler = nil
    }

    private func installDoubleTapMonitors() {
        removeDoubleTapMonitors()
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.doubleTapEventMask) { [weak self] event in
            if Thread.isMainThread {
                MainActor.assumeIsolated { self?.handleDoubleTapEvent(event) }
            } else {
                DispatchQueue.main.async { self?.handleDoubleTapEvent(event) }
            }
        }
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: Self.doubleTapEventMask) { [weak self] event in
            if Thread.isMainThread {
                MainActor.assumeIsolated { self?.handleDoubleTapEvent(event) }
            } else {
                DispatchQueue.main.async { self?.handleDoubleTapEvent(event) }
            }
            return event
        }
    }

    private func removeDoubleTapMonitors() {
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        globalMonitor = nil
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        localMonitor = nil
    }

    private func handleDoubleTapEvent(_ event: NSEvent) {
        guard !suspended, doubleTapDetector != nil else { return }
        let nowMs = UInt64(ProcessInfo.processInfo.systemUptime * 1000.0)
        if doubleTapDetector?.handleEvent(event, nowMs: nowMs, pressedMouseButtons: NSEvent.pressedMouseButtons) == true {
            action()
        }
    }

    private func installHandler() throws {
        let types = [EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))]
        let status = InstallEventHandler(GetApplicationEventTarget(), { _, event, context in
            guard let event, let context else { return OSStatus(eventNotHandledErr) }
            let owner = Unmanaged<GlobalHotKey>.fromOpaque(context).takeUnretainedValue()
            return MainActor.assumeIsolated { owner.receive(event) }
        }, types.count, types, Unmanaged.passUnretained(self).toOpaque(), &handler)
        guard status == noErr else { throw HotKeyIssue.registration(status) }
    }

    private func receive(_ event: EventRef) -> OSStatus {
        var incoming = EventHotKeyID()
        let status = GetEventParameter(event, EventParamName(kEventParamDirectObject),
                                       EventParamType(typeEventHotKeyID), nil,
                                       MemoryLayout<EventHotKeyID>.size, nil, &incoming)
        guard status == noErr, let identifier, incoming.signature == identifier.signature,
              incoming.id == identifier.id
        else { return OSStatus(eventNotHandledErr) }

        action()
        return noErr
    }
}

@MainActor
final class HotKeyRecorder: NSButton {
    private(set) static var activeRecordingCount: Int = 0
    static var isAnyRecording: Bool { activeRecordingCount > 0 }
    static var onRecordingStateChanged: ((Bool) -> Void)?

    var record: ((NSEvent) -> Void)?
    var stopRecording: (() -> Void)?
    var recording = false {
        didSet {
            guard recording != oldValue else { return }
            if recording {
                Self.activeRecordingCount += 1
                if Self.activeRecordingCount == 1 {
                    Self.onRecordingStateChanged?(true)
                }
            } else {
                Self.activeRecordingCount = max(0, Self.activeRecordingCount - 1)
                if Self.activeRecordingCount == 0 {
                    Self.onRecordingStateChanged?(false)
                }
            }
        }
    }
    override var acceptsFirstResponder: Bool { true }

    deinit {
        let wasRecording = MainActor.assumeIsolated { recording }
        if wasRecording {
            MainActor.assumeIsolated {
                Self.activeRecordingCount = max(0, Self.activeRecordingCount - 1)
                if Self.activeRecordingCount == 0 {
                    Self.onRecordingStateChanged?(false)
                }
            }
        }
    }

    override func keyDown(with event: NSEvent) {
        if !recording { super.keyDown(with: event); return }
        if event.keyCode == kVK_Escape { stopRecording?() }
        else if !event.isARepeat { record?(event) }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard recording, window?.firstResponder === self, event.type == .keyDown else {
            return super.performKeyEquivalent(with: event)
        }
        keyDown(with: event)
        return true
    }

    override func resignFirstResponder() -> Bool {
        stopRecording?()
        return super.resignFirstResponder()
    }
}
