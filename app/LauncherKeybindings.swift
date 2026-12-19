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
        case .windowNav: return model.t("窗口与导航", "Window & Navigation")
        case .previewActions: return model.t("预览与操作", "Preview & Actions")
        case .copyClipboard: return model.t("复制与剪贴板", "Copy & Clipboard")
        case .aiContext: return model.t("AI 与上下文", "AI & Context")
        case .quickActions: return model.t("上下文快捷动作", "Context Quick Actions")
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
        case .openSettings: return model.t("打开偏好设置", "Open Settings")
        case .focusSearch: return model.t("聚焦并全选搜索框", "Focus & Select Search")
        case .toggleInlinePreview: return model.t("开关右侧内嵌预览", "Toggle Inline Preview")
        case .toggleFloatingPreview: return model.t("开关独立悬浮预览", "Toggle Floating Preview")
        case .toggleContextMenu: return model.t("展开上下文动作菜单", "Toggle Action Menu")
        case .alternateAction: return model.t("备选动作 / 翻译原位替换", "Alternate Action / Replace Selection")
        case .copyName: return model.t("复制文件名", "Copy File Name")
        case .copyPath: return model.t("复制完整路径", "Copy Full Path")
        case .clipboardQuickAction: return model.t("剪贴板动作菜单", "Clipboard Actions Menu")
        case .askAiSelected: return model.t("已选文件送入 AI 助手", "Ask AI with Selected Files")
        case .stripContext: return model.t("清除划词 / 剪贴板横幅", "Strip Captured Context")
        case .quickAction1: return model.t("上下文快捷动作 1", "Context Quick Action 1")
        case .quickAction2: return model.t("上下文快捷动作 2", "Context Quick Action 2")
        case .quickAction3: return model.t("上下文快捷动作 3", "Context Quick Action 3")
        case .quickAction4: return model.t("上下文快捷动作 4", "Context Quick Action 4")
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
            return model.t("请搭配 ⌘、⌃ 或 ⌥ 修饰键，或使用 F1–F12 功能键。",
                           "Combine with ⌘, ⌃, or ⌥, or use an F1–F12 function key.")
        case "shift_only_printable_disallowed":
            return model.t("不可仅用 ⇧ 搭配字符键（会影响搜索框输入大写字母与符号）。",
                           "Shift alone with a character key cannot be bound (it breaks typing uppercase & symbols).")
        case "reserved_text_editing":
            let lbl = label ?? ""
            return model.t("\(lbl) 用于搜索框文本编辑，不可重绑。",
                           "\(lbl) is reserved for search field text editing.")
        case "reserved_system":
            let lbl = label ?? ""
            return model.t("\(lbl) 为 macOS 系统保留快捷键，不可重绑。",
                           "\(lbl) is reserved by macOS.")
        case "conflicts_with_global_hot_key":
            let lbl = global_label ?? ""
            return model.t("与全局呼出快捷键（\(lbl)）冲突，请先修改全局快捷键或选择其他组合。",
                           "Conflicts with the global shortcut (\(lbl)). Choose another combination.")
        case "conflicts_with_action":
            let actionTitle = existing_action_id
                .flatMap(PanelShortcutAction.init(rawValue:))
                .map { $0.title(model) } ?? (existing_action_id ?? "")
            let lbl = existing_label ?? ""
            return model.t("\(lbl) 已被「\(actionTitle)」占用。",
                           "\(lbl) is already used by “\(actionTitle)”.")
        default:
            return model.t("不支持此按键组合，请使用修饰键搭配字母、数字、常用符号、空格、回车、退格或 F1–F12。",
                           "Unsupported shortcut. Use modifiers with letters, digits, punctuation, Space, Return, Backspace, or F1–F12.")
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
        let idleTitle = model.t("录制", "Record")
        let activeTitle = model.t("按键… (Esc)", "Press… (Esc)")
        if !button.recording { button.title = idleTitle }
        button.toolTip = model.t("按下新快捷键，Esc 取消。", "Press a new shortcut (Esc cancels).")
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
                    Text(model.t("点击「录制」修改任意面板快捷键，或清空禁用。修改后底栏与菜单提示将实时同步。",
                                 "Click Record to customize any in-panel shortcut or clear to disable it. Footer and menu hints update live."))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button(model.t("全部恢复默认", "Reset All")) {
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
                        model.t(
                            "检测到 \(store.externalConflicts.count) 项快捷键与系统或其他软件的全局热键冲突（已标注），按键可能被提前拦截，建议改键。",
                            "Detected \(store.externalConflicts.count) shortcut(s) conflicting with macOS or another app's global hotkey (marked below). Rebinding is recommended."
                        ),
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.amber)
                    .fixedSize(horizontal: false, vertical: true)
                } else {
                    Label(
                        model.t(
                            "已检测：当前面板快捷键与 macOS 系统快捷键及标准全局热键 0 冲突（面板快捷键仅在 Lumen 聚焦时生效，不干扰其他软件）。",
                            "Checked: 0 conflicts with enabled macOS shortcuts or standard global hotkeys (panel shortcuts apply only while Lumen is focused)."
                        ),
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
                                Text(model.t("已自定义 \(customQuick)", "\(customQuick) customized"))
                                    .font(.system(size: 10.5, weight: .medium))
                                    .foregroundStyle(SettingsTheme.amber)
                            }
                        }
                    }
                    .padding(.top, 2)
                }

                Text(model.t("导航与文本编辑保护键（Esc、Enter、Tab、↑↓、PgUp/PgDn、浏览态空格、⌘C/V/X/A/Z、⌘Q/W/H/M）固定保留，防止误操作导致无法输入或退出。",
                             "Core navigation and editing shortcuts (Esc, Return, Tab, arrows, Page Up/Down, browse Space, ⌘C/V/X/A/Z, ⌘Q/W/H/M) remain locked for safety."))
                    .font(.system(size: 11))
                    .foregroundStyle(SettingsTheme.textTertiary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 2)
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Text(model.t("自定义面板快捷键", "Customize Panel Shortcuts"))
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.textPrimary)
                Spacer(minLength: 4)
                if !store.externalConflicts.isEmpty {
                    LumenStatusPill(
                        text: model.t("\(store.externalConflicts.count) 项外部冲突", "\(store.externalConflicts.count) OS conflict"),
                        color: SettingsTheme.amber
                    )
                }
                if store.customizedCount > 0 {
                    Text(model.t("已自定义 \(store.customizedCount) 项", "\(store.customizedCount) customized"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(SettingsTheme.amber)
                } else {
                    Text(model.t("预览、菜单、复制路径等 \(store.resolved.count) 项",
                                 "\(store.resolved.count) actions (preview, menu, copy…)"))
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
                        .accessibilityLabel(model.t("已自定义", "Customized"))
                }
                if let external = store.externalConflicts[action] {
                    let badgeText = external == .systemSymbolic
                        ? model.t("系统冲突", "System")
                        : model.t("外部占用", "In Use")
                    let badgeHelp = external == .systemSymbolic
                        ? model.t("与当前已启用的 macOS 系统快捷键冲突，按键可能被系统提前拦截，建议改键。",
                                  "Conflicts with an enabled macOS system shortcut and may be intercepted before reaching Lumen.")
                        : model.t("已被其他软件注册为全局热键，在 Lumen 内按下可能被拦截，建议改键。",
                                  "Registered globally by another running app and may be intercepted before reaching Lumen.")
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
                        Text(model.t("+ 浏览态 ␣", "+ Space"))
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(SettingsTheme.textTertiary)
                            .help(model.t("在结果列表浏览态按空格依然可触发独立悬浮预览。",
                                          "Pressing Space while browsing results still toggles Floating Preview."))
                            .fixedSize()
                    }
                }
            } else if action == .toggleFloatingPreview {
                HStack(spacing: 5) {
                    ShortcutKeycaps(tokens: ["␣"], accessibilityLabel: model.t("空格（浏览态）", "Space (Browse)"))
                        .fixedSize()
                    Text(model.t("浏览态", "Browse"))
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1.5)
                        .background(Capsule().fill(SettingsTheme.wellBackground))
                        .overlay(Capsule().strokeBorder(SettingsTheme.hairline, lineWidth: 0.75))
                        .fixedSize()
                }
                .help(model.t("选中结果条目后按空格即可开关独立悬浮预览；点「录制」可额外绑定输入态直接快捷键。",
                              "Select a result row and press Space to toggle Floating Preview. Click Record to add a direct shortcut usable while typing."))
            } else {
                Text(model.t("未设置", "Unbound"))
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
                Button(model.t("清除", "Clear")) {
                    store.clear(action: action, globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label)
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .controlSize(.small)
                .fixedSize()
            }
            if item.is_customized {
                Button(model.t("复位", "Reset")) {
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
                    model.t(
                        "\(conflict.candidateLabel) 已被「\(conflict.existingAction.title(model))」占用。",
                        "\(conflict.candidateLabel) is already assigned to “\(conflict.existingAction.title(model))”."
                    ),
                    systemImage: "exclamationmark.triangle"
                )
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(SettingsTheme.amber)
                HStack(spacing: 8) {
                    if conflict.canSwap {
                        Button(model.t("一键互换", "Swap")) {
                            store.resolvePendingConflict(mode: "swap", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                        }
                        .buttonStyle(LumenPrimaryButtonStyle())
                        .controlSize(.small)
                    }
                    Button(model.t("覆盖（对方置空）", "Replace (Unbind Other)")) {
                        store.resolvePendingConflict(mode: "replace", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .controlSize(.small)
                    Button(model.t("取消", "Cancel")) {
                        store.resolvePendingConflict(mode: "cancel", globalHotKeyLabel: model.hotKey?.label, clipboardHotKeyLabel: model.clipboardHotKey?.label, model: model)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .controlSize(.small)
                }
            }
        }
    }
}
