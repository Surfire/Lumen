import AppKit
import SwiftUI

private extension NSAppearance {
    var lumenIsDark: Bool {
        bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    }
}

/// Canonical Lumen design tokens shared across Settings, Translation, Clipboard, Launcher, and Agent UI.
/// Defined in this file so standalone `smoke-translation.py` builds directly against `LumenTheme`
/// with zero duplicate theme definitions.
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
    static let infoBlue = dynamic(
        light: (0.1451, 0.4275, 0.7529, 1.0),
        dark:  (0.3882, 0.6588, 0.9686, 1.0)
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

@MainActor
struct TranslationResultCard: View {
    @ObservedObject var model: TranslationPanelModel
    let command: TranslationCommand
    let chinese: Bool
    let activate: () -> Void
    var contextBadge: String? = nil
    var canReplaceSelection: Bool = false
    var onReplaceSelection: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "translate").foregroundStyle(LumenTheme.amber)
                    .accessibilityHidden(true)
                Text(heading)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .accessibilityIdentifier("translation-target")
                if let contextBadge, !contextBadge.isEmpty {
                    Text(verbatim: contextBadge)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(LumenTheme.wellBackground, in: Capsule())
                        .lineLimit(1)
                }
                Spacer()
                if model.activity == .translating {
                    ProgressView().controlSize(.small)
                        .accessibilityLabel(tr("ai.translating_b8faf2"))
                    Button(tr("common.cancel"), action: model.cancel)
                } else if !model.output.isEmpty {
                    if canReplaceSelection, let onReplaceSelection {
                        Button(tr("ai.replace_a7cf7b"), action: onReplaceSelection)
                            .accessibilityIdentifier("translation-replace")
                    }
                    Button(tr("common.copy"), action: activate)
                        .accessibilityIdentifier("translation-copy")
                } else if model.canTranslate {
                    Button(tr("ui.translate_2be17a"), action: activate)
                        .accessibilityIdentifier("translation-submit")
                }
            }
            if !model.output.isEmpty {
                ScrollView {
                    Text(verbatim: model.output)
                        .textSelection(.enabled)
                        .foregroundStyle(LumenTheme.textPrimary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("translation-output")
                }
            } else {
                Text(message).font(.callout).foregroundStyle(LumenTheme.textSecondary)
                    .accessibilityIdentifier("translation-status")
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, 17)
        .padding(.vertical, 12)
    }

    private var heading: String {
        if command.unsupportedLanguage != nil || command.text.isEmpty {
            return tr("ui.translate_2be17a")
        }
        let target = command.target.name(chinese: chinese)
        return tr("translation.translate_to", ["target": "\(target)"])
    }

    private var message: String {
        if let alias = command.unsupportedLanguage {
            if alias.isEmpty { return tr("ai.specify_a_target_language_for_3e41ed") }
            return tr("translation.unrecognized_target", ["alias": "\(alias)"])
        }
        if command.text.isEmpty {
            return tr("ai.try_tr_see_you_tomorrow_a92493")
        }
        if command.text.utf8.count > 16_384 {
            return tr("ai.text_exceeds_16_384_bytes_1e5c72")
        }
        if model.activity == .translating { return tr("ai.translating_ae47b9") }
        if model.activity != nil { return tr("ai.a_provider_settings_operation_is_52d354") }
        switch model.status {
        case .failure(let failure): return failure.message(chinese: chinese)
        case .canceled: return tr("ai.canceled_press_return_to_retry_91275b")
        default: break
        }
        guard let provider = model.provider, model.canTranslate else {
            return tr("ai.choose_a_provider_and_model_23955a")
        }
        return tr("translation.press_return_send_to", ["provider": "\(provider.name)"])
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}

@MainActor
struct TranslationSettingsView: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @ObservedObject var model: TranslationPanelModel
    let chinese: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(tr("ai.saved_provider_148e47").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker(tr("ai.saved_provider_a91dba"), selection: Binding(
                        get: { model.selected }, set: { model.choose($0) }
                    )) {
                        if model.providers.isEmpty { Text(tr("ai.no_saved_providers_9e0324")).tag(model.selected) }
                        ForEach(model.providers) { provider in
                            Text(verbatim: provider.name).tag(provider.id)
                        }
                    }
                    .labelsHidden()
                    .disabled(model.activity != nil)
                }
                Spacer(minLength: 8)
                HStack(spacing: 6) {
                    Button(tr("ai.new_provider_c5bd42"), action: model.newProvider)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                    Button(tr("ai.restore_3cbe6d")) { model.choose(model.selected) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(model.provider == nil || (model.draft == model.provider && model.keyInput.isEmpty))
                    Button(tr("agent.delete"), role: .destructive, action: model.removeProvider)
                        .buttonStyle(TranslationSecondaryButtonStyle(isDestructive: true))
                        .disabled(!model.canRemoveProvider)
                        .accessibilityIdentifier("translation-delete-provider")
                }
                .padding(.top, 14)
            }

            Rectangle()
                .fill(LumenTheme.hairline(contrast: contrast))
                .frame(height: 1)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 12) {
                    field(tr("quicklinks.name_label"), field: \.name, identifier: "translation-provider-name")
                        .frame(maxWidth: .infinity)
                    field(tr("settings.model_id_c7eb22"), field: \.model, identifier: "translation-provider-model")
                        .frame(maxWidth: .infinity)
                }

                field(tr("ai.api_base_url_51cdd4"), field: \.endpoint, identifier: "translation-provider-url")

                VStack(alignment: .leading, spacing: 5) {
                    Text(tr("translation.api_format_upper").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker(tr("translation.api_format"), selection: Binding(
                        get: { model.draft.resolvedApiFormat },
                        set: { model.editDraft(\.resolvedApiFormat, value: $0) }
                    )) {
                        Text(tr("translation.openai_compatible"))
                            .tag("openai_chat")
                        Text(tr("translation.anthropic_messages"))
                            .tag("anthropic_messages")
                    }
                    .labelsHidden()
                    .accessibilityIdentifier("translation-provider-format")
                }

                if !model.availableModels.isEmpty {
                    HStack {
                        Menu(tr("translation.use_discovered_model_count", ["count": "\(model.availableModels.count)"])) {
                            ForEach(model.availableModels, id: \.self) { name in
                                Button { model.editDraft(\.model, value: name) } label: { Text(verbatim: name) }
                            }
                        }
                        .menuStyle(.borderlessButton)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(LumenTheme.amber)
                        Spacer()
                    }
                }

                VStack(alignment: .leading, spacing: 5) {
                    Text(tr("ai.api_key_optional_1f6af6").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    SecureField(tr("ai.leave_blank_to_keep_the_a13048"), text: $model.keyInput)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12.5))
                        .foregroundStyle(LumenTheme.textPrimary)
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
                        .accessibilityIdentifier("translation-provider-key")
                }

                if let endpoint = try? TranslationEndpoint(model.draft.endpoint) {
                    Text(tr("ai.test_and_model_discovery_will_abdfa9")
                         + endpoint.url.absoluteString)
                        .font(.system(size: 11))
                        .foregroundStyle(LumenTheme.textTertiary)
                        .textSelection(.enabled)
                }

                HStack(spacing: 8) {
                    Button(tr("settings.test_connection_580f6a")) { model.checkProvider(listModels: false) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .accessibilityIdentifier("translation-test-connection")
                    Button(tr("ai.list_models_928381")) { model.checkProvider(listModels: true) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .accessibilityIdentifier("translation-list-models")
                    Spacer()
                    Button(tr("ai.remove_key_007dfa"), action: model.removeKey)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(!model.canRemoveKey)
                    Button(tr("ai.save_provider_8cdb9b"), action: model.saveProvider)
                        .buttonStyle(TranslationPrimaryButtonStyle())
                        .accessibilityIdentifier("translation-save-provider")
                }
                .padding(.top, 2)
            }
            .disabled(model.activity != nil)

            if let activity = model.activity, activity != .translating {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(activityLabel(activity))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textSecondary)
                    Spacer()
                    Button(tr("common.cancel"), action: model.cancel)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                }
            } else if let status = model.status, model.activity == nil {
                Text(statusMessage(status))
                    .font(.system(size: 12))
                    .foregroundStyle(statusColor(status))
                    .accessibilityIdentifier("translation-settings-status")
            }
        }
    }

    private func field(_ title: String, field: WritableKeyPath<TranslationProvider, String>, identifier: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title.uppercased())
                .font(.system(size: 10, weight: .semibold))
                .tracking(0.8)
                .foregroundStyle(LumenTheme.textTertiary)
            TextField(title, text: Binding(
                get: { model.draft[keyPath: field] },
                set: { model.editDraft(field, value: $0) }
            ))
            .textFieldStyle(.plain)
            .font(.system(size: 12.5))
            .foregroundStyle(LumenTheme.textPrimary)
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
            .accessibilityIdentifier(identifier)
        }
    }

    private func statusColor(_ status: TranslationPanelModel.Status) -> Color {
        switch status {
        case .saved, .connected, .models: return LumenTheme.green
        case .failure: return LumenTheme.red
        case .removedProvider, .removedKey, .canceled: return LumenTheme.textSecondary
        }
    }

    private func activityLabel(_ activity: TranslationPanelModel.Activity) -> String {
        switch activity {
        case .translating: tr("ai.translating_ae47b9")
        case .testing: tr("ai.testing_connection_5ba95c")
        case .listing: tr("ai.listing_models_296a8d")
        }
    }

    private func statusMessage(_ status: TranslationPanelModel.Status) -> String {
        switch status {
        case .saved: tr("ai.provider_saved_9b91d9")
        case .removedProvider: tr("ai.provider_deleted_25d905")
        case .removedKey: tr("ai.api_key_removed_66dcff")
        case .connected: tr("ai.the_model_endpoint_responded_566cea")
        case .models(let count): tr("translation.found_models_count", ["count": "\(count)"])
        case .canceled: tr("ai.canceled_a341ef")
        case .failure(let failure): failure.message(chinese: chinese)
        }
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}

private struct TranslationPrimaryButtonStyle: ButtonStyle {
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

private struct TranslationSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorSchemeContrast) private var contrast
    var isDestructive = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle((isDestructive ? LumenTheme.red : LumenTheme.textPrimary).opacity(isEnabled ? 1.0 : 0.45))
            .padding(.horizontal, 11)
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
