import AppKit
import Carbon
import SwiftUI

enum PanelShortcutCategory: String, CaseIterable, Codable, Identifiable {
    case windowNav = "window_nav"
    case previewActions = "preview_actions"
    case copyClipboard = "copy_clipboard"
    case aiContext = "ai_context"
    case quickActions = "quick_actions"

    var id: String { rawValue }

    @MainActor func title(_ model: Launcher) -> String {
        switch self {
        case .windowNav: return model.tr("keybindings.cat.window_nav")
        case .previewActions: return model.tr("keybindings.cat.preview_actions")
        case .copyClipboard: return model.tr("keybindings.cat.copy_clipboard")
        case .aiContext: return model.tr("keybindings.cat.ai_context")
        case .quickActions: return model.tr("keybindings.context_quick_actions")
        }
    }
}

enum PanelShortcutAction: String, CaseIterable, Codable, Identifiable {
    case openSettings = "panel.open_settings"
    case focusSearch = "panel.focus_search"
    case toggleInlinePreview = "panel.toggle_inline_preview"
    case toggleFloatingPreview = "panel.toggle_floating_preview"
    case toggleContextMenu = "panel.toggle_context_menu"
    case alternateAction = "panel.alternate_action"
    case copyName = "panel.copy_name"
    case copyPath = "panel.copy_path"
    case clipboardQuickAction = "panel.clipboard_quick_action"
    case askAiSelected = "panel.ask_ai_selected"
    case stripContext = "panel.strip_context"
    case quickAction1 = "panel.quick_action_1"
    case quickAction2 = "panel.quick_action_2"
    case quickAction3 = "panel.quick_action_3"
    case quickAction4 = "panel.quick_action_4"

    var id: String { rawValue }

    var quickActionSlot: Int? {
        switch self {
        case .quickAction1: return 1
        case .quickAction2: return 2
        case .quickAction3: return 3
        case .quickAction4: return 4
        default: return nil
        }
    }

    @MainActor func title(_ model: Launcher) -> String {
        switch self {
        case .openSettings: return model.tr("keybindings.action.open_settings")
        case .focusSearch: return model.tr("keybindings.action.focus_search")
        case .toggleInlinePreview: return model.tr("keybindings.action.toggle_inline_preview")
        case .toggleFloatingPreview: return model.tr("keybindings.action.toggle_floating_preview")
        case .toggleContextMenu: return model.tr("keybindings.action.toggle_context_menu")
        case .alternateAction: return model.tr("keybindings.action.alternate_action")
        case .copyName: return model.tr("keybindings.action.copy_name")
        case .copyPath: return model.tr("keybindings.action.copy_path")
        case .clipboardQuickAction: return model.tr("keybindings.mac.clipboard_actions_menu")
        case .askAiSelected: return model.tr("keybindings.action.ask_ai_selected")
        case .stripContext: return model.tr("keybindings.action.strip_context")
        case .quickAction1: return model.tr("keybindings.action.quick_action_1")
        case .quickAction2: return model.tr("keybindings.action.quick_action_2")
        case .quickAction3: return model.tr("keybindings.action.quick_action_3")
        case .quickAction4: return model.tr("keybindings.action.quick_action_4")
        }
    }
}

struct ResolvedPanelKeybinding: Codable, Equatable, Identifiable {
    let action_id: String
    let category: String
    let default_canonical: String?
    let default_label: String?
    let current_canonical: String?
    let current_label: String?
    let current_keycaps: [String]
    let match_key: String?
    let is_customized: Bool
    let is_disabled: Bool

    var id: String { action_id }
    var action: PanelShortcutAction? { PanelShortcutAction(rawValue: action_id) }
    var shortcutCategory: PanelShortcutCategory? { PanelShortcutCategory(rawValue: category) }
}

struct KeybindingIssue: Codable, Equatable, Error {
    let code: String
    let label: String?
    let global_label: String?
    let existing_action_id: String?
    let existing_label: String?
    let action_id: String?

    @MainActor func message(_ model: Launcher) -> String {
        switch code {
        case "missing_modifier":
            return model.tr("keybindings.mac.combine_modifiers")
        case "shift_only_printable_disallowed":
            return model.tr("keybindings.mac.shift_alone_error")
        case "reserved_text_editing":
            let lbl = label ?? ""
            return model.tr("keybindings.mac.reserved_text_edit", ["shortcut": "\(lbl)"])
        case "reserved_system":
            let lbl = label ?? ""
            return model.tr("keybindings.mac.reserved_macos", ["shortcut": "\(lbl)"])
        case "conflicts_with_global_hot_key":
            let lbl = global_label ?? ""
            return model.tr("keybindings.mac.conflicts_global", ["shortcut": "\(lbl)"])
        case "conflicts_with_action":
            let actionTitle = existing_action_id
                .flatMap(PanelShortcutAction.init(rawValue:))
                .map { $0.title(model) } ?? (existing_action_id ?? "")
            let lbl = existing_label ?? ""
            return model.tr("keybindings.mac.used_by_action", ["shortcut": "\(lbl)", "action": "\(actionTitle)"])
        default:
            return model.tr("keybindings.mac.unsupported")
        }
    }
}

struct PendingKeybindingConflict: Equatable {
    let targetAction: PanelShortcutAction
    let candidateCanonical: String
    let candidateLabel: String
    let existingAction: PanelShortcutAction
    let canSwap: Bool
}

/// Pure, zero-FFI event codec translating `NSEvent` into canonical `lumen-domain::keybindings`
/// tokens and O(1) `match_key` strings (`"<modbits>:<token>"`).
enum KeybindingEventCodec {
    private static let keyCodeTokens: [UInt16: String] = [
        UInt16(kVK_Return): "Enter",
        UInt16(kVK_ANSI_KeypadEnter): "Enter",
        UInt16(kVK_Space): "Space",
        UInt16(kVK_Delete): "Backspace",
        UInt16(kVK_ForwardDelete): "Delete",
        UInt16(kVK_F1): "F1",
        UInt16(kVK_F2): "F2",
        UInt16(kVK_F3): "F3",
        UInt16(kVK_F4): "F4",
        UInt16(kVK_F5): "F5",
        UInt16(kVK_F6): "F6",
        UInt16(kVK_F7): "F7",
        UInt16(kVK_F8): "F8",
        UInt16(kVK_F9): "F9",
        UInt16(kVK_F10): "F10",
        UInt16(kVK_F11): "F11",
        UInt16(kVK_F12): "F12",
        UInt16(kVK_ANSI_0): "0",
        UInt16(kVK_ANSI_1): "1",
        UInt16(kVK_ANSI_2): "2",
        UInt16(kVK_ANSI_3): "3",
        UInt16(kVK_ANSI_4): "4",
        UInt16(kVK_ANSI_5): "5",
        UInt16(kVK_ANSI_6): "6",
        UInt16(kVK_ANSI_7): "7",
        UInt16(kVK_ANSI_8): "8",
        UInt16(kVK_ANSI_9): "9",
        UInt16(kVK_ANSI_Comma): ",",
        UInt16(kVK_ANSI_Period): ".",
        UInt16(kVK_ANSI_Slash): "/",
        UInt16(kVK_ANSI_Minus): "-",
        UInt16(kVK_ANSI_Equal): "=",
        UInt16(kVK_ANSI_Grave): "`",
        UInt16(kVK_ANSI_LeftBracket): "[",
        UInt16(kVK_ANSI_RightBracket): "]",
        UInt16(kVK_ANSI_Semicolon): ";",
        UInt16(kVK_ANSI_Quote): "'",
        UInt16(kVK_ANSI_Backslash): "\\",
    ]

    private static let letterKeyCodes: [UInt16: String] = [
        UInt16(kVK_ANSI_A): "A", UInt16(kVK_ANSI_B): "B", UInt16(kVK_ANSI_C): "C",
        UInt16(kVK_ANSI_D): "D", UInt16(kVK_ANSI_E): "E", UInt16(kVK_ANSI_F): "F",
        UInt16(kVK_ANSI_G): "G", UInt16(kVK_ANSI_H): "H", UInt16(kVK_ANSI_I): "I",
        UInt16(kVK_ANSI_J): "J", UInt16(kVK_ANSI_K): "K", UInt16(kVK_ANSI_L): "L",
        UInt16(kVK_ANSI_M): "M", UInt16(kVK_ANSI_N): "N", UInt16(kVK_ANSI_O): "O",
        UInt16(kVK_ANSI_P): "P", UInt16(kVK_ANSI_Q): "Q", UInt16(kVK_ANSI_R): "R",
        UInt16(kVK_ANSI_S): "S", UInt16(kVK_ANSI_T): "T", UInt16(kVK_ANSI_U): "U",
        UInt16(kVK_ANSI_V): "V", UInt16(kVK_ANSI_W): "W", UInt16(kVK_ANSI_X): "X",
        UInt16(kVK_ANSI_Y): "Y", UInt16(kVK_ANSI_Z): "Z",
    ]

    static let functionKeyCodes: Set<UInt16> = [
        UInt16(kVK_F1), UInt16(kVK_F2), UInt16(kVK_F3), UInt16(kVK_F4),
        UInt16(kVK_F5), UInt16(kVK_F6), UInt16(kVK_F7), UInt16(kVK_F8),
        UInt16(kVK_F9), UInt16(kVK_F10), UInt16(kVK_F11), UInt16(kVK_F12),
    ]

    static func canonicalKeyToken(keyCode: UInt16, charactersIgnoringModifiers: String?) -> String? {
        if let fixed = keyCodeTokens[keyCode] {
            return fixed
        }
        if let chars = charactersIgnoringModifiers?.uppercased(), chars.count == 1,
           let scalar = chars.unicodeScalars.first,
           (scalar.value >= 65 && scalar.value <= 90) || (scalar.value >= 48 && scalar.value <= 57) {
            return chars
        }
        return letterKeyCodes[keyCode]
    }

    static func modifierBits(from flags: NSEvent.ModifierFlags) -> UInt8 {
        var bits: UInt8 = 0
        if flags.contains(.control) { bits |= 1 }
        if flags.contains(.option) { bits |= 2 }
        if flags.contains(.shift) { bits |= 4 }
        if flags.contains(.command) { bits |= 8 }
        return bits
    }

    static func matchKey(keyCode: UInt16, modifierFlags: NSEvent.ModifierFlags, charactersIgnoringModifiers: String?) -> String? {
        guard let token = canonicalKeyToken(keyCode: keyCode, charactersIgnoringModifiers: charactersIgnoringModifiers) else {
            return nil
        }
        return "\(modifierBits(from: modifierFlags)):\(token)"
    }

    static func matchKey(for event: NSEvent) -> String? {
        matchKey(keyCode: event.keyCode, modifierFlags: event.modifierFlags, charactersIgnoringModifiers: event.charactersIgnoringModifiers)
    }

    static func canonicalSpec(keyCode: UInt16, modifierFlags: NSEvent.ModifierFlags, charactersIgnoringModifiers: String?) -> String? {
        guard let token = canonicalKeyToken(keyCode: keyCode, charactersIgnoringModifiers: charactersIgnoringModifiers) else {
            return nil
        }
        var parts: [String] = []
        if modifierFlags.contains(.control) { parts.append("Ctrl") }
        if modifierFlags.contains(.option) { parts.append("Alt") }
        if modifierFlags.contains(.shift) { parts.append("Shift") }
        if modifierFlags.contains(.command) { parts.append("Cmd") }
        parts.append(token)
        return parts.joined(separator: "+")
    }

    static func canonicalSpec(for event: NSEvent) -> String? {
        canonicalSpec(keyCode: event.keyCode, modifierFlags: event.modifierFlags, charactersIgnoringModifiers: event.charactersIgnoringModifiers)
    }

    /// Converts a canonical macOS chord (e.g. `"Cmd+,"` or `"Shift+Cmd+;"`) into AppKit `NSMenuItem`
    /// `(keyEquivalent, modifierMask)` so the menu bar always mirrors `panel.open_settings`.
    static func menuKeyEquivalent(for canonicalSpec: String?) -> (key: String, modifiers: NSEvent.ModifierFlags) {
        guard let spec = canonicalSpec?.trimmingCharacters(in: .whitespacesAndNewlines), !spec.isEmpty else {
            return ("", [])
        }
        let parts = spec.split(separator: "+").map { String($0) }
        guard let keyPart = parts.last else { return ("", []) }
        var modifiers: NSEvent.ModifierFlags = []
        for token in parts.dropLast() {
            switch token.lowercased() {
            case "ctrl": modifiers.insert(.control)
            case "alt": modifiers.insert(.option)
            case "shift": modifiers.insert(.shift)
            case "cmd": modifiers.insert(.command)
            default: break
            }
        }
        let key: String
        switch keyPart {
        case "Space": key = " "
        case "Enter": key = "\r"
        case "Backspace": key = String(UnicodeScalar(NSBackspaceCharacter)!)
        case "Delete": key = String(UnicodeScalar(NSDeleteCharacter)!)
        default:
            if keyPart.count == 1 {
                key = keyPart.lowercased()
            } else if keyPart.hasPrefix("F"), let idx = Int(keyPart.dropFirst()), (1...12).contains(idx),
                      let scalar = UnicodeScalar(NSF1FunctionKey + idx - 1) {
                key = String(scalar)
            } else {
                return ("", [])
            }
        }
        return (key, modifiers)
    }

    private static let tokenToCarbonKeyCode: [String: UInt32] = {
        var map: [String: UInt32] = [:]
        for (code, tok) in keyCodeTokens {
            if tok == "Enter" && code == UInt16(kVK_ANSI_KeypadEnter) { continue }
            map[tok] = UInt32(code)
        }
        for (code, tok) in letterKeyCodes {
            map[tok] = UInt32(code)
        }
        return map
    }()

    /// Converts a canonical chord (e.g. `"Cmd+Shift+C"`, `"F4"`, `"Cmd+Space"`) into Carbon
    /// `(keyCode, modifiers)` for config-time OS conflict probing.
    static func carbonCodeAndModifiers(forCanonical canonicalSpec: String?) -> (code: UInt32, modifiers: UInt32)? {
        guard let spec = canonicalSpec?.trimmingCharacters(in: .whitespacesAndNewlines), !spec.isEmpty else {
            return nil
        }
        let parts = spec.split(separator: "+").map { String($0) }
        guard let keyPart = parts.last, let code = tokenToCarbonKeyCode[keyPart] else { return nil }
        var modifiers: UInt32 = 0
        for token in parts.dropLast() {
            switch token.lowercased() {
            case "ctrl": modifiers |= UInt32(controlKey)
            case "alt": modifiers |= UInt32(optionKey)
            case "shift": modifiers |= UInt32(shiftKey)
            case "cmd": modifiers |= UInt32(cmdKey)
            default: break
            }
        }
        return (code, modifiers)
    }

    /// Parses a macOS shortcut display label (e.g. `"⌃⇧V"`, `"⌥␣"`, `"F12"`) into Carbon `(code, modifiers)`.
    static func carbonCodeAndModifiers(forHotKeyLabel label: String?) -> (code: UInt32, modifiers: UInt32)? {
        guard let raw = label?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        var modifiers: UInt32 = 0
        var rest = raw[...]
        while let first = rest.first {
            switch first {
            case "⌃": modifiers |= UInt32(controlKey); rest = rest.dropFirst()
            case "⌥": modifiers |= UInt32(optionKey); rest = rest.dropFirst()
            case "⇧": modifiers |= UInt32(shiftKey); rest = rest.dropFirst()
            case "⌘": modifiers |= UInt32(cmdKey); rest = rest.dropFirst()
            default: break
            }
            if !"⌃⌥⇧⌘".contains(first) { break }
        }
        let keyStr = String(rest)
        let token: String
        if keyStr == "␣" || keyStr == "Space" { token = "Space" }
        else if keyStr == "↩" || keyStr == "⏎" || keyStr == "Enter" { token = "Enter" }
        else if keyStr == "⌫" || keyStr == "Backspace" { token = "Backspace" }
        else if keyStr == "⌦" || keyStr == "Delete" { token = "Delete" }
        else { token = keyStr.uppercased() }
        guard let code = tokenToCarbonKeyCode[token] else { return nil }
        return (code, modifiers)
    }

    static func carbonCodeAndModifiers(forAny specOrLabel: String?) -> (code: UInt32, modifiers: UInt32)? {
        carbonCodeAndModifiers(forCanonical: specOrLabel) ?? carbonCodeAndModifiers(forHotKeyLabel: specOrLabel)
    }

    static func chordsMatch(_ lhs: String?, _ rhs: String?) -> Bool {
        guard let a = carbonCodeAndModifiers(forAny: lhs),
              let b = carbonCodeAndModifiers(forAny: rhs) else {
            return false
        }
        return a.code == b.code && a.modifiers == b.modifiers
    }
}

/// Config-time bridge to `lumen_domain_keybindings_json` + hot-path O(1) memory cache.
@MainActor
final class KeybindingStore: ObservableObject {
    static let defaultsKey = "launcher.keybindings.v1"

    private let defaults: UserDefaults?
    @Published private(set) var overrides: [String: String?] = [:]
    @Published private(set) var resolved: [ResolvedPanelKeybinding] = []
    @Published private(set) var externalConflicts: [PanelShortcutAction: ExternalHotKeyConflict] = [:]
    @Published var pendingConflict: PendingKeybindingConflict?
    @Published var lastError: String?

    private var matchLookup: [String: PanelShortcutAction] = [:]
    private var entryLookup: [PanelShortcutAction: ResolvedPanelKeybinding] = [:]
    var onResolvedChanged: (() -> Void)?

    init(defaults: UserDefaults?, globalHotKeyLabel: String? = nil) {
        self.defaults = defaults
        if let data = defaults?.data(forKey: Self.defaultsKey),
           let decoded = try? JSONDecoder().decode([String: String?].self, from: data) {
            self.overrides = decoded
        }
        refresh(globalHotKeyLabel: globalHotKeyLabel)
    }

    var customizedCount: Int {
        resolved.reduce(0) { $0 + ($1.is_customized ? 1 : 0) }
    }

    // MARK: - 95% Hot Path (Zero FFI, Zero Allocation, O(1) Lookup)

    func match(_ event: NSEvent) -> PanelShortcutAction? {
        match(
            keyCode: event.keyCode,
            modifierFlags: event.modifierFlags,
            charactersIgnoringModifiers: event.charactersIgnoringModifiers
        )
    }

    func match(keyCode: UInt16, modifierFlags: NSEvent.ModifierFlags, charactersIgnoringModifiers: String?) -> PanelShortcutAction? {
        guard let key = KeybindingEventCodec.matchKey(
            keyCode: keyCode,
            modifierFlags: modifierFlags,
            charactersIgnoringModifiers: charactersIgnoringModifiers
        ) else { return nil }
        if let exact = matchLookup[key] {
            return exact
        }
        // Preserve macOS ForwardDelete (⌦ / Fn+⌫) compatibility for Backspace-bound strip_context
        // unless ForwardDelete with the same modifiers is explicitly bound to another action.
        if keyCode == UInt16(kVK_ForwardDelete) {
            let bits = KeybindingEventCodec.modifierBits(from: modifierFlags)
            if matchLookup["\(bits):Backspace"] == .stripContext {
                return .stripContext
            }
        }
        return nil
    }

    func entry(for action: PanelShortcutAction) -> ResolvedPanelKeybinding? {
        entryLookup[action]
    }

    func label(for action: PanelShortcutAction) -> String? {
        entryLookup[action]?.current_label
    }

    func canonical(for action: PanelShortcutAction) -> String? {
        entryLookup[action]?.current_canonical
    }

    func keycaps(for action: PanelShortcutAction) -> [String] {
        entryLookup[action]?.current_keycaps ?? []
    }

    func entries(in category: PanelShortcutCategory) -> [ResolvedPanelKeybinding] {
        resolved.filter { $0.shortcutCategory == category }
    }

    // MARK: - 5% Config Path (Single Source of Truth via Rust lumen-domain FFI)

    func refresh(globalHotKeyLabel: String?, clipboardHotKeyLabel: String? = nil) {
        let payload = DomainRequest(
            op: "resolve",
            platform: "macos",
            overrides: overrides,
            global_hotkey: globalHotKeyLabel,
            action_id: nil,
            chord: nil,
            conflict_mode: nil,
            candidate_global: nil
        )
        guard let reply: ResolveEnvelope = Self.callDomain(payload), var result = reply.result else {
            return
        }
        if let clipLabel = clipboardHotKeyLabel?.trimmingCharacters(in: .whitespacesAndNewlines),
           !clipLabel.isEmpty {
            let collidingIDs = result.resolved.compactMap { entry -> String? in
                guard let canonical = entry.current_canonical,
                      KeybindingEventCodec.chordsMatch(canonical, clipLabel) else { return nil }
                return entry.action_id
            }
            if !collidingIDs.isEmpty {
                var patched = result.overrides
                for actionID in collidingIDs {
                    patched[actionID] = Optional<String>.none
                }
                let retryPayload = DomainRequest(
                    op: "resolve",
                    platform: "macos",
                    overrides: patched,
                    global_hotkey: globalHotKeyLabel,
                    action_id: nil,
                    chord: nil,
                    conflict_mode: nil,
                    candidate_global: nil
                )
                if let retryReply: ResolveEnvelope = Self.callDomain(retryPayload),
                   let retryResult = retryReply.result {
                    result = retryResult
                }
            }
        }
        applyResolvedState(overrides: result.overrides, resolved: result.resolved, persistChanges: result.overrides != overrides)
    }

    @discardableResult
    func set(
        action: PanelShortcutAction,
        chordSpec: String?,
        globalHotKeyLabel: String?,
        clipboardHotKeyLabel: String? = nil,
        conflictMode: String = "reject"
    ) -> Result<Void, KeybindingIssue> {
        pendingConflict = nil
        lastError = nil
        if let chordSpec,
           let clipLabel = clipboardHotKeyLabel?.trimmingCharacters(in: .whitespacesAndNewlines),
           !clipLabel.isEmpty,
           KeybindingEventCodec.chordsMatch(chordSpec, clipLabel) {
            return .failure(KeybindingIssue(
                code: "conflicts_with_global_hot_key",
                label: nil,
                global_label: clipLabel,
                existing_action_id: nil,
                existing_label: nil,
                action_id: action.rawValue
            ))
        }
        let payload = DomainRequest(
            op: "set",
            platform: "macos",
            overrides: overrides,
            global_hotkey: globalHotKeyLabel,
            action_id: action.rawValue,
            chord: chordSpec,
            conflict_mode: conflictMode,
            candidate_global: nil
        )
        guard let reply: ApplyEnvelope = Self.callDomain(payload), let result = reply.result else {
            return .failure(KeybindingIssue(code: "invalid_spec", label: nil, global_label: nil, existing_action_id: nil, existing_label: nil, action_id: nil))
        }
        if result.ok, let nextOverrides = result.overrides, let nextResolved = result.resolved {
            applyResolvedState(overrides: nextOverrides, resolved: nextResolved, persistChanges: true)
            return .success(())
        }
        let issue = result.issue ?? KeybindingIssue(code: "invalid_spec", label: nil, global_label: nil, existing_action_id: nil, existing_label: nil, action_id: nil)
        if issue.code == "conflicts_with_action",
           let existingID = issue.existing_action_id,
           let existingAction = PanelShortcutAction(rawValue: existingID),
           let chordSpec {
            let canSwap = entry(for: action)?.current_canonical != nil
            pendingConflict = PendingKeybindingConflict(
                targetAction: action,
                candidateCanonical: chordSpec,
                candidateLabel: issue.existing_label ?? chordSpec,
                existingAction: existingAction,
                canSwap: canSwap
            )
        }
        return .failure(issue)
    }

    func record(
        action: PanelShortcutAction,
        event: NSEvent,
        globalHotKeyLabel: String?,
        clipboardHotKeyLabel: String? = nil,
        model: Launcher
    ) {
        let relevantMods = event.modifierFlags.intersection([.command, .option, .control, .shift])
        if action == .toggleFloatingPreview, event.keyCode == kVK_Space, relevantMods.isEmpty {
            resetOne(action: action, globalHotKeyLabel: globalHotKeyLabel, clipboardHotKeyLabel: clipboardHotKeyLabel, model: model)
            return
        }
        guard let spec = KeybindingEventCodec.canonicalSpec(for: event) else {
            pendingConflict = nil
            lastError = KeybindingIssue(code: "invalid_spec", label: nil, global_label: nil, existing_action_id: nil, existing_label: nil, action_id: nil).message(model)
            return
        }
        if case .failure(let issue) = set(
            action: action,
            chordSpec: spec,
            globalHotKeyLabel: globalHotKeyLabel,
            clipboardHotKeyLabel: clipboardHotKeyLabel
        ) {
            if issue.code != "conflicts_with_action" {
                lastError = issue.message(model)
            }
        }
    }

    /// Probes macOS system symbolic shortcuts and transient Carbon exclusive hotkeys once at
    /// Settings display/edit time (zero hot-path cost) so users can spot external interception.
    func refreshExternalConflicts(globalHotKey: HotKey?, clipboardHotKey: HotKey? = nil) {
        var candidates: [(id: String, code: UInt32, modifiers: UInt32)] = []
        candidates.reserveCapacity(resolved.count)
        for entry in resolved {
            guard let canonical = entry.current_canonical,
                  let carbon = KeybindingEventCodec.carbonCodeAndModifiers(forCanonical: canonical) else {
                continue
            }
            candidates.append((id: entry.action_id, code: carbon.code, modifiers: carbon.modifiers))
        }
        let raw = HotKey.probeExternalConflicts(
            candidates: candidates,
            excludingGlobalHotKey: globalHotKey,
            excludingClipboardHotKey: clipboardHotKey
        )
        var mapped: [PanelShortcutAction: ExternalHotKeyConflict] = [:]
        for (actionID, conflict) in raw {
            if let action = PanelShortcutAction(rawValue: actionID) {
                mapped[action] = conflict
            }
        }
        if externalConflicts != mapped {
            externalConflicts = mapped
        }
    }

    func resolvePendingConflict(
        mode: String,
        globalHotKeyLabel: String?,
        clipboardHotKeyLabel: String? = nil,
        model: Launcher
    ) {
        guard let conflict = pendingConflict else { return }
        if mode == "cancel" {
            pendingConflict = nil
            lastError = nil
            return
        }
        if case .failure(let issue) = set(
            action: conflict.targetAction,
            chordSpec: conflict.candidateCanonical,
            globalHotKeyLabel: globalHotKeyLabel,
            clipboardHotKeyLabel: clipboardHotKeyLabel,
            conflictMode: mode
        ) {
            lastError = issue.message(model)
        }
    }

    func clear(action: PanelShortcutAction, globalHotKeyLabel: String?, clipboardHotKeyLabel: String? = nil) {
        _ = set(action: action, chordSpec: nil, globalHotKeyLabel: globalHotKeyLabel, clipboardHotKeyLabel: clipboardHotKeyLabel)
    }

    func resetOne(
        action: PanelShortcutAction,
        globalHotKeyLabel: String?,
        clipboardHotKeyLabel: String? = nil,
        model: Launcher
    ) {
        pendingConflict = nil
        lastError = nil
        if let defaultCanonical = entry(for: action)?.default_canonical,
           let clipLabel = clipboardHotKeyLabel?.trimmingCharacters(in: .whitespacesAndNewlines),
           !clipLabel.isEmpty,
           KeybindingEventCodec.chordsMatch(defaultCanonical, clipLabel) {
            let issue = KeybindingIssue(
                code: "conflicts_with_global_hot_key",
                label: nil,
                global_label: clipLabel,
                existing_action_id: nil,
                existing_label: nil,
                action_id: action.rawValue
            )
            lastError = issue.message(model)
            return
        }
        let payload = DomainRequest(
            op: "reset_one",
            platform: "macos",
            overrides: overrides,
            global_hotkey: globalHotKeyLabel,
            action_id: action.rawValue,
            chord: nil,
            conflict_mode: "swap",
            candidate_global: nil
        )
        guard let reply: ApplyEnvelope = Self.callDomain(payload), let result = reply.result else { return }
        if result.ok, let nextOverrides = result.overrides, let nextResolved = result.resolved {
            applyResolvedState(overrides: nextOverrides, resolved: nextResolved, persistChanges: true)
        } else if let issue = result.issue {
            lastError = issue.message(model)
        }
    }

    func resetAll(globalHotKeyLabel: String?, clipboardHotKeyLabel: String? = nil) {
        pendingConflict = nil
        lastError = nil
        overrides = [:]
        refresh(globalHotKeyLabel: globalHotKeyLabel, clipboardHotKeyLabel: clipboardHotKeyLabel)
        persist()
    }

    func checkGlobalHotKeyConflict(_ candidateLabel: String) -> PanelShortcutAction? {
        let payload = DomainRequest(
            op: "check_global_conflict",
            platform: "macos",
            overrides: overrides,
            global_hotkey: nil,
            action_id: nil,
            chord: nil,
            conflict_mode: nil,
            candidate_global: candidateLabel
        )
        guard let reply: GlobalConflictEnvelope = Self.callDomain(payload),
              let actionID = reply.result?.conflict_action_id else { return nil }
        return PanelShortcutAction(rawValue: actionID)
    }

    @discardableResult
    func importOverrides(_ imported: [String: String?], globalHotKeyLabel: String?, clipboardHotKeyLabel: String? = nil) -> Int {
        let clipLabel = clipboardHotKeyLabel?.trimmingCharacters(in: .whitespacesAndNewlines)
        var merged = overrides
        for (k, v) in imported {
            if let v, let clipLabel, !clipLabel.isEmpty,
               KeybindingEventCodec.chordsMatch(v, clipLabel) {
                continue
            }
            merged[k] = v
        }
        let before = overrides
        overrides = merged
        refresh(globalHotKeyLabel: globalHotKeyLabel, clipboardHotKeyLabel: clipboardHotKeyLabel)
        persist()
        return overrides.filter { before[$0.key] != $0.value }.count
    }

    // MARK: - Internal Helpers

    private func applyResolvedState(overrides nextOverrides: [String: String?], resolved nextResolved: [ResolvedPanelKeybinding], persistChanges: Bool) {
        overrides = nextOverrides
        resolved = nextResolved
        var nextMatch: [String: PanelShortcutAction] = [:]
        var nextEntries: [PanelShortcutAction: ResolvedPanelKeybinding] = [:]
        for item in nextResolved {
            guard let action = item.action else { continue }
            nextEntries[action] = item
            if let mk = item.match_key {
                nextMatch[mk] = action
            }
        }
        matchLookup = nextMatch
        entryLookup = nextEntries
        if persistChanges {
            persist()
        }
        onResolvedChanged?()
    }

    private func persist() {
        if overrides.isEmpty {
            defaults?.removeObject(forKey: Self.defaultsKey)
        } else if let data = try? JSONEncoder().encode(overrides) {
            defaults?.set(data, forKey: Self.defaultsKey)
        }
    }

    // MARK: - FFI Wire Types

    private struct DomainRequest: Encodable {
        let op: String
        let platform: String
        let overrides: [String: String?]
        let global_hotkey: String?
        let action_id: String?
        let chord: String?
        let conflict_mode: String?
        let candidate_global: String?
    }

    private struct ResolveResult: Decodable {
        let overrides: [String: String?]
        let resolved: [ResolvedPanelKeybinding]
    }

    private struct ResolveEnvelope: Decodable {
        let result: ResolveResult?
        let error: String?
    }

    private struct ApplyResult: Decodable {
        let ok: Bool
        let overrides: [String: String?]?
        let resolved: [ResolvedPanelKeybinding]?
        let issue: KeybindingIssue?
    }

    private struct ApplyEnvelope: Decodable {
        let result: ApplyResult?
        let error: String?
    }

    private struct GlobalConflictResult: Decodable {
        let conflict_action_id: String?
    }

    private struct GlobalConflictEnvelope: Decodable {
        let result: GlobalConflictResult?
        let error: String?
    }

    private static func callDomain<Response: Decodable>(_ request: DomainRequest) -> Response? {
        guard var reqBytes = try? JSONEncoder().encode(request) else { return nil }
        reqBytes.append(0)
        let replyPtr: UnsafeMutablePointer<CChar>? = reqBytes.withUnsafeBytes { buf in
            lumen_domain_keybindings_json(buf.bindMemory(to: CChar.self).baseAddress)
        }
        guard let replyPtr else { return nil }
        defer { lumen_string_free(replyPtr) }
        let data = Data(bytesNoCopy: replyPtr, count: strlen(replyPtr), deallocator: .none)
        return try? JSONDecoder().decode(Response.self, from: data)
    }
}

// MARK: - Reusable Panel Shortcut Recorder & Settings Disclosure Section

struct KeyChordRecorderControl: NSViewRepresentable {
    @ObservedObject var model: Launcher
    let accessibilityID: String
    let onRecordingChanged: (Bool) -> Void
    let onRecord: (NSEvent) -> Void

    func makeNSView(context: Context) -> HotKeyRecorder {
        let button = HotKeyRecorder(title: "", target: context.coordinator, action: #selector(Coordinator.begin(_:)))
        button.bezelStyle = .rounded
        button.controlSize = .small
        button.setAccessibilityIdentifier(accessibilityID)
        return button
    }

    func updateNSView(_ button: HotKeyRecorder, context: Context) {
        let idleTitle = model.tr("keybindings.record")
        let activeTitle = model.tr("keybindings.mac.press_esc")
        if !button.recording { button.title = idleTitle }
        button.toolTip = model.tr("keybindings.mac.press_new_shortcut")
        button.stopRecording = { [weak button] in
            let wasRecording = button?.recording == true
            button?.recording = false
            button?.title = idleTitle
            if wasRecording { onRecordingChanged(false) }
        }
        button.record = { [weak button] event in
            button?.stopRecording?()
            onRecord(event)
        }
        context.coordinator.activeTitle = activeTitle
        context.coordinator.onRecordingChanged = onRecordingChanged
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    @MainActor final class Coordinator: NSObject {
        var activeTitle = ""
        var onRecordingChanged: ((Bool) -> Void)?

        @objc func begin(_ button: HotKeyRecorder) {
            if button.recording {
                button.stopRecording?()
                return
            }
            guard button.window?.makeFirstResponder(button) == true else { return }
            button.recording = true
            button.title = activeTitle
            onRecordingChanged?(true)
        }
    }
}

struct PanelKeybindingsSettingsSection: View {
    @ObservedObject var model: Launcher
    @ObservedObject var store: KeybindingStore
    @Binding var expanded: Bool
    let onRecordingChanged: (Bool) -> Void
    @State private var quickActionsExpanded = false

    private let primaryCategories: [PanelShortcutCategory] = [
        .windowNav, .previewActions, .copyClipboard, .aiContext,
    ]

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text(model.tr("keybindings.mac.click_record_desc"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button(model.tr("common.reset_all")) {
                        store.resetAll(globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .controlSize(.small)
                    .disabled(store.customizedCount == 0)
                    .accessibilityIdentifier("settings.keybindings.reset-all")
                }

                if let conflict = store.pendingConflict {
                    conflictBanner(conflict)
                } else if let error = store.lastError {
                    Label(error, systemImage: "exclamationmark.circle")
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.amber)
                        .fixedSize(horizontal: false, vertical: true)
                }

                if !store.externalConflicts.isEmpty {
                    Label(
                        model.tr("keybindings.mac.external_conflicts_banner", ["count": "\(store.externalConflicts.count)"]),
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.amber)
                    .fixedSize(horizontal: false, vertical: true)
                } else {
                    Label(
                        model.tr("keybindings.mac.zero_conflicts"),
                        systemImage: "checkmark.circle"
                    )
                    .font(.system(size: 11))
                    .foregroundStyle(SettingsTheme.green)
                    .fixedSize(horizontal: false, vertical: true)
                }

                ForEach(primaryCategories) { category in
                    let items = store.entries(in: category)
                    if !items.isEmpty {
                        categoryGroup(title: category.title(model), items: items)
                    }
                }

                let quickItems = store.entries(in: .quickActions)
                if !quickItems.isEmpty {
                    DisclosureGroup(isExpanded: $quickActionsExpanded) {
                        categoryWell(items: quickItems)
                            .padding(.top, 4)
                    } label: {
                        HStack(spacing: 6) {
                            Text(PanelShortcutCategory.quickActions.title(model))
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(SettingsTheme.textSecondary)
                            let customQuick = quickItems.filter(\.is_customized).count
                            if customQuick > 0 {
                                Text(model.tr("keybindings.customized_count", ["count": "\(customQuick)"]))
                                    .font(.system(size: 10.5, weight: .medium))
                                    .foregroundStyle(SettingsTheme.amber)
                            }
                        }
                    }
                    .padding(.top, 2)
                }

                Text(model.tr("keybindings.mac.locked_nav_desc"))
                    .font(.system(size: 11))
                    .foregroundStyle(SettingsTheme.textTertiary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 2)
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Text(model.tr("keybindings.customize_panel_shortcuts"))
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.textPrimary)
                Spacer(minLength: 4)
                if !store.externalConflicts.isEmpty {
                    LumenStatusPill(
                        text: model.tr("keybindings.mac.os_conflict_count", ["count": "\(store.externalConflicts.count)"]),
                        color: SettingsTheme.amber
                    )
                }
                if store.customizedCount > 0 {
                    Text(model.tr("keybindings.customized_count", ["count": "\(store.customizedCount)"]))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(SettingsTheme.amber)
                } else {
                    Text(model.tr("keybindings.actions_summary", ["count": "\(store.resolved.count)"]))
                        .font(.system(size: 11))
                        .foregroundStyle(SettingsTheme.textSecondary)
                }
            }
        }
        .accessibilityIdentifier("settings.keybindings.disclosure")
        .onAppear {
            store.refreshExternalConflicts(globalHotKey: model.hotKey, clipboardHotKey: model.clipboardHotKey)
        }
        .onChange(of: expanded) { _, isOpen in
            if isOpen { store.refreshExternalConflicts(globalHotKey: model.hotKey, clipboardHotKey: model.clipboardHotKey) }
        }
        .onChange(of: store.resolved) { _, _ in
            store.refreshExternalConflicts(globalHotKey: model.hotKey, clipboardHotKey: model.clipboardHotKey)
        }
        .onChange(of: model.hotKey) { _, nextHotKey in
            store.refreshExternalConflicts(globalHotKey: nextHotKey, clipboardHotKey: model.clipboardHotKey)
        }
        .onChange(of: model.clipboardHotKey) { _, nextClipboardHotKey in
            store.refreshExternalConflicts(globalHotKey: model.hotKey, clipboardHotKey: nextClipboardHotKey)
        }
    }

    private func categoryGroup(title: String, items: [ResolvedPanelKeybinding]) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(SettingsTheme.textSecondary)
            categoryWell(items: items)
        }
    }

    private func categoryWell(items: [ResolvedPanelKeybinding]) -> some View {
        LumenSettingsWell(padding: 4) {
            VStack(spacing: 0) {
                ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                    if index > 0 {
                        LumenSettingsHairline().padding(.horizontal, 8)
                    }
                    if let action = item.action {
                        shortcutRow(action: action, item: item)
                    }
                }
            }
        }
    }

    private func shortcutRow(action: PanelShortcutAction, item: ResolvedPanelKeybinding) -> some View {
        HStack(spacing: 8) {
            HStack(spacing: 5) {
                Text(action.title(model))
                    .font(.system(size: 12.5))
                    .foregroundStyle(SettingsTheme.textPrimary)
                    .lineLimit(1)
                if item.is_customized {
                    Circle()
                        .fill(SettingsTheme.amber)
                        .frame(width: 5, height: 5)
                        .accessibilityLabel(model.tr("keybindings.customized"))
                }
                if let external = store.externalConflicts[action] {
                    let badgeText = external == .systemSymbolic
                        ? model.tr("settings.system_bc0792")
                        : model.tr("keybindings.in_use")
                    let badgeHelp = external == .systemSymbolic
                        ? model.tr("keybindings.mac.system_conflict")
                        : model.tr("keybindings.mac.other_app_conflict")
                    Label(badgeText, systemImage: "exclamationmark.triangle.fill")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(SettingsTheme.amber)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(SettingsTheme.amber.opacity(0.14)))
                        .help(badgeHelp)
                        .fixedSize()
                }
            }
            Spacer(minLength: 8)
            if !item.current_keycaps.isEmpty {
                HStack(spacing: 5) {
                    ShortcutKeycaps(tokens: item.current_keycaps, accessibilityLabel: item.current_label ?? "")
                        .fixedSize()
                    if action == .toggleFloatingPreview {
                        Text(model.tr("keybindings.plus_space"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(SettingsTheme.textTertiary)
                            .help(model.tr("keybindings.mac.space_floating_hint"))
                            .fixedSize()
                    }
                }
            } else if action == .toggleFloatingPreview {
                HStack(spacing: 5) {
                    ShortcutKeycaps(tokens: ["␣"], accessibilityLabel: model.tr("keybindings.mac.space_browse"))
                        .fixedSize()
                    Text(model.tr("keybindings.browse"))
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1.5)
                        .background(Capsule().fill(SettingsTheme.wellBackground))
                        .overlay(Capsule().strokeBorder(SettingsTheme.hairline, lineWidth: 0.75))
                        .fixedSize()
                }
                .help(model.tr("keybindings.mac.space_floating_record"))
            } else {
                Text(model.tr("keybindings.unbound"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textTertiary)
            }
            KeyChordRecorderControl(
                model: model,
                accessibilityID: "settings.keybinding.record.\(action.rawValue)",
                onRecordingChanged: onRecordingChanged,
                onRecord: { event in
                    store.record(action: action, event: event, globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                }
            )
            .fixedSize()
            if item.current_canonical != nil {
                Button(model.tr("settings.clear_719ea3")) {
                    store.clear(action: action, globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label)
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .controlSize(.small)
                .fixedSize()
            }
            if item.is_customized {
                Button(model.tr("common.reset")) {
                    store.resetOne(action: action, globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .controlSize(.small)
                .fixedSize()
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
    }

    private func conflictBanner(_ conflict: PendingKeybindingConflict) -> some View {
        LumenSettingsWell(padding: 10) {
            VStack(alignment: .leading, spacing: 8) {
                Label(
                    model.tr("keybindings.conflict_assigned_to", ["shortcut": "\(conflict.candidateLabel)", "action": "\(conflict.existingAction.title(model))"]),
                    systemImage: "exclamationmark.triangle"
                )
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(SettingsTheme.amber)
                HStack(spacing: 8) {
                    if conflict.canSwap {
                        Button(model.tr("keybindings.swap")) {
                            store.resolvePendingConflict(mode: "swap", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                        }
                        .buttonStyle(LumenPrimaryButtonStyle())
                        .controlSize(.small)
                    }
                    Button(model.tr("keybindings.replace_unbind")) {
                        store.resolvePendingConflict(mode: "replace", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .controlSize(.small)
                    Button(model.tr("common.cancel")) {
                        store.resolvePendingConflict(mode: "cancel", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .controlSize(.small)
                }
            }
        }
    }
}
