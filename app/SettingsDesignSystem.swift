import AppKit
import SwiftUI

// MARK: - Appearance, Motion & Vibrancy Helpers

/// Backward-compatible alias while all surfaces converge onto canonical `LumenTheme`.
typealias SettingsTheme = LumenTheme

/// Native vibrancy sidebar backdrop with automatic Reduce Transparency fallback.
@MainActor
struct LumenSidebarVisualEffect: NSViewRepresentable {
    var material: NSVisualEffectView.Material = .sidebar
    var blendingMode: NSVisualEffectView.BlendingMode = .behindWindow

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.state = .followsWindowActiveState
        apply(to: view)
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {
        apply(to: nsView)
    }

    private func apply(to view: NSVisualEffectView) {
        let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency
        let targetMaterial: NSVisualEffectView.Material = reduced ? .windowBackground : material
        let targetBlending: NSVisualEffectView.BlendingMode = reduced ? .withinWindow : blendingMode
        if view.material != targetMaterial { view.material = targetMaterial }
        if view.blendingMode != targetBlending { view.blendingMode = targetBlending }
    }
}

/// Unified motion tokens strictly gated on macOS Reduce Motion accessibility preference.
enum LumenMotion {
    static var prefersReducedMotion: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }

    static func panelOpen(reduceMotion: Bool = prefersReducedMotion) -> Animation? {
        reduceMotion ? nil : .spring(response: 0.22, dampingFraction: 0.88)
    }

    static func panelResize(reduceMotion: Bool = prefersReducedMotion) -> Animation? {
        reduceMotion ? nil : .spring(response: 0.20, dampingFraction: 0.90)
    }

    static func selectionSpring(reduceMotion: Bool = prefersReducedMotion) -> Animation? {
        reduceMotion ? nil : .spring(response: 0.18, dampingFraction: 0.86)
    }

    static func quickFade(reduceMotion: Bool = prefersReducedMotion) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.14)
    }
}

// MARK: - Editorial Header

struct LumenSettingsHeader: View {
    let kicker: String
    let title: String
    let description: String

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(kicker.uppercased())
                .font(.system(size: 10, weight: .semibold))
                .tracking(1.3)
                .foregroundStyle(LumenTheme.textTertiary)
            Text(title)
                .font(.system(size: 22, weight: .bold))
                .foregroundStyle(LumenTheme.textPrimary)
                .accessibilityAddTraits(.isHeader)
            Text(description)
                .font(.system(size: 12.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .lineSpacing(2)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, 4)
    }
}

// MARK: - Editorial Card

struct LumenSettingsCard<Trailing: View, Content: View>: View {
    @Environment(\.colorSchemeContrast) private var contrast
    let title: String
    let icon: String?
    let helpID: String?
    let trailing: Trailing
    let content: Content

    init(
        title: String,
        icon: String? = nil,
        helpID: String? = nil,
        @ViewBuilder trailing: () -> Trailing,
        @ViewBuilder content: () -> Content
    ) {
        self.title = title
        self.icon = icon
        self.helpID = helpID
        self.trailing = trailing()
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 7) {
                if let icon {
                    Image(systemName: icon)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(LumenTheme.amber)
                        .accessibilityHidden(true)
                }
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .accessibilityAddTraits(.isHeader)
                if let helpID {
                    SettingsHelpButton(helpID: helpID)
                }
                Spacer(minLength: 8)
                trailing
            }
            content
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous)
                .fill(LumenTheme.cardBackground)
        )
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerLG, style: .continuous)
                .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: contrast == .increased ? 1.25 : 1)
                .allowsHitTesting(false)
        )
    }
}

extension LumenSettingsCard where Trailing == EmptyView {
    init(
        title: String,
        icon: String? = nil,
        helpID: String? = nil,
        @ViewBuilder content: () -> Content
    ) {
        self.init(title: title, icon: icon, helpID: helpID, trailing: { EmptyView() }, content: content)
    }
}

// MARK: - Recessed Well

struct LumenSettingsWell<Content: View>: View {
    @Environment(\.colorSchemeContrast) private var contrast
    var padding: CGFloat = 10
    let content: Content

    init(padding: CGFloat = 10, @ViewBuilder content: () -> Content) {
        self.padding = padding
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            content
        }
        .padding(padding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .fill(LumenTheme.wellBackground)
        )
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: contrast == .increased ? 1 : 0.75)
                .allowsHitTesting(false)
        )
    }
}

// MARK: - Row, Metric Tile, Pill & Hairline

struct LumenSettingsRow: View {
    let label: String
    let value: String
    var statusColor: Color? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label)
                .font(.system(size: 13))
                .foregroundStyle(LumenTheme.textPrimary)
            Spacer(minLength: 8)
            Text(value)
                .font(.system(size: 13, weight: .medium).monospacedDigit())
                .foregroundStyle(statusColor ?? LumenTheme.textSecondary)
                .multilineTextAlignment(.trailing)
        }
        .padding(.vertical, 3)
    }
}

struct LumenSettingsMetricTile: View {
    @Environment(\.colorSchemeContrast) private var contrast
    let label: String
    let value: String
    var subtitle: String? = nil
    var accent: Color = LumenTheme.amber

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 5) {
                Circle()
                    .fill(accent)
                    .frame(width: 6, height: 6)
                    .accessibilityHidden(true)
                Text(label)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(LumenTheme.textTertiary)
                    .lineLimit(1)
            }
            Text(value)
                .font(.system(size: 20, weight: .bold).monospacedDigit())
                .foregroundStyle(LumenTheme.textPrimary)
                .lineLimit(1)
            if let subtitle, !subtitle.isEmpty {
                Text(subtitle)
                    .font(.system(size: 11))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .fill(LumenTheme.wellBackground)
        )
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: contrast == .increased ? 1 : 0.75)
                .allowsHitTesting(false)
        )
    }
}

struct LumenStatusPill: View {
    let text: String
    let color: Color

    var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(color)
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)
            Text(text)
                .font(.system(size: 11, weight: .semibold))
                .lineLimit(1)
        }
        .foregroundStyle(color)
        .padding(.horizontal, 9)
        .padding(.vertical, 3.5)
        .background(Capsule().fill(color.opacity(0.13)))
    }
}

struct LumenSettingsHairline: View {
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        Rectangle()
            .fill(LumenTheme.hairline(contrast: contrast))
            .frame(height: 1)
            .accessibilityHidden(true)
    }
}

/// Non-interactive AppKit view anchor that exposes a SwiftUI control's live window frame via `NSView.identifier`
/// without intercepting mouse events or altering layout.
struct SettingsControlAnchor: NSViewRepresentable {
    let identifier: String

    final class PassthroughView: NSView {
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }

    func makeNSView(context: Context) -> PassthroughView {
        let view = PassthroughView()
        view.identifier = NSUserInterfaceItemIdentifier(identifier)
        return view
    }

    func updateNSView(_ nsView: PassthroughView, context: Context) {
        if nsView.identifier?.rawValue != identifier {
            nsView.identifier = NSUserInterfaceItemIdentifier(identifier)
        }
    }
}

// MARK: - Editorial Controls & Modifiers

struct LumenPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(Color.white)
            .padding(.horizontal, 14)
            .padding(.vertical, 6.5)
            .background(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .fill(LumenTheme.primaryCtaFill.opacity(isEnabled ? (configuration.isPressed ? 0.82 : 1.0) : 0.42))
            )
            .contentShape(Rectangle())
    }
}

struct LumenSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorSchemeContrast) private var contrast

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(LumenTheme.textPrimary.opacity(isEnabled ? 1.0 : 0.45))
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .fill(LumenTheme.wellBackground.opacity(configuration.isPressed ? 0.72 : 1.0))
            )
            .overlay(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .strokeBorder(LumenTheme.wellBorder(contrast: contrast), lineWidth: contrast == .increased ? 1 : 0.75)
                    .allowsHitTesting(false)
            )
            .contentShape(Rectangle())
    }
}

struct LumenDestructiveButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorSchemeContrast) private var contrast

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(LumenTheme.red.opacity(isEnabled ? 1.0 : 0.45))
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .fill(LumenTheme.red.opacity(configuration.isPressed ? 0.22 : 0.12))
            )
            .overlay(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .strokeBorder(
                        LumenTheme.red.opacity(contrast == .increased ? 0.55 : 0.28),
                        lineWidth: contrast == .increased ? 1 : 0.75
                    )
                    .allowsHitTesting(false)
            )
            .contentShape(Rectangle())
    }
}

/// Accessible warm-amber focus ring for `.plain` inputs and custom keyboard-focusable controls.
struct LumenFocusRingModifier: ViewModifier {
    let isFocused: Bool
    var cornerRadius: CGFloat = LumenTheme.cornerMD
    @Environment(\.colorSchemeContrast) private var contrast

    func body(content: Content) -> some View {
        content
            .overlay {
                if isFocused {
                    RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                        .strokeBorder(
                            LumenTheme.amber.opacity(contrast == .increased ? 0.95 : 0.72),
                            lineWidth: contrast == .increased ? 2 : 1.5
                        )
                        .allowsHitTesting(false)
                }
            }
    }
}

struct LumenWellFieldModifier: ViewModifier {
    @Environment(\.colorSchemeContrast) private var contrast
    @FocusState private var isFocused: Bool

    func body(content: Content) -> some View {
        content
            .textFieldStyle(.plain)
            .font(.system(size: 12.5))
            .foregroundStyle(LumenTheme.textPrimary)
            .focused($isFocused)
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .fill(LumenTheme.inputBackground)
            )
            .overlay(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .strokeBorder(LumenTheme.inputBorder(contrast: contrast), lineWidth: contrast == .increased ? 1 : 0.75)
                    .allowsHitTesting(false)
            )
            .modifier(LumenFocusRingModifier(isFocused: isFocused, cornerRadius: LumenTheme.cornerMD))
    }
}

extension View {
    func lumenWellField() -> some View {
        modifier(LumenWellFieldModifier())
    }

    func lumenFocusRing(isFocused: Bool, cornerRadius: CGFloat = LumenTheme.cornerMD) -> some View {
        modifier(LumenFocusRingModifier(isFocused: isFocused, cornerRadius: cornerRadius))
    }
}
