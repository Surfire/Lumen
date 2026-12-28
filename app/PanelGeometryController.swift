import AppKit
import QuartzCore

/// Cohesive controller for SearchPanel positioning, per-screen persistence,
/// screen clamping, and instant presentation/resize transitions.
@MainActor
final class PanelGeometryController {
    private static let savedPanelTopLeftByScreenKey = "searchPanel.savedTopLeftByScreen"

    private let defaults: UserDefaults?
    private var ephemeralSavedPanelTopLeftByScreen: [String: [String: Double]] = [:]
    private var pendingPanelPositionSave: DispatchWorkItem?
    private(set) var isPositioningProgrammatically = false
    private(set) var activeDisplayIsPortrait = false

    init(defaults: UserDefaults?) {
        self.defaults = defaults
    }

    static func screenStorageKey(for screen: NSScreen) -> String {
        if let displayNumber = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber {
            return "display:\(displayNumber.uint32Value)"
        }
        let v = screen.visibleFrame
        return "frame:\(Int(v.origin.x.rounded()))x\(Int(v.origin.y.rounded()))_\(Int(v.width.rounded()))x\(Int(v.height.rounded()))"
    }

    static func screenVisibleFrame(
        forPanelFrame panelFrame: NSRect,
        screens: [(frame: NSRect, visibleFrame: NSRect)]
    ) -> NSRect? {
        let center = NSPoint(x: panelFrame.midX, y: panelFrame.midY)
        return screens.first(where: { $0.frame.contains(center) })?.visibleFrame
    }

    static func clampedSearchPanelFrame(_ proposedFrame: NSRect, visibleFrame: NSRect) -> NSRect {
        var frame = proposedFrame
        let originalCenterX = frame.midX
        let originalTopY = frame.maxY
        if visibleFrame.width > 0 {
            let maxWidth = max(min(visibleFrame.width, 320), floor(visibleFrame.width * 0.92))
            if frame.size.width > maxWidth {
                frame.size.width = maxWidth
                frame.origin.x = originalCenterX - frame.size.width / 2
            }
        }
        if visibleFrame.height > 0 {
            let maxHeight = max(min(visibleFrame.height, 120), floor(visibleFrame.height * 0.85))
            if frame.size.height > maxHeight {
                frame.size.height = maxHeight
                frame.origin.y = originalTopY - frame.size.height
            }
        }
        frame.origin.x = min(max(frame.origin.x, visibleFrame.minX), max(visibleFrame.minX, visibleFrame.maxX - frame.width))
        if frame.minY < visibleFrame.minY { frame.origin.y = visibleFrame.minY }
        if frame.maxY > visibleFrame.maxY { frame.origin.y = visibleFrame.maxY - frame.height }
        return frame
    }

    func screen(for panel: NSWindow) -> NSScreen? {
        let center = NSPoint(x: panel.frame.midX, y: panel.frame.midY)
        return NSScreen.screens.first(where: { $0.frame.contains(center) })
            ?? panel.screen
            ?? NSScreen.screens.first(where: { $0.frame.contains(NSEvent.mouseLocation) })
            ?? NSScreen.main
    }

    func saveTopLeft(_ point: NSPoint, forScreenKey key: String) {
        guard point.x.isFinite, point.y.isFinite, !key.isEmpty else { return }
        let entry: [String: Double] = ["x": Double(point.x), "y": Double(point.y)]
        if let store = defaults {
            var map = (store.dictionary(forKey: Self.savedPanelTopLeftByScreenKey) as? [String: [String: Double]]) ?? [:]
            map[key] = entry
            store.set(map, forKey: Self.savedPanelTopLeftByScreenKey)
        } else {
            ephemeralSavedPanelTopLeftByScreen[key] = entry
        }
    }

    func savedTopLeft(forScreenKey key: String) -> NSPoint? {
        guard !key.isEmpty else { return nil }
        let map: [String: [String: Double]]?
        if let store = defaults {
            map = store.dictionary(forKey: Self.savedPanelTopLeftByScreenKey) as? [String: [String: Double]]
        } else {
            map = ephemeralSavedPanelTopLeftByScreen
        }
        guard let dict = map?[key],
              let x = dict["x"],
              let y = dict["y"],
              x.isFinite, y.isFinite else { return nil }
        return NSPoint(x: x, y: y)
    }

    func resetTopLeft(forScreenKey key: String) {
        guard !key.isEmpty else { return }
        cancelPendingPositionSave()
        if let store = defaults {
            var map = (store.dictionary(forKey: Self.savedPanelTopLeftByScreenKey) as? [String: [String: Double]]) ?? [:]
            map.removeValue(forKey: key)
            if map.isEmpty {
                store.removeObject(forKey: Self.savedPanelTopLeftByScreenKey)
            } else {
                store.set(map, forKey: Self.savedPanelTopLeftByScreenKey)
            }
        } else {
            ephemeralSavedPanelTopLeftByScreen.removeValue(forKey: key)
        }
    }

    func cancelPendingPositionSave() {
        pendingPanelPositionSave?.cancel()
        pendingPanelPositionSave = nil
    }

    func schedulePositionSave(for panel: NSWindow, isPresented: @escaping () -> Bool) {
        pendingPanelPositionSave?.cancel()
        let item = DispatchWorkItem { [weak self, weak panel] in
            guard let self, let panel else { return }
            self.commitCurrentPosition(of: panel, isPresented: isPresented())
        }
        pendingPanelPositionSave = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: item)
    }

    func commitCurrentPosition(of panel: NSWindow, isPresented: Bool) {
        cancelPendingPositionSave()
        guard isPresented, !isPositioningProgrammatically else { return }
        let center = NSPoint(x: panel.frame.midX, y: panel.frame.midY)
        guard let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) else { return }
        let topLeft = NSPoint(x: panel.frame.minX, y: panel.frame.maxY)
        saveTopLeft(topLeft, forScreenKey: Self.screenStorageKey(for: screen))
    }

    func flushPendingSaveIfNeeded(for panel: NSWindow, isPresented: Bool) {
        if pendingPanelPositionSave != nil {
            commitCurrentPosition(of: panel, isPresented: isPresented)
        }
    }

    func handleWindowDidMove(_ panel: NSWindow, isPresented: Bool, isPresentedCheck: @escaping () -> Bool) {
        guard isPresented, !isPositioningProgrammatically else { return }
        let eventType = panel.currentEvent?.type ?? NSApp.currentEvent?.type
        let isUserDrag = (NSEvent.pressedMouseButtons & 1) != 0
            || eventType == .leftMouseDragged
            || eventType == .leftMouseUp
        guard isUserDrag else { return }
        let center = NSPoint(x: panel.frame.midX, y: panel.frame.midY)
        guard NSScreen.screens.contains(where: { $0.frame.contains(center) }) else { return }
        schedulePositionSave(for: panel, isPresented: isPresentedCheck)
    }

    func positionOnShow(_ panel: NSWindow) {
        let mouse = NSEvent.mouseLocation
        guard let activeScreen = NSScreen.screens.first(where: { $0.frame.contains(mouse) }) ?? NSScreen.main else {
            activeDisplayIsPortrait = false
            return
        }
        let visible = activeScreen.visibleFrame
        activeDisplayIsPortrait = visible.height > visible.width
        let screenKey = Self.screenStorageKey(for: activeScreen)
        if let saved = savedTopLeft(forScreenKey: screenKey) {
            setTopLeftProgrammatically(clampedTopLeft(saved, for: panel, in: visible), on: panel)
        } else {
            setTopLeftProgrammatically(defaultTopLeft(for: panel, in: visible), on: panel)
        }
    }

    func resetPosition(_ panel: NSWindow) {
        guard let screen = screen(for: panel) else { return }
        resetTopLeft(forScreenKey: Self.screenStorageKey(for: screen))
        let visible = screen.visibleFrame
        activeDisplayIsPortrait = visible.height > visible.width
        setTopLeftProgrammatically(defaultTopLeft(for: panel, in: visible), on: panel)
    }

    func setActiveDisplayPortrait(_ portrait: Bool) {
        activeDisplayIsPortrait = portrait
    }

    // MARK: - Instant Presentation & Geometry Choreography

    func present(_ panel: NSWindow, firstShow: Bool, instant: Bool) {
        panel.contentView?.layer?.transform = CATransform3DIdentity
        if panel.alphaValue != 1 { panel.alphaValue = 1 }
        if !instant {
            panel.makeKeyAndOrderFront(nil)
        }
    }

    func dismiss(
        _ panel: NSWindow,
        instant: Bool,
        isStillDismissed: @escaping () -> Bool,
        afterOrderOut: @escaping () -> Void
    ) {
        if panel.isVisible {
            panel.orderOut(nil)
        }
        if panel.alphaValue != 1 { panel.alphaValue = 1 }
        afterOrderOut()
    }

    func applyTargetSize(_ target: CGSize, to panel: NSWindow, instant: Bool) {
        var frame = panel.frame
        let widthDelta = target.width - frame.width
        let heightDelta = target.height - frame.height
        guard widthDelta != 0 || heightDelta != 0 else { return }
        frame.origin.x -= widthDelta / 2
        frame.origin.y -= heightDelta
        frame.size = target
        if let visible = screen(for: panel)?.visibleFrame {
            frame = Self.clampedSearchPanelFrame(frame, visibleFrame: visible)
        }
        guard frame != panel.frame else { return }
        isPositioningProgrammatically = true
        defer { isPositioningProgrammatically = false }
        panel.setFrame(frame, display: panel.isVisible)
    }

    func resetHiddenPanelToCompactSize(_ compactSize: CGSize, on panel: NSWindow) {
        guard !panel.isVisible else { return }
        var frame = panel.frame
        guard frame.size != compactSize else { return }
        frame.origin.x += (frame.width - compactSize.width) / 2
        frame.origin.y += frame.height - compactSize.height
        frame.size = compactSize
        isPositioningProgrammatically = true
        defer { isPositioningProgrammatically = false }
        panel.setFrame(frame, display: false)
    }

    private func defaultTopLeft(for panel: NSWindow, in visible: NSRect) -> NSPoint {
        NSPoint(x: visible.midX - panel.frame.width / 2, y: visible.maxY - visible.height / 3)
    }

    private func clampedTopLeft(_ point: NSPoint, for panel: NSWindow, in visible: NSRect) -> NSPoint {
        let width = min(panel.frame.width, visible.width)
        let height = min(panel.frame.height, visible.height)
        let maxX = max(visible.minX, visible.maxX - width)
        let x = min(max(point.x, visible.minX), maxX)
        let minTopY = visible.minY + height
        let y = min(max(point.y, minTopY), visible.maxY)
        return NSPoint(x: x, y: y)
    }

    private func setTopLeftProgrammatically(_ point: NSPoint, on panel: NSWindow) {
        cancelPendingPositionSave()
        isPositioningProgrammatically = true
        defer { isPositioningProgrammatically = false }
        panel.setFrameTopLeftPoint(point)
    }
}
