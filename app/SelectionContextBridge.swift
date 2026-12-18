import AppKit
import ApplicationServices
import Combine
import Foundation
import os

/// On-demand context captured from the frontmost application or pasteboard when opening Lumen.
enum CapturedContext: Equatable, Sendable {
    case selectedText(text: String, appName: String?, canReplace: Bool)
    case selectedFiles(paths: [String], appName: String?)
    case clipboardText(text: String)

    var textPayload: String? {
        switch self {
        case .selectedText(let text, _, _), .clipboardText(let text):
            return text
        case .selectedFiles:
            return nil
        }
    }

    var filePaths: [String] {
        switch self {
        case .selectedFiles(let paths, _):
            return paths
        case .selectedText, .clipboardText:
            return []
        }
    }

    var canReplaceInPlace: Bool {
        switch self {
        case .selectedText(_, _, let canReplace):
            return canReplace
        case .selectedFiles, .clipboardText:
            return false
        }
    }

    var characterCount: Int {
        textPayload?.count ?? 0
    }

    func badgeTitle(chinese: Bool) -> String {
        switch self {
        case .selectedText(let text, _, _):
            let count = text.count
            return chinese
                ? "已选 \(count) 字"
                : "Selected \(count) \(count == 1 ? "char" : "chars")"
        case .selectedFiles(let paths, _):
            let count = paths.count
            return chinese
                ? "已选 \(count) 个文件"
                : "\(count) \(count == 1 ? "file" : "files") selected"
        case .clipboardText(let text):
            let count = text.count
            return chinese
                ? "剪贴板 \(count) 字"
                : "Clipboard \(count) \(count == 1 ? "char" : "chars")"
        }
    }
}

/// Snapshot of the frontmost focused Accessibility element for text selection inspection.
struct SelectionAXElementState: Equatable, Sendable {
    let role: String?
    let subrole: String?
    let selectedText: String?
    let isSelectedTextSettable: Bool
    let isEditable: Bool
}

/// Result of off-main-thread Accessibility selection probing.
enum AccessibilityCaptureOutcome: Equatable, Sendable {
    /// Focused element or ancestor is a password/secure field; callers must hard-abort without clipboard fallback.
    case secureField
    /// Captured active text selection or Finder file selection.
    case captured(CapturedContext)
    /// No AX selection present; callers may safely fall back to fresh non-sensitive clipboard text.
    case none
}

/// Abstraction over macOS Accessibility APIs for single-shot selection capture and testing.
protocol SelectionAXAdapter: Sendable {
    func isTrusted() -> Bool
    func focusedElementState(in pid: pid_t) -> SelectionAXElementState?
    func focusedElementState(in pid: pid_t, allowDeepWake: Bool) -> SelectionAXElementState?
    func selectedFileURLs(in pid: pid_t, limit: Int) -> [URL]
}

extension SelectionAXAdapter {
    func focusedElementState(in pid: pid_t, allowDeepWake: Bool) -> SelectionAXElementState? {
        focusedElementState(in: pid)
    }
}

/// Opaque Accessibility node handle abstracting `AXUIElement` so `NativeSelectionAXAdapter` is testable.
enum SelectionAXNode: Hashable, @unchecked Sendable {
    case native(AXUIElement)
    case mock(String)

    static func == (lhs: SelectionAXNode, rhs: SelectionAXNode) -> Bool {
        switch (lhs, rhs) {
        case (.mock(let a), .mock(let b)):
            return a == b
        case (.native(let a), .native(let b)):
            return CFEqual(a, b)
        default:
            return false
        }
    }

    func hash(into hasher: inout Hasher) {
        switch self {
        case .native(let element):
            hasher.combine(0)
            hasher.combine(CFHash(element))
        case .mock(let id):
            hasher.combine(1)
            hasher.combine(id)
        }
    }

    var axElement: AXUIElement? {
        if case .native(let element) = self { return element }
        return nil
    }
}

/// Narrow OS Accessibility bridge backing `NativeSelectionAXAdapter`.
protocol SelectionAXSystemBridge: Sendable {
    func isTrusted() -> Bool
    func applicationElement(for pid: pid_t) -> SelectionAXNode?
    func systemFocusedElement(for pid: pid_t) -> SelectionAXNode?
    func roleAndSubrole(of node: SelectionAXNode) -> (String?, String?)
    func elementAttribute(_ attribute: String, of node: SelectionAXNode) -> SelectionAXNode?
    func stringAttribute(_ attribute: String, of node: SelectionAXNode) -> String?
    func boolAttribute(_ attribute: String, of node: SelectionAXNode) -> Bool?
    func urlAttribute(_ attribute: String, of node: SelectionAXNode) -> URL?
    func elementArrayAttribute(_ attribute: String, of node: SelectionAXNode) -> [SelectionAXNode]?
    func parameterizedStringAttribute(_ attribute: String, parameterAttribute: String, of node: SelectionAXNode) -> String?
    func isAttributeSettable(_ attribute: String, of node: SelectionAXNode) -> Bool
    func setBoolAttribute(_ attribute: String, value: Bool, on node: SelectionAXNode) -> Bool
}

extension SelectionAXSystemBridge {
    func systemFocusedElement(for pid: pid_t) -> SelectionAXNode? { nil }
}

struct LiveSelectionAXSystemBridge: SelectionAXSystemBridge {
    let messagingTimeoutSeconds: Float

    init(messagingTimeoutSeconds: Float = NativeSelectionAXAdapter.messagingTimeoutSeconds) {
        self.messagingTimeoutSeconds = messagingTimeoutSeconds
    }

    func isTrusted() -> Bool {
        AXIsProcessTrusted()
    }

    func applicationElement(for pid: pid_t) -> SelectionAXNode? {
        guard pid > 0 else { return nil }
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, messagingTimeoutSeconds)
        return .native(app)
    }

    func systemFocusedElement(for pid: pid_t) -> SelectionAXNode? {
        guard pid > 0 else { return nil }
        let systemWide = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(systemWide, messagingTimeoutSeconds)
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(systemWide, kAXFocusedUIElementAttribute as CFString, &value) == .success,
              let ref = value,
              CFGetTypeID(ref) == AXUIElementGetTypeID() else {
            return nil
        }
        let element = ref as! AXUIElement
        var elementPID: pid_t = 0
        guard AXUIElementGetPid(element, &elementPID) == .success,
              elementPID > 0,
              elementPID != ProcessInfo.processInfo.processIdentifier else {
            return nil
        }
        // Accept exact frontmost PID or a non-GUI helper renderer process (e.g. Electron/Chromium OOPIF).
        let isMatchingOrHelper = elementPID == pid || NSRunningApplication(processIdentifier: elementPID) == nil
        guard isMatchingOrHelper else { return nil }
        AXUIElementSetMessagingTimeout(element, messagingTimeoutSeconds)
        return .native(element)
    }

    func roleAndSubrole(of node: SelectionAXNode) -> (String?, String?) {
        guard let element = node.axElement else { return (nil, nil) }
        let names = [kAXRoleAttribute as String, kAXSubroleAttribute as String]
        var result: CFArray?
        if AXUIElementCopyMultipleAttributeValues(element, names as CFArray, [], &result) == .success,
           let values = result as? [CFTypeRef], values.count == 2 {
            return (values[0] as? String, values[1] as? String)
        }
        return (
            stringAttribute(kAXRoleAttribute as String, of: node),
            stringAttribute(kAXSubroleAttribute as String, of: node)
        )
    }

    func elementAttribute(_ attribute: String, of node: SelectionAXNode) -> SelectionAXNode? {
        guard let value = rawAttribute(attribute, of: node),
              CFGetTypeID(value) == AXUIElementGetTypeID() else {
            return nil
        }
        let child = value as! AXUIElement
        AXUIElementSetMessagingTimeout(child, messagingTimeoutSeconds)
        return .native(child)
    }

    func stringAttribute(_ attribute: String, of node: SelectionAXNode) -> String? {
        rawAttribute(attribute, of: node) as? String
    }

    func boolAttribute(_ attribute: String, of node: SelectionAXNode) -> Bool? {
        rawAttribute(attribute, of: node) as? Bool
    }

    func urlAttribute(_ attribute: String, of node: SelectionAXNode) -> URL? {
        guard let value = rawAttribute(attribute, of: node) else { return nil }
        if let url = value as? URL { return url }
        if let string = value as? String { return URL(string: string) }
        return nil
    }

    func elementArrayAttribute(_ attribute: String, of node: SelectionAXNode) -> [SelectionAXNode]? {
        guard let objects = rawAttribute(attribute, of: node) as? [AnyObject] else { return nil }
        let typeID = AXUIElementGetTypeID()
        return objects.compactMap { item in
            let ref = item as CFTypeRef
            guard CFGetTypeID(ref) == typeID else { return nil }
            let element = ref as! AXUIElement
            AXUIElementSetMessagingTimeout(element, messagingTimeoutSeconds)
            return .native(element)
        }
    }

    func parameterizedStringAttribute(_ attribute: String, parameterAttribute: String, of node: SelectionAXNode) -> String? {
        guard let element = node.axElement,
              let parameter = rawAttribute(parameterAttribute, of: node) else {
            return nil
        }
        var value: CFTypeRef?
        guard AXUIElementCopyParameterizedAttributeValue(element, attribute as CFString, parameter, &value) == .success else {
            return nil
        }
        return value as? String
    }

    func isAttributeSettable(_ attribute: String, of node: SelectionAXNode) -> Bool {
        guard let element = node.axElement else { return false }
        var settable: DarwinBoolean = false
        return AXUIElementIsAttributeSettable(element, attribute as CFString, &settable) == .success && settable.boolValue
    }

    func setBoolAttribute(_ attribute: String, value: Bool, on node: SelectionAXNode) -> Bool {
        guard let element = node.axElement else { return false }
        return AXUIElementSetAttributeValue(
            element,
            attribute as CFString,
            value ? kCFBooleanTrue : kCFBooleanFalse
        ) == .success
    }

    /// Resolve the standard unmodified Command-V item regardless of menu language.
    /// AX encodes Command implicitly, so zero excludes Shift, Control, Option and NoCommand.
    func pasteMenuItem(for pid: pid_t) -> SelectionAXNode? {
        guard let app = applicationElement(for: pid),
              let bar = elementAttribute(kAXMenuBarAttribute, of: app),
              let headings = elementArrayAttribute(kAXChildrenAttribute, of: bar) else { return nil }
        let keys = [kAXMenuItemCmdCharAttribute, kAXMenuItemCmdModifiersAttribute, kAXEnabledAttribute] as CFArray
        for heading in headings {
            guard let menu = elementArrayAttribute(kAXChildrenAttribute, of: heading)?.first,
                  let items = elementArrayAttribute(kAXChildrenAttribute, of: menu) else { continue }
            for item in items {
                guard let element = item.axElement else { continue }
                var values: CFArray?
                guard AXUIElementCopyMultipleAttributeValues(element, keys, [], &values) == .success,
                      let fields = values as? [Any], fields.count == 3,
                      (fields[0] as? String)?.lowercased() == "v",
                      (fields[1] as? NSNumber)?.intValue == 0 else { continue }
                return fields[2] as? Bool == true ? item : nil
            }
        }
        return nil
    }

    private func rawAttribute(_ attribute: String, of node: SelectionAXNode) -> CFTypeRef? {
        guard let element = node.axElement else { return nil }
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success else { return nil }
        return value
    }
}

/// Live macOS Accessibility adapter with a bounded 0.15s IPC timeout and lazy Electron/WebArea support.
struct NativeSelectionAXAdapter: SelectionAXAdapter {
    static let messagingTimeoutSeconds: Float = 0.15
    private static let manualAccessibilityAttribute = "AXManualAccessibility"
    private static let enhancedUserInterfaceAttribute = "AXEnhancedUserInterface"
    private static let selectedTextMarkerRangeAttribute = "AXSelectedTextMarkerRange"
    private static let stringForTextMarkerRangeAttribute = "AXStringForTextMarkerRange"
    private static let secureTextFieldIdentifier = "AXSecureTextField"
    private static let webAreaRole = "AXWebArea"
    private static let editableAttribute = "AXEditable"
    private static let maxManualAXTrackedPIDs = 64
    private static let maxParentWalkHops = 64
    private static let maxWindowTraversalDepth = 18
    private static let maxWindowTraversalNodes = 320
    private static let skippedContainerRoles: Set<String> = [
        kAXTableRole as String,
        kAXOutlineRole as String,
        kAXToolbarRole as String,
        kAXMenuBarRole as String,
        kAXListRole as String,
    ]
    private static let skippedLeafRoles: Set<String> = [
        kAXButtonRole as String,
        kAXImageRole as String,
        kAXStaticTextRole as String,
        kAXCheckBoxRole as String,
        kAXRadioButtonRole as String,
        kAXMenuButtonRole as String,
        kAXPopUpButtonRole as String,
        "AXLink",
        "AXHeading",
    ]

    private let bridge: SelectionAXSystemBridge
    private let manualAXWakeDelayMicroseconds: useconds_t
    private let activatedManualAXPIDs = OSAllocatedUnfairLock(initialState: Set<pid_t>())

    init(
        bridge: SelectionAXSystemBridge = LiveSelectionAXSystemBridge(),
        manualAXWakeDelayMicroseconds: useconds_t = 90_000
    ) {
        self.bridge = bridge
        self.manualAXWakeDelayMicroseconds = manualAXWakeDelayMicroseconds
    }

    func isTrusted() -> Bool {
        bridge.isTrusted()
    }

    func focusedElementState(in pid: pid_t) -> SelectionAXElementState? {
        focusedElementState(in: pid, allowDeepWake: true)
    }

    func focusedElementState(in pid: pid_t, allowDeepWake: Bool) -> SelectionAXElementState? {
        guard pid > 0, let app = bridge.applicationElement(for: pid) else { return nil }

        if let focused = focusedElement(in: app, pid: pid) {
            let (role, subrole) = bridge.roleAndSubrole(of: focused)
            // Hard privacy boundary: abort before touching kAXSelectedTextAttribute or AXManualAccessibility on password fields.
            if isSecureField(role: role, subrole: subrole) {
                return SelectionAXElementState(
                    role: role,
                    subrole: subrole,
                    selectedText: nil,
                    isSelectedTextSettable: false,
                    isEditable: false
                )
            }
            if let state = selectionStateFromHierarchy(app: app, focused: focused, role: role, subrole: subrole) {
                return state
            }
            if allowDeepWake, wakeManualAccessibilityIfNeeded(pid: pid, app: app) {
                if let wokenFocused = focusedElement(in: app, pid: pid) {
                    let (wokenRole, wokenSubrole) = bridge.roleAndSubrole(of: wokenFocused)
                    if isSecureField(role: wokenRole, subrole: wokenSubrole) {
                        return SelectionAXElementState(
                            role: wokenRole,
                            subrole: wokenSubrole,
                            selectedText: nil,
                            isSelectedTextSettable: false,
                            isEditable: false
                        )
                    }
                    if let wokenState = selectionStateFromHierarchy(
                        app: app,
                        focused: wokenFocused,
                        role: wokenRole,
                        subrole: wokenSubrole
                    ) {
                        return wokenState
                    }
                    return SelectionAXElementState(
                        role: wokenRole,
                        subrole: wokenSubrole,
                        selectedText: nil,
                        isSelectedTextSettable: false,
                        isEditable: false
                    )
                }
                if let wokenFallback = selectionStateFromFocusedWindowWebArea(app: app) {
                    return wokenFallback
                }
            }
            return SelectionAXElementState(
                role: role,
                subrole: subrole,
                selectedText: nil,
                isSelectedTextSettable: false,
                isEditable: false
            )
        }

        if allowDeepWake, wakeManualAccessibilityIfNeeded(pid: pid, app: app) {
            if let wokenFocused = focusedElement(in: app, pid: pid) {
                let (wokenRole, wokenSubrole) = bridge.roleAndSubrole(of: wokenFocused)
                if isSecureField(role: wokenRole, subrole: wokenSubrole) {
                    return SelectionAXElementState(
                        role: wokenRole,
                        subrole: wokenSubrole,
                        selectedText: nil,
                        isSelectedTextSettable: false,
                        isEditable: false
                    )
                }
                if let wokenState = selectionStateFromHierarchy(
                    app: app,
                    focused: wokenFocused,
                    role: wokenRole,
                    subrole: wokenSubrole
                ) {
                    return wokenState
                }
            }
            if let fallbackState = selectionStateFromFocusedWindowWebArea(app: app) {
                return fallbackState
            }
        }
        return selectionStateFromFocusedWindowWebArea(app: app)
    }

    func selectedFileURLs(in pid: pid_t, limit: Int) -> [URL] {
        guard pid > 0, limit > 0,
              let app = bridge.applicationElement(for: pid),
              let focused = focusedElement(in: app, pid: pid) else {
            return []
        }
        let selectedChildren = bridge.elementArrayAttribute(kAXSelectedChildrenAttribute as String, of: focused) ?? []
        let items = selectedChildren.isEmpty
            ? (bridge.elementArrayAttribute(kAXSelectedRowsAttribute as String, of: focused) ?? [])
            : selectedChildren
        return items.prefix(limit).compactMap { bridge.urlAttribute(kAXURLAttribute as String, of: $0) }
    }

    private func isSecureField(role: String?, subrole: String?) -> Bool {
        role == Self.secureTextFieldIdentifier || subrole == Self.secureTextFieldIdentifier
    }

    private func selectionStateFromHierarchy(
        app: SelectionAXNode,
        focused: SelectionAXNode,
        role: String?,
        subrole: String?
    ) -> SelectionAXElementState? {
        if let selectedText = extractSelectedText(from: focused) {
            let settable = bridge.isAttributeSettable(kAXSelectedTextAttribute as String, of: focused)
            let editable = role == Self.webAreaRole ? (bridge.boolAttribute(Self.editableAttribute, of: focused) ?? false) : false
            return SelectionAXElementState(
                role: role,
                subrole: subrole,
                selectedText: selectedText,
                isSelectedTextSettable: settable,
                isEditable: editable
            )
        }
        if let ancestorState = selectionStateFromAncestors(of: focused) {
            return ancestorState
        }
        return selectionStateFromFocusedWindowWebArea(app: app)
    }

    private func selectionStateFromAncestors(of element: SelectionAXNode) -> SelectionAXElementState? {
        var cursor: SelectionAXNode? = element
        for _ in 0..<Self.maxParentWalkHops {
            guard let parent = cursor.flatMap({ bridge.elementAttribute(kAXParentAttribute as String, of: $0) }) else {
                break
            }
            let (role, subrole) = bridge.roleAndSubrole(of: parent)
            if isSecureField(role: role, subrole: subrole) {
                return SelectionAXElementState(
                    role: role,
                    subrole: subrole,
                    selectedText: nil,
                    isSelectedTextSettable: false,
                    isEditable: false
                )
            }
            if role == kAXApplicationRole || role == kAXWindowRole {
                break
            }
            let selectedText: String?
            if role == Self.webAreaRole || role == kAXTextAreaRole || role == kAXTextFieldRole {
                selectedText = extractSelectedText(from: parent)
            } else if let direct = bridge.stringAttribute(kAXSelectedTextAttribute as String, of: parent),
                      SelectionContextBridge.hasVisibleSelectionText(direct) {
                selectedText = direct
            } else {
                selectedText = nil
            }
            if let selectedText {
                return SelectionAXElementState(
                    role: role,
                    subrole: subrole,
                    selectedText: selectedText,
                    isSelectedTextSettable: false,
                    isEditable: false
                )
            }
            cursor = parent
        }
        return nil
    }

    private func selectionStateFromFocusedWindowWebArea(app: SelectionAXNode) -> SelectionAXElementState? {
        let windows = [
            bridge.elementAttribute(kAXFocusedWindowAttribute as String, of: app),
            bridge.elementAttribute(kAXMainWindowAttribute as String, of: app),
        ].compactMap { $0 }
        var seenWindows: [SelectionAXNode] = []
        for window in windows where !seenWindows.contains(window) {
            seenWindows.append(window)
            var queue: [(element: SelectionAXNode, depth: Int)] = [(window, 0)]
            var head = 0
            var visitedCount = 0

            while head < queue.count, visitedCount < Self.maxWindowTraversalNodes {
                let current = queue[head]
                head += 1
                visitedCount += 1

                let (role, subrole) = bridge.roleAndSubrole(of: current.element)
                if isSecureField(role: role, subrole: subrole) {
                    continue
                }
                if role == Self.webAreaRole,
                   let selectedText = extractSelectedText(from: current.element) {
                    return SelectionAXElementState(
                        role: Self.webAreaRole,
                        subrole: subrole,
                        selectedText: selectedText,
                        isSelectedTextSettable: false,
                        isEditable: false
                    )
                }
                if role == (kAXTextAreaRole as String),
                   let selectedText = extractSelectedText(from: current.element) {
                    let settable = bridge.isAttributeSettable(kAXSelectedTextAttribute as String, of: current.element)
                    return SelectionAXElementState(
                        role: kAXTextAreaRole as String,
                        subrole: subrole,
                        selectedText: selectedText,
                        isSelectedTextSettable: settable,
                        isEditable: true
                    )
                }
                if let role, current.depth > 0,
                   Self.skippedContainerRoles.contains(role) || Self.skippedLeafRoles.contains(role) {
                    continue
                }
                if current.depth < Self.maxWindowTraversalDepth,
                   let children = bridge.elementArrayAttribute(kAXChildrenAttribute as String, of: current.element) {
                    for child in children {
                        queue.append((child, current.depth + 1))
                    }
                }
            }
        }
        return nil
    }

    private func extractSelectedText(from element: SelectionAXNode) -> String? {
        if let direct = bridge.stringAttribute(kAXSelectedTextAttribute as String, of: element),
           SelectionContextBridge.hasVisibleSelectionText(direct) {
            return direct
        }
        if let markerText = bridge.parameterizedStringAttribute(
            Self.stringForTextMarkerRangeAttribute,
            parameterAttribute: Self.selectedTextMarkerRangeAttribute,
            of: element
        ),
           SelectionContextBridge.hasVisibleSelectionText(markerText) {
            return markerText
        }
        if let rangedText = bridge.parameterizedStringAttribute(
            kAXStringForRangeParameterizedAttribute as String,
            parameterAttribute: kAXSelectedTextRangeAttribute as String,
            of: element
        ),
           SelectionContextBridge.hasVisibleSelectionText(rangedText) {
            return rangedText
        }
        return nil
    }

    private func wakeManualAccessibilityIfNeeded(pid: pid_t, app: SelectionAXNode) -> Bool {
        let alreadyWoken = activatedManualAXPIDs.withLock { $0.contains(pid) }
        guard !alreadyWoken else { return false }
        let setManual = bridge.setBoolAttribute(Self.manualAccessibilityAttribute, value: true, on: app)
        let setEnhanced = bridge.setBoolAttribute(Self.enhancedUserInterfaceAttribute, value: true, on: app)
        guard setManual || setEnhanced else {
            return false
        }
        activatedManualAXPIDs.withLock { tracked in
            if tracked.count >= Self.maxManualAXTrackedPIDs, let first = tracked.first {
                tracked.remove(first)
            }
            tracked.insert(pid)
        }
        if manualAXWakeDelayMicroseconds > 0 && !Thread.isMainThread {
            usleep(manualAXWakeDelayMicroseconds)
        }
        return true
    }

    private func focusedElement(in app: SelectionAXNode, pid: pid_t) -> SelectionAXNode? {
        if let direct = bridge.elementAttribute(kAXFocusedUIElementAttribute as String, of: app) {
            return direct
        }
        return bridge.systemFocusedElement(for: pid)
    }
}

/// Captures active selection, Finder file selection, or fresh non-sensitive clipboard text on demand,
/// and resolves command payloads against the captured context.
@MainActor
final class SelectionContextBridge {
    private struct PasteboardFreshnessState {
        var baselineChangeCount: Int
        var lastFreshChange: (changeCount: Int, changedAt: Date)?
        var suppressedChangeCount: Int?
    }

    nonisolated static let maximumTextBytes = LumenCommandCatalog.maximumQuestionBytes
    nonisolated static let maximumSelectedFiles = 32
    nonisolated static let finderBundleID = "com.apple.finder"
    nonisolated static let defaultClipboardFreshnessTTL: TimeInterval = 60
    private static let maxTrackedPasteboards = 16

    static let excludedPasteboardTypes: Set<NSPasteboard.PasteboardType> =
        ClipboardManager.sensitiveClipboardTypes.union([ClipboardManager.internalType])

    nonisolated private static let secureTextFieldRole = "AXSecureTextField"
    nonisolated private static let secureTextFieldSubrole = kAXSecureTextFieldSubrole as String
    nonisolated private static let webAreaRole = "AXWebArea"
    nonisolated private static let editableRoles: Set<String> = [
        kAXTextAreaRole as String,
        kAXTextFieldRole as String,
        kAXComboBoxRole as String,
    ]

    private let axAdapter: SelectionAXAdapter
    private let clipboardFreshnessTTL: TimeInterval
    private let now: () -> Date
    private var freshnessStates: [ObjectIdentifier: PasteboardFreshnessState] = [:]
    private var monitoredPasteboard: NSPasteboard?
    private var monitorTimer: Timer?
    private var monitorInterval: TimeInterval = 0.75
    private var monitorTolerance: TimeInterval = 0.25
    private var externalTimerActive = false
    private var sessionObservers: [AnyCancellable] = []
    private var sessionActive = true
    private var sessionCenter: NotificationCenter?
    private var isConsoleSessionActive: () -> Bool = ClipboardManager.isOnConsole

    init(
        axAdapter: SelectionAXAdapter = NativeSelectionAXAdapter(),
        clipboardFreshnessTTL: TimeInterval = SelectionContextBridge.defaultClipboardFreshnessTTL,
        now: @escaping () -> Date = Date.init
    ) {
        self.axAdapter = axAdapter
        self.clipboardFreshnessTTL = max(0, clipboardFreshnessTTL)
        self.now = now
    }

    deinit {
        monitorTimer?.invalidate()
    }

    func startMonitoringClipboard(
        pasteboard: NSPasteboard = .general,
        sessionCenter: NotificationCenter = NSWorkspace.shared.notificationCenter,
        isConsoleSessionActive: @escaping () -> Bool = ClipboardManager.isOnConsole
    ) {
        stopMonitoringClipboard()
        self.monitoredPasteboard = pasteboard
        self.sessionCenter = sessionCenter
        self.isConsoleSessionActive = isConsoleSessionActive
        // Pre-existing clipboard contents before Lumen starts are treated as stale.
        primeClipboardBaseline(for: pasteboard)
        sessionObservers = [
            observeSession(NSWorkspace.sessionDidResignActiveNotification, active: false, in: sessionCenter),
            observeSession(NSWorkspace.sessionDidBecomeActiveNotification, active: true, in: sessionCenter),
        ]
        sessionActive = isConsoleSessionActive()
        configureMonitorTimer()
    }

    func stopMonitoringClipboard() {
        monitorTimer?.invalidate()
        monitorTimer = nil
        sessionObservers.removeAll()
        monitoredPasteboard = nil
        sessionCenter = nil
    }

    func primeClipboardBaseline(for pasteboard: NSPasteboard = .general) {
        let key = ObjectIdentifier(pasteboard)
        if freshnessStates[key] == nil, freshnessStates.count >= Self.maxTrackedPasteboards,
           let oldest = freshnessStates.keys.first {
            freshnessStates.removeValue(forKey: oldest)
        }
        freshnessStates[key] = PasteboardFreshnessState(
            baselineChangeCount: pasteboard.changeCount,
            lastFreshChange: nil,
            suppressedChangeCount: nil
        )
    }

    func setExternalPollingActive(_ active: Bool) {
        guard externalTimerActive != active else { return }
        externalTimerActive = active
        configureMonitorTimer()
    }

    func updatePollingCadence(interval: TimeInterval, tolerance: TimeInterval) {
        let clampedInterval = max(0.25, interval)
        let clampedTolerance = max(0.05, tolerance)
        guard monitorInterval != clampedInterval || monitorTolerance != clampedTolerance else { return }
        monitorInterval = clampedInterval
        monitorTolerance = clampedTolerance
        if monitorTimer != nil {
            configureMonitorTimer()
        }
    }

    func observePasteboardChange(pasteboard: NSPasteboard = .general) {
        let key = ObjectIdentifier(pasteboard)
        let count = pasteboard.changeCount

        // Short-circuit BEFORE querying pasteboard.types (which performs synchronous XPC to pboard).
        if let existing = freshnessStates[key], count == existing.baselineChangeCount {
            return
        }

        let types = pasteboard.types
        let isEligibleTypes = types.map { Self.excludedPasteboardTypes.isDisjoint(with: $0) && $0.contains(.string) } ?? false

        if var existing = freshnessStates[key] {
            existing.baselineChangeCount = count
            existing.lastFreshChange = isEligibleTypes ? (changeCount: count, changedAt: now()) : nil
            if existing.suppressedChangeCount != count {
                existing.suppressedChangeCount = nil
            }
            freshnessStates[key] = existing
            return
        }

        if freshnessStates.count >= Self.maxTrackedPasteboards, let oldest = freshnessStates.keys.first {
            freshnessStates.removeValue(forKey: oldest)
        }
        freshnessStates[key] = PasteboardFreshnessState(
            baselineChangeCount: count,
            lastFreshChange: isEligibleTypes ? (changeCount: count, changedAt: now()) : nil,
            suppressedChangeCount: nil
        )
    }

    func markClipboardContextHandled(for context: CapturedContext?, pasteboard: NSPasteboard = .general) {
        guard case .clipboardText? = context else { return }
        observePasteboardChange(pasteboard: pasteboard)
        let key = ObjectIdentifier(pasteboard)
        let count = pasteboard.changeCount
        var state = freshnessStates[key] ?? PasteboardFreshnessState(
            baselineChangeCount: count,
            lastFreshChange: nil,
            suppressedChangeCount: nil
        )
        state.suppressedChangeCount = count
        if state.lastFreshChange?.changeCount == count {
            state.lastFreshChange = nil
        }
        freshnessStates[key] = state
    }

    private func observeSession(_ name: Notification.Name, active: Bool, in center: NotificationCenter) -> AnyCancellable {
        let observer = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.sessionActive = active
                if active, let pasteboard = self.monitoredPasteboard {
                    self.primeClipboardBaseline(for: pasteboard)
                }
                self.configureMonitorTimer()
            }
        }
        return AnyCancellable {
            center.removeObserver(observer)
        }
    }

    private func configureMonitorTimer() {
        monitorTimer?.invalidate()
        monitorTimer = nil
        guard !externalTimerActive, sessionActive, monitoredPasteboard != nil, !sessionObservers.isEmpty else { return }
        let timer = Timer(timeInterval: monitorInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let pasteboard = self.monitoredPasteboard else { return }
                self.observePasteboardChange(pasteboard: pasteboard)
            }
        }
        timer.tolerance = monitorTolerance
        RunLoop.main.add(timer, forMode: .common)
        monitorTimer = timer
    }

    /// Off-main-thread Accessibility capture for non-blocking background probing and on-demand Electron deep wake.
    nonisolated func captureAccessibility(
        pid: pid_t?,
        bundleIdentifier: String?,
        appName: String?,
        allowDeepWake: Bool
    ) -> AccessibilityCaptureOutcome {
        guard let pid, pid > 0, axAdapter.isTrusted() else {
            return .none
        }
        if let focused = axAdapter.focusedElementState(in: pid, allowDeepWake: allowDeepWake) {
            if focused.role == Self.secureTextFieldRole || focused.subrole == Self.secureTextFieldSubrole {
                return .secureField
            }
            if let rawSelected = focused.selectedText,
               let bounded = Self.boundedNonEmptyText(rawSelected, maxBytes: Self.maximumTextBytes) {
                return .captured(.selectedText(
                    text: bounded,
                    appName: appName,
                    canReplace: Self.canReplace(focused)
                ))
            }
        }

        if bundleIdentifier == Self.finderBundleID {
            let urls = axAdapter.selectedFileURLs(in: pid, limit: Self.maximumSelectedFiles)
            var paths: [String] = []
            var seen = Set<String>()
            for url in urls {
                guard let path = Self.localFilePath(from: url), seen.insert(path).inserted else { continue }
                paths.append(path)
                if paths.count >= Self.maximumSelectedFiles { break }
            }
            if !paths.isEmpty {
                return .captured(.selectedFiles(paths: paths, appName: appName))
            }
        }
        return .none
    }

    /// Single-shot on-demand capture in strict priority order:
    /// 1) Focused selected text (hard-aborting without clipboard fallback on secure fields)
    /// 2) Selected Finder file URLs (local `file://` paths only, never materializing or reading bytes)
    /// 3) Fresh, non-sensitive, non-consumed plain-text clipboard fallback
    func capture(
        frontmostApp: NSRunningApplication?,
        pasteboard: NSPasteboard = .general,
        allowDeepWake: Bool = true
    ) -> CapturedContext? {
        capture(
            pid: frontmostApp.flatMap { $0.processIdentifier > 0 ? $0.processIdentifier : nil },
            bundleIdentifier: frontmostApp?.bundleIdentifier,
            appName: frontmostApp?.localizedName,
            pasteboard: pasteboard,
            allowDeepWake: allowDeepWake
        )
    }

    /// Testable entry point allowing deterministic mock testing for arbitrary bundle IDs and PIDs.
    func capture(
        pid: pid_t?,
        bundleIdentifier: String?,
        appName: String?,
        pasteboard: NSPasteboard = .general,
        allowDeepWake: Bool = true
    ) -> CapturedContext? {
        switch captureAccessibility(
            pid: pid,
            bundleIdentifier: bundleIdentifier,
            appName: appName,
            allowDeepWake: allowDeepWake
        ) {
        case .secureField:
            return nil
        case .captured(let context):
            return context
        case .none:
            return captureClipboardText(from: pasteboard)
        }
    }

    func captureClipboardFallback(from pasteboard: NSPasteboard = .general) -> CapturedContext? {
        captureClipboardText(from: pasteboard)
    }

    private func captureClipboardText(from pasteboard: NSPasteboard) -> CapturedContext? {
        observePasteboardChange(pasteboard: pasteboard)
        let key = ObjectIdentifier(pasteboard)
        let count = pasteboard.changeCount
        guard let state = freshnessStates[key],
              let fresh = state.lastFreshChange,
              fresh.changeCount == count,
              state.suppressedChangeCount != count,
              now().timeIntervalSince(fresh.changedAt) <= clipboardFreshnessTTL,
              let types = pasteboard.types,
              Self.excludedPasteboardTypes.isDisjoint(with: types),
              types.contains(.string),
              pasteboard.changeCount == count,
              let rawText = pasteboard.string(forType: .string),
              pasteboard.changeCount == count,
              let bounded = Self.boundedNonEmptyText(rawText, maxBytes: Self.maximumTextBytes) else {
            return nil
        }
        return .clipboardText(text: bounded)
    }

    // MARK: - Command Pass-Through Helpers

    static func resolvedTranslation(_ command: TranslationCommand, with context: CapturedContext?) -> TranslationCommand {
        guard command.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let rawPayload = context?.textPayload,
              let payload = boundedNonEmptyText(rawPayload, maxBytes: LumenCommandCatalog.maximumQuestionBytes) else {
            return command
        }
        // `TranslationCommand.parse` sets `source == .automatic` iff a target language was explicitly requested.
        let hasExplicitTarget = command.source == .automatic
        let hasHan = payload.unicodeScalars.contains { $0.properties.isIdeographic }
        let source: TranslationLanguage = hasExplicitTarget ? .automatic : (hasHan ? .simplifiedChinese : .english)
        let target: TranslationLanguage = hasExplicitTarget ? command.target : (hasHan ? .english : .simplifiedChinese)
        return TranslationCommand(
            raw: command.raw,
            text: payload,
            source: source,
            target: target,
            unsupportedLanguage: command.unsupportedLanguage
        )
    }

    static func resolvedQuestion(rawPayload: String, with context: CapturedContext?) -> String? {
        let trimmedRaw = rawPayload.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let contextPayload = context?.textPayload,
              let payload = boundedNonEmptyText(contextPayload, maxBytes: LumenCommandCatalog.maximumQuestionBytes) else {
            return trimmedRaw.isEmpty ? nil : rawPayload
        }
        if trimmedRaw.isEmpty {
            return payload
        }
        let open = "\(trimmedRaw)\n\n\"\"\"\n"
        let close = "\n\"\"\""
        let overheadBytes = open.utf8.count + close.utf8.count
        if overheadBytes < LumenCommandCatalog.maximumQuestionBytes {
            let budget = LumenCommandCatalog.maximumQuestionBytes - overheadBytes
            let fittedPayload = truncateUTF8(payload, maxBytes: budget)
            return truncateUTF8(open + fittedPayload + close, maxBytes: LumenCommandCatalog.maximumQuestionBytes)
        }
        return truncateUTF8(open + payload + close, maxBytes: LumenCommandCatalog.maximumQuestionBytes)
    }

    static func resolvedWebPayload(_ payload: String, with context: CapturedContext?) -> String? {
        if !payload.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return payload
        }
        guard let contextPayload = context?.textPayload else { return nil }
        let singleLine = contextPayload
            .split(omittingEmptySubsequences: true, whereSeparator: \.isWhitespace)
            .joined(separator: " ")
        guard !singleLine.isEmpty else { return nil }
        let bounded = truncateUTF8(singleLine, maxBytes: LumenCommandCatalog.maximumURLArgumentBytes)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return bounded.isEmpty ? nil : bounded
    }

    static func defaultExecutableArgument(for context: CapturedContext?) -> String? {
        guard let context else { return nil }
        switch context {
        case .selectedFiles(let paths, _):
            return paths.isEmpty ? nil : paths.joined(separator: "\n")
        case .selectedText(let text, _, _), .clipboardText(let text):
            return text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : text
        }
    }

    // MARK: - Internal Helpers

    nonisolated static func truncateUTF8(_ text: String, maxBytes: Int) -> String {
        guard maxBytes > 0 else { return "" }
        var byteCount = 0
        for index in text.unicodeScalars.indices {
            let scalarBytes = text.unicodeScalars[index].utf8.count
            if byteCount + scalarBytes > maxBytes {
                return String(text.unicodeScalars[..<index])
            }
            byteCount += scalarBytes
        }
        return text
    }

    /// Rejects whitespace-only text as well as invisible AX/WebKit placeholders such as
    /// `U+FFFC` (Object Replacement Character), zero-width format scalars (`Cf`), and control codes (`Cc`).
    nonisolated static func isInvisibleOrControlScalar(_ scalar: UnicodeScalar) -> Bool {
        if scalar == "\u{FFFC}" || scalar == "\u{034F}" || scalar == "\u{FEFF}" {
            return true
        }
        if scalar.properties.isWhitespace {
            return true
        }
        switch scalar.properties.generalCategory {
        case .control, .format, .spaceSeparator, .lineSeparator, .paragraphSeparator, .surrogate, .unassigned:
            return true
        default:
            return false
        }
    }

    nonisolated static func hasVisibleSelectionText(_ text: String) -> Bool {
        text.unicodeScalars.contains { !isInvisibleOrControlScalar($0) }
    }

    nonisolated private static func boundedNonEmptyText(_ text: String, maxBytes: Int) -> String? {
        guard hasVisibleSelectionText(text) else { return nil }
        let truncated = truncateUTF8(text, maxBytes: maxBytes)
        guard hasVisibleSelectionText(truncated) else { return nil }
        return truncated
    }

    nonisolated private static func canReplace(_ state: SelectionAXElementState) -> Bool {
        if state.isSelectedTextSettable { return true }
        guard let role = state.role else { return false }
        if editableRoles.contains(role) { return true }
        return role == webAreaRole && state.isEditable
    }

    nonisolated private static func localFilePath(from url: URL) -> String? {
        guard url.isFileURL,
              url.host == nil || url.host == "" || url.host == "localhost" else {
            return nil
        }
        let rawPath = url.path
        guard !rawPath.split(separator: "/").contains(where: { $0 == "." || $0 == ".." }) else {
            return nil
        }
        let path = url.standardized.path
        guard path.hasPrefix("/"), !path.utf8.contains(0) else { return nil }
        return path
    }
}
