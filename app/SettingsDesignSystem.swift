import AppKit
import SwiftUI

// MARK: - Appearance & Dynamic Palette

private extension NSAppearance {
    var lumenIsDark: Bool {
        bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    }
}

/// Backward-compatible alias while migrating surfaces to `LumenTheme`.
typealias SettingsTheme = LumenTheme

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

enum LumenTheme {
    private static func dynamic(
        light: (CGFloat, CGFloat, CGFloat, CGFloat),
        dark: (CGFloat, CGFloat, CGFloat, CGFloat)
    ) -> Color {
        Color(nsColor: NSColor(name: nil, dynamicProvider: { appearance in
            let c = appearance.lumenIsDark ? dark : light
            return NSColor(srgbRed: c.0, green: c.1, blue: c.2, alpha: c.3)
        }))
    }

    // Surfaces
    // Dark-mode elevation ladder: sidebar (#141416) < canvas (#18181B) < recessed well (#1D1D21) < elevated card (#242429) < interactive input (#2C2C32)

    /// Light: #F5F2ED | Dark: #141416
    static let sidebarBackground = dynamic(
        light: (0.9608, 0.9490, 0.9294, 1.0),
        dark:  (0.0784, 0.0784, 0.0863, 1.0)
    )
    /// Light: #FAF8F5 | Dark: #18181B
    static let canvasBackground = dynamic(
        light: (0.9804, 0.9725, 0.9608, 1.0),
        dark:  (0.0941, 0.0941, 0.1059, 1.0)
    )
    /// Light: #EFECE6 | Dark: #1D1D21 (recessed below cardBackground in both modes)
    static let wellBackground = dynamic(
        light: (0.9373, 0.9255, 0.9020, 1.0),
        dark:  (0.1137, 0.1137, 0.1294, 1.0)
    )
    /// Light: #FFFFFF | Dark: #242429 (elevated above canvas and well)
    static let cardBackground = dynamic(
        light: (1.0, 1.0, 1.0, 1.0),
        dark:  (0.1412, 0.1412, 0.1608, 1.0)
    )
    /// Light: #FFFFFF | Dark: #2C2C32 (interactive input surface, highest elevation step)
    static let inputBackground = dynamic(
        light: (1.0, 1.0, 1.0, 1.0),
        dark:  (0.1725, 0.1725, 0.1961, 1.0)
    )

    // Borders & Hairlines (standard + Increase Contrast)

    /// Light: rgba(28,25,23,0.085) | Dark: rgba(255,255,255,0.09)
    static let cardBorder = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.085),
        dark:  (1.0, 1.0, 1.0, 0.09)
    )
    static let cardBorderHighContrast = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.24),
        dark:  (1.0, 1.0, 1.0, 0.26)
    )
    static let wellBorder = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.07),
        dark:  (1.0, 1.0, 1.0, 0.07)
    )
    static let wellBorderHighContrast = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.20),
        dark:  (1.0, 1.0, 1.0, 0.22)
    )
    static let inputBorder = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.13),
        dark:  (1.0, 1.0, 1.0, 0.12)
    )
    static let inputBorderHighContrast = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.30),
        dark:  (1.0, 1.0, 1.0, 0.30)
    )

    /// Unified warm stone wash in Light (#EAE4DC) and warm graphite wash in Dark (#2B2A30).
    static let navActiveBackground = dynamic(
        light: (0.9176, 0.8941, 0.8627, 1.0),
        dark:  (0.1686, 0.1647, 0.1882, 1.0)
    )
    /// Warm amber 3pt indicator bar in both Light (#C47B29) and Dark (#E09843).
    static let navActiveIndicator = dynamic(
        light: (0.7686, 0.4824, 0.1608, 1.0),
        dark:  (0.8784, 0.5961, 0.2627, 1.0)
    )
    static let navActiveTitle = textPrimary
    static let navActiveSubtitle = textSecondary

    // Accents & Status

    /// Light: #C47B29 | Dark: #E09843
    static let amber = dynamic(
        light: (0.7686, 0.4824, 0.1608, 1.0),
        dark:  (0.8784, 0.5961, 0.2627, 1.0)
    )
    /// Dedicated high-contrast fill for white-on-amber primary CTAs (WCAG AA in both themes).
    static let primaryCtaFill = dynamic(
        light: (0.7686, 0.4627, 0.0980, 1.0),
        dark:  (0.7059, 0.3961, 0.0667, 1.0)
    )
    static let green = dynamic(
        light: (0.1765, 0.5412, 0.3059, 1.0),
        dark:  (0.3216, 0.7686, 0.4824, 1.0)
    )
    static let red = dynamic(
        light: (0.7882, 0.2314, 0.1961, 1.0),
        dark:  (0.9176, 0.4157, 0.3765, 1.0)
    )

    // Typography & Hairlines

    static let textPrimary = dynamic(
        light: (0.1098, 0.0980, 0.0902, 1.0),
        dark:  (0.9569, 0.9569, 0.9647, 1.0)
    )
    static let textSecondary = dynamic(
        light: (0.3412, 0.3255, 0.3059, 1.0),
        dark:  (0.6902, 0.6902, 0.7294, 1.0)
    )
    static let textTertiary = dynamic(
        light: (0.4706, 0.4431, 0.4235, 1.0),
        dark:  (0.5176, 0.5176, 0.5647, 1.0)
    )
    static let hairline = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.08),
        dark:  (1.0, 1.0, 1.0, 0.085)
    )
    static let hairlineHighContrast = dynamic(
        light: (0.1098, 0.0980, 0.0902, 0.22),
        dark:  (1.0, 1.0, 1.0, 0.24)
    )

    static func cardBorder(contrast: ColorSchemeContrast) -> Color {
        contrast == .increased ? cardBorderHighContrast : cardBorder
    }

    static func wellBorder(contrast: ColorSchemeContrast) -> Color {
        contrast == .increased ? wellBorderHighContrast : wellBorder
    }

    static func inputBorder(contrast: ColorSchemeContrast) -> Color {
        contrast == .increased ? inputBorderHighContrast : inputBorder
    }

    static func hairline(contrast: ColorSchemeContrast) -> Color {
        contrast == .increased ? hairlineHighContrast : hairline
    }

    // Spacing & Geometry

    static let spacingXS: CGFloat = 4
    static let spacingSM: CGFloat = 8
    static let spacingMD: CGFloat = 12
    static let spacingLG: CGFloat = 16
    static let spacingXL: CGFloat = 24

    static let cornerSM: CGFloat = 6
    static let cornerMD: CGFloat = 8
    static let cornerLG: CGFloat = 12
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
    let trailing: Trailing
    let content: Content

    init(
        title: String,
        icon: String? = nil,
        @ViewBuilder trailing: () -> Trailing,
        @ViewBuilder content: () -> Content
    ) {
        self.title = title
        self.icon = icon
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
        @ViewBuilder content: () -> Content
    ) {
        self.init(title: title, icon: icon, trailing: { EmptyView() }, content: content)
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
