import AppKit
import SwiftUI

enum ClipboardFeedbackAction: Equatable, Sendable {
    case copied
    case pasted

    var symbolName: String {
        switch self {
        case .copied:
            return "checkmark.circle.fill"
        case .pasted:
            return "doc.on.clipboard.fill"
        }
    }

    var soundName: NSSound.Name {
        switch self {
        case .copied:
            return NSSound.Name("Pop")
        case .pasted:
            return NSSound.Name("Tink")
        }
    }

    func statusText(chinese: Bool) -> String {
        switch self {
        case .copied:
            return L10n.pick("已复制", "Copied", chinese: chinese)
        case .pasted:
            return L10n.pick("已粘贴", "Pasted", chinese: chinese)
        }
    }
}

struct ClipboardFeedbackDebounce: Equatable, Sendable {
    let window: TimeInterval
    private var lastAction: ClipboardFeedbackAction?
    private var lastKey: String?
    private var lastEmitTime: TimeInterval?

    init(window: TimeInterval = 0.4) {
        self.window = max(0, window)
    }

    mutating func shouldEmit(
        action: ClipboardFeedbackAction,
        key: String,
        now: TimeInterval = ProcessInfo.processInfo.systemUptime
    ) -> Bool {
        if let lastEmitTime,
           lastAction == action,
           lastKey == key,
           now >= lastEmitTime,
           now - lastEmitTime < window {
            return false
        }
        lastAction = action
        lastKey = key
        lastEmitTime = now
        return true
    }
}

private final class ClipboardFeedbackPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

private struct ClipboardFeedbackBadgeView: View {
    let symbolName: String
    let statusText: String

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: symbolName)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(LumenTheme.amber)
                .accessibilityHidden(true)
            Text(verbatim: statusText)
                .font(.system(size: 12.5, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
                .lineLimit(1)
                .fixedSize()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background {
            if NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency {
                Capsule(style: .continuous)
                    .fill(LumenTheme.cardBackground)
            } else {
                Capsule(style: .continuous)
                    .fill(.ultraThinMaterial)
                    .background(Capsule(style: .continuous).fill(LumenTheme.cardBackground.opacity(0.78)))
            }
        }
        .overlay(
            Capsule(style: .continuous)
                .strokeBorder(LumenTheme.cardBorder, lineWidth: 1)
        )
        .fixedSize()
        .accessibilityElement(children: .combine)
        .accessibilityLabel(statusText)
    }
}

@MainActor
final class ClipboardFeedbackController {
    nonisolated static let defaultDebounceWindow: TimeInterval = 0.4
    nonisolated static let defaultHUDDuration: TimeInterval = 1.2
    nonisolated static let screenCornerInset: CGFloat = 20

    let suppressSystemEffects: Bool
    private var debouncer: ClipboardFeedbackDebounce
    private let hudDuration: TimeInterval

    private(set) var emittedCount: Int = 0
    private(set) var lastAction: ClipboardFeedbackAction?
    private(set) var lastStatusText: String?

    private var panel: ClipboardFeedbackPanel?
    private var hostingView: NSHostingView<ClipboardFeedbackBadgeView>?
    private var hideWorkItem: DispatchWorkItem?
    private var hudGeneration: UInt64 = 0

    var hasCreatedPanel: Bool { panel != nil }

    init(
        suppressSystemEffects: Bool = false,
        debounceWindow: TimeInterval = ClipboardFeedbackController.defaultDebounceWindow,
        hudDuration: TimeInterval = ClipboardFeedbackController.defaultHUDDuration
    ) {
        self.suppressSystemEffects = suppressSystemEffects
        self.debouncer = ClipboardFeedbackDebounce(window: debounceWindow)
        self.hudDuration = max(0.1, hudDuration)
    }

    @discardableResult
    func trigger(
        _ action: ClipboardFeedbackAction,
        key: String,
        soundEnabled: Bool = true,
        hudEnabled: Bool = true,
        chinese: Bool = false,
        customStatusText: String? = nil,
        customSymbolName: String? = nil,
        now: TimeInterval = ProcessInfo.processInfo.systemUptime
    ) -> Bool {
        guard soundEnabled || hudEnabled else { return false }
        guard debouncer.shouldEmit(action: action, key: key, now: now) else { return false }

        let statusText = customStatusText ?? action.statusText(chinese: chinese)
        let symbolName = customSymbolName ?? action.symbolName
        emittedCount += 1
        lastAction = action
        lastStatusText = statusText

        guard !suppressSystemEffects else { return true }

        if soundEnabled {
            playSound(for: action)
        }
        if hudEnabled {
            showHUD(symbolName: symbolName, statusText: statusText)
        }
        return true
    }

    func dismissHUDImmediately() {
        hudGeneration &+= 1
        hideWorkItem?.cancel()
        hideWorkItem = nil
        panel?.orderOut(nil)
        panel?.alphaValue = 1
    }

    static func resolvedVisibleFrame(
        mouseLocation: CGPoint,
        screenFrames: [(frame: CGRect, visibleFrame: CGRect)],
        fallbackVisibleFrame: CGRect?
    ) -> CGRect? {
        if let match = screenFrames.first(where: { NSMouseInRect(mouseLocation, $0.frame, false) })
            ?? screenFrames.first(where: { $0.frame.insetBy(dx: -1, dy: -1).contains(mouseLocation) }) {
            return match.visibleFrame
        }
        return fallbackVisibleFrame ?? screenFrames.first?.visibleFrame
    }

    static func bottomRightFrame(
        for panelSize: CGSize,
        in visibleFrame: CGRect,
        inset: CGFloat = screenCornerInset
    ) -> CGRect {
        let x = max(visibleFrame.minX, round(visibleFrame.maxX - panelSize.width - inset))
        let y = max(visibleFrame.minY, round(visibleFrame.minY + inset))
        return CGRect(origin: CGPoint(x: x, y: y), size: panelSize)
    }

    private func playSound(for action: ClipboardFeedbackAction) {
        guard let sound = NSSound(named: action.soundName) else { return }
        if sound.isPlaying {
            sound.stop()
        }
        _ = sound.play()
    }

    private func ensurePanel(badge: ClipboardFeedbackBadgeView) -> (ClipboardFeedbackPanel, NSHostingView<ClipboardFeedbackBadgeView>) {
        if let panel, let hostingView {
            hostingView.rootView = badge
            return (panel, hostingView)
        }
        let host = NSHostingView(rootView: badge)
        let panel = ClipboardFeedbackPanel(
            contentRect: NSRect(x: 0, y: 0, width: 120, height: 36),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = true
        panel.level = .statusBar
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.animationBehavior = .none
        panel.contentView = host
        self.panel = panel
        self.hostingView = host
        return (panel, host)
    }

    private func showHUD(symbolName: String, statusText: String) {
        let screens = NSScreen.screens.map { (frame: $0.frame, visibleFrame: $0.visibleFrame) }
        let fallback = (NSScreen.main ?? NSScreen.screens.first)?.visibleFrame
        guard let visibleFrame = Self.resolvedVisibleFrame(
            mouseLocation: NSEvent.mouseLocation,
            screenFrames: screens,
            fallbackVisibleFrame: fallback
        ) else { return }

        hudGeneration &+= 1
        let generation = hudGeneration
        hideWorkItem?.cancel()
        hideWorkItem = nil

        let badge = ClipboardFeedbackBadgeView(symbolName: symbolName, statusText: statusText)
        let (panel, host) = ensurePanel(badge: badge)
        panel.appearance = NSApp.appearance
        host.layoutSubtreeIfNeeded()
        let fitting = host.fittingSize
        let size = CGSize(
            width: max(84, ceil(fitting.width)),
            height: max(32, ceil(fitting.height))
        )
        let targetFrame = Self.bottomRightFrame(for: size, in: visibleFrame)
        panel.alphaValue = 1
        panel.setFrame(targetFrame, display: true)
        panel.orderFrontRegardless()

        let work = DispatchWorkItem { [weak self] in
            guard let self, self.hudGeneration == generation, let panel = self.panel else { return }
            self.hideWorkItem = nil
            if LumenMotion.prefersReducedMotion {
                panel.orderOut(nil)
                panel.alphaValue = 1
                return
            }
            NSAnimationContext.runAnimationGroup({ context in
                context.duration = 0.18
                context.timingFunction = CAMediaTimingFunction(name: .easeOut)
                panel.animator().alphaValue = 0
            }, completionHandler: { [weak self] in
                Task { @MainActor [weak self] in
                    guard let self, self.hudGeneration == generation else { return }
                    self.panel?.orderOut(nil)
                    self.panel?.alphaValue = 1
                }
            })
        }
        hideWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + hudDuration, execute: work)
    }
}
