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
                        .accessibilityLabel(t("正在翻译", "Translating"))
                    Button(t("取消", "Cancel"), action: model.cancel)
                } else if !model.output.isEmpty {
                    if canReplaceSelection, let onReplaceSelection {
                        Button(t("替换原文本", "Replace"), action: onReplaceSelection)
                            .accessibilityIdentifier("translation-replace")
                    }
                    Button(t("复制", "Copy"), action: activate)
                        .accessibilityIdentifier("translation-copy")
                } else if model.canTranslate {
                    Button(t("翻译", "Translate"), action: activate)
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
            return t("翻译", "Translate")
        }
        let target = command.target.name(chinese: chinese)
        return t("翻译为\(target)", "Translate to \(target)")
    }

    private var message: String {
        if let alias = command.unsupportedLanguage {
            if alias.isEmpty { return t("请指定目标语言，例如 tr:it 你好。", "Specify a target language, for example tr:it 你好.") }
            return t("无法识别目标语言「\(alias)」。请修改语言，或去掉 tr: 后的语言标记来自动判断。",
                     "Unrecognized target “\(alias)”. Edit the language or use tr with your source text for automatic direction.")
        }
        if command.text.isEmpty {
            return t("例如「译 今天下午三点开会」「tr see you tomorrow」或「tr 法 谢谢」。",
                     "Try “译 今天下午三点开会”, “tr see you tomorrow”, or “tr French 谢谢”.")
        }
        if command.text.utf8.count > 16_384 {
            return t("文本超过 16,384 字节。", "Text exceeds 16,384 bytes.")
        }
        if model.activity == .translating { return t("正在翻译…", "Translating…") }
        if model.activity != nil { return t("提供商设置操作进行中。", "A provider settings operation is in progress.") }
        switch model.status {
        case .failure(let failure): return failure.message(chinese: chinese)
        case .canceled: return t("已取消。按回车可重试。", "Canceled. Press Return to retry.")
        default: break
        }
        guard let provider = model.provider, model.canTranslate else {
            return t("请在翻译设置中选择提供商和模型。", "Choose a provider and model in Translation Settings.")
        }
        return t("按回车发送至 \(provider.name)。", "Press Return to send to \(provider.name).")
    }

    private func t(_ cn: String, _ en: String) -> String { L10n.pick(cn, en, chinese: chinese) }
}

@MainActor
struct TranslationSettingsView: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @ObservedObject var model: TranslationPanelModel
    let chinese: Bool
    @FocusState private var apiKeyFieldFocused: Bool
    @State private var webToolsExpanded = false
    @State private var customPromptExpanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(t("已保存的提供商", "SAVED PROVIDER").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker(t("已保存的提供商", "Saved Provider"), selection: Binding(
                        get: { model.selected }, set: { model.choose($0) }
                    )) {
                        if model.providers.isEmpty { Text(t("暂无提供商", "No Saved Providers")).tag(model.selected) }
                        ForEach(model.providers) { provider in
                            Text(verbatim: provider.name).tag(provider.id)
                        }
                    }
                    .labelsHidden()
                    .disabled(model.activity != nil)
                }
                Spacer(minLength: 8)
                HStack(spacing: 6) {
                    Button {
                        model.discoverLocalMira()
                    } label: {
                        Label(
                            trKey(
                                "settings.ai.discover_mira",
                                zh: "发现本机 Mira",
                                en: "Discover Local Mira"
                            ),
                            systemImage: "sparkles"
                        )
                    }
                    .buttonStyle(TranslationSecondaryButtonStyle())
                    .disabled(model.activity != nil)
                    .accessibilityIdentifier("translation-discover-mira")

                    Button(t("新建提供商", "New Provider"), action: model.newProvider)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(model.activity != nil)
                    Button(t("恢复已保存设置", "Restore")) { model.choose(model.selected) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(model.activity != nil || model.provider == nil || (model.draft == model.provider && model.keyInput.isEmpty))
                    Button(t("删除提供商", "Delete"), role: .destructive, action: model.removeProvider)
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
                    field(t("名称", "Name"), field: \.name, identifier: "translation-provider-name")
                        .frame(maxWidth: .infinity)
                    field(t("模型 ID", "Model ID"), field: \.model, identifier: "translation-provider-model")
                        .frame(maxWidth: .infinity)
                }

                field(t("API 基址", "API Base URL"), field: \.endpoint, identifier: "translation-provider-url")

                VStack(alignment: .leading, spacing: 5) {
                    Text(t("API 协议格式", "API FORMAT").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker(t("API 协议格式", "API Format"), selection: Binding(
                        get: { model.draft.resolvedApiFormat },
                        set: { model.editDraft(\.resolvedApiFormat, value: $0) }
                    )) {
                        Text(t("OpenAI 兼容（OpenAI / DeepSeek / Qwen / oMLX）", "OpenAI Compatible (OpenAI / DeepSeek / Qwen / oMLX)"))
                            .tag("openai_chat")
                        Text(t("Anthropic Messages（Claude）", "Anthropic Messages (Claude)"))
                            .tag("anthropic_messages")
                    }
                    .labelsHidden()
                    .accessibilityIdentifier("translation-provider-format")
                }

                if !model.availableModels.isEmpty {
                    HStack {
                        Menu(t("使用发现的模型 (\(model.availableModels.count))",
                               "Use Discovered Model (\(model.availableModels.count))")) {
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
                    Text(t("API 密钥（可选）", "API KEY (OPTIONAL)").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(model.needsMiraAuthKeyHighlight ? LumenTheme.amber : LumenTheme.textTertiary)
                    SecureField(t("留空保留已保存密钥", "Leave blank to keep the saved key"), text: $model.keyInput)
                        .focused($apiKeyFieldFocused)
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
                                .strokeBorder(
                                    model.needsMiraAuthKeyHighlight
                                        ? LumenTheme.amber
                                        : LumenTheme.inputBorder(contrast: contrast),
                                    lineWidth: model.needsMiraAuthKeyHighlight ? 1.5 : (contrast == .increased ? 1 : 0.75)
                                )
                                .allowsHitTesting(false)
                        )
                        .accessibilityIdentifier("translation-provider-key")
                }
                .onChange(of: model.shouldFocusKeyField) { _, shouldFocus in
                    if shouldFocus {
                        apiKeyFieldFocused = true
                    }
                }

                if let endpoint = try? TranslationEndpoint(model.draft.endpoint, allowLanHttp: model.allowLanHttp) {
                    Text(t("连接测试和模型列表将请求 ", "Test and model discovery will contact ")
                         + endpoint.url.absoluteString)
                        .font(.system(size: 11))
                        .foregroundStyle(LumenTheme.textTertiary)
                        .textSelection(.enabled)
                }

                HStack(spacing: 8) {
                    Button(t("测试连接", "Test Connection")) { model.checkProvider(listModels: false) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .accessibilityIdentifier("translation-test-connection")
                    Button(t("列出模型", "List Models")) { model.checkProvider(listModels: true) }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .accessibilityIdentifier("translation-list-models")
                    Spacer()
                    Button(t("移除 API 密钥", "Remove Key"), action: model.removeKey)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(!model.canRemoveKey)
                    Button(t("保存提供商", "Save Provider"), action: model.saveProvider)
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
                    Button(t("取消", "Cancel"), action: model.cancel)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                }
            } else if let status = model.status, model.activity == nil {
                Text(statusMessage(status))
                    .font(.system(size: 12))
                    .foregroundStyle(statusColor(status))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("translation-settings-status")
            }

            Rectangle()
                .fill(LumenTheme.hairline(contrast: contrast))
                .frame(height: 1)
                .padding(.top, 2)
                .accessibilityHidden(true)

            translationPromptSection

            Rectangle()
                .fill(LumenTheme.hairline(contrast: contrast))
                .frame(height: 1)
                .padding(.top, 2)
                .accessibilityHidden(true)

            agentWebToolsDisclosure
        }
        .onAppear {
            if model.webSearchSettings.enabled {
                webToolsExpanded = true
            }
            if !model.customTranslationPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                customPromptExpanded = true
            }
        }
    }

    private var translationPromptSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(t("翻译风格", "TRANSLATION STYLE").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Text(translationStyleCaption)
                        .font(.system(size: 11.5))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Picker(t("翻译风格", "Translation Style"), selection: Binding(
                    get: { model.translationStyle },
                    set: { model.setTranslationStyle($0) }
                )) {
                    Text(t("标准", "Standard")).tag(TranslationStyle.standard)
                    Text(t("技术文档", "Technical")).tag(TranslationStyle.technical)
                    Text(t("润色", "Polished")).tag(TranslationStyle.polished)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 240)
                .accessibilityIdentifier("translation-style-picker")
            }

            DisclosureGroup(isExpanded: $customPromptExpanded) {
                VStack(alignment: .leading, spacing: 8) {
                    ZStack(alignment: .topLeading) {
                        TextEditor(text: Binding(
                            get: { model.customTranslationPrompt },
                            set: { model.setCustomTranslationPrompt($0) }
                        ))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .scrollContentBackground(.hidden)
                        .padding(6)
                        .frame(minHeight: 72, maxHeight: 110)
                        .background(
                            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                                .fill(LumenTheme.inputBackground)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                                .strokeBorder(LumenTheme.inputBorder(contrast: contrast), lineWidth: contrast == .increased ? 1 : 0.75)
                                .allowsHitTesting(false)
                        )
                        .accessibilityIdentifier("translation-custom-prompt-editor")

                        if model.customTranslationPrompt.isEmpty {
                            Text(t("例如：保留常见英文术语不翻译，语气温和简洁。",
                                   "e.g. Keep common technical terms in English; use a concise, natural tone."))
                                .font(.system(size: 12))
                                .foregroundStyle(LumenTheme.textTertiary)
                                .padding(.horizontal, 11)
                                .padding(.vertical, 10)
                                .allowsHitTesting(false)
                        }
                    }

                    HStack(spacing: 8) {
                        Text("\(model.customTranslationPrompt.unicodeScalars.count) / \(TranslationClient.maxCustomPromptChars)")
                            .font(.system(size: 11).monospacedDigit())
                            .foregroundStyle(LumenTheme.textTertiary)
                        Spacer()
                        Button(t("恢复默认", "Reset")) {
                            model.resetCustomTranslationPrompt()
                        }
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(model.customTranslationPrompt.isEmpty)
                        .accessibilityIdentifier("translation-custom-prompt-reset")
                    }
                }
                .padding(.top, 8)
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "text.quote")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(model.customTranslationPrompt.isEmpty ? LumenTheme.textSecondary : LumenTheme.amber)
                        .accessibilityHidden(true)
                    Text(t("自定义翻译提示词（高级）", "Custom Translation Prompt (Advanced)"))
                        .font(.system(size: 12.5, weight: .semibold))
                        .foregroundStyle(LumenTheme.textPrimary)
                    Spacer()
                    if !model.customTranslationPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(t("已自定义", "Custom"))
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(LumenTheme.amber)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(LumenTheme.wellBackground, in: Capsule())
                    }
                }
            }
            .accessibilityIdentifier("translation-custom-prompt-disclosure")
        }
    }

    private var translationStyleCaption: String {
        switch model.translationStyle {
        case .standard:
            return t("忠实直译，保留原文结构与格式。", "Accurate, faithful translation preserving structure and formatting.")
        case .technical:
            return t("技术文档风格，保留常见 API、代码与英文术语。", "Technical documentation style preserving APIs, commands, and standard terms.")
        case .polished:
            return t("自然地道润色，适合邮件与正式书面表达。", "Idiomatic, polished prose suited for professional writing.")
        }
    }

    private var agentWebToolsDisclosure: some View {
        DisclosureGroup(isExpanded: $webToolsExpanded) {
            VStack(alignment: .leading, spacing: 10) {
                Text(trKey(
                    "settings.ai.web_tools_desc",
                    zh: "默认关闭。开启后允许 AI 助手调用已配置的搜索 API 或抓取公开网页正文，并严格拦截内网与云元数据地址。",
                    en: "Off by default. Lets the AI Assistant query configured search APIs or fetch public web pages while strictly blocking private LAN & cloud metadata IPs."
                ))
                .font(.system(size: 11.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

                Toggle(
                    trKey(
                        "settings.ai.web_tools_enable",
                        zh: "启用 Agent 联网工具",
                        en: "Enable Agent web tools"
                    ),
                    isOn: Binding(
                        get: { model.webSearchSettings.enabled },
                        set: { model.setWebToolsEnabled($0) }
                    )
                )
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(LumenTheme.textPrimary)
                .accessibilityIdentifier("agent-web-tools-enable")

                HStack(alignment: .top, spacing: 12) {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(trKey(
                            "settings.ai.web_search_provider",
                            zh: "搜索源",
                            en: "Search Provider"
                        ).uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)

                        Picker(
                            trKey(
                                "settings.ai.web_search_provider",
                                zh: "搜索源",
                                en: "Search Provider"
                            ),
                            selection: Binding(
                                get: { model.webSearchSettings.resolvedProvider },
                                set: { model.setWebSearchProvider($0) }
                            )
                        ) {
                            ForEach(AgentWebSearchProvider.allCases) { prov in
                                Text(verbatim: prov.displayName).tag(prov)
                            }
                        }
                        .labelsHidden()
                        .accessibilityIdentifier("agent-web-search-provider")
                    }
                    .frame(width: 180, alignment: .leading)

                    VStack(alignment: .leading, spacing: 5) {
                        Text(trKey(
                            "settings.ai.web_search_api_key",
                            zh: "搜索 API 密钥",
                            en: "Search API Key"
                        ).uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)

                        SecureField(
                            model.hasWebSearchApiKey
                                ? t("已保存密钥（留空保留）", "Key saved (leave blank to keep)")
                                : (model.webSearchSettings.resolvedProvider.requiresApiKey
                                    ? t("输入搜索 API 密钥", "Enter search API key")
                                    : t("可选 API 密钥", "Optional API key")),
                            text: $model.webSearchKeyInput
                        )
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
                        .onSubmit { model.saveWebSearchSettings() }
                        .accessibilityIdentifier("agent-web-search-key")
                    }
                    .frame(maxWidth: .infinity)
                }

                VStack(alignment: .leading, spacing: 5) {
                    Text(trKey(
                        "settings.ai.web_search_base_url",
                        zh: "搜索服务地址（SearXNG / 自定义）",
                        en: "Search Endpoint (SearXNG / Custom)"
                    ).uppercased())
                    .font(.system(size: 10, weight: .semibold))
                    .tracking(0.8)
                    .foregroundStyle(LumenTheme.textTertiary)

                    TextField(
                        model.webSearchSettings.resolvedProvider == .searxng
                            ? "http://127.0.0.1:8080"
                            : t("留空使用官方默认 HTTPS 地址", "Leave blank to use default HTTPS endpoint"),
                        text: Binding(
                            get: { model.webSearchSettings.baseUrl },
                            set: { model.editWebSearchBaseURL($0) }
                        )
                    )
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
                    .onSubmit { model.saveWebSearchSettings() }
                    .accessibilityIdentifier("agent-web-search-url")
                }

                HStack(spacing: 8) {
                    if let wsStatus = model.webSearchStatus {
                        Text(statusMessage(wsStatus))
                            .font(.system(size: 11.5))
                            .foregroundStyle(statusColor(wsStatus))
                            .accessibilityIdentifier("agent-web-search-status")
                    }
                    Spacer()
                    Button(t("移除密钥", "Remove Key"), action: model.removeWebSearchKey)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .disabled(!model.hasWebSearchApiKey)
                        .accessibilityIdentifier("agent-web-search-remove-key")
                    Button(t("保存搜索配置", "Save Web Settings"), action: model.saveWebSearchSettings)
                        .buttonStyle(TranslationSecondaryButtonStyle())
                        .accessibilityIdentifier("agent-web-search-save")
                }
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "globe")
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(model.webSearchSettings.enabled ? LumenTheme.amber : LumenTheme.textSecondary)
                    .accessibilityHidden(true)
                Text(trKey(
                    "settings.ai.web_tools_title",
                    zh: "联网搜索与网页抓取（Agent）",
                    en: "Web Search & Fetch (Agent)"
                ))
                .font(.system(size: 12.5, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
                Spacer()
                Text(model.webSearchSettings.enabled ? t("已启用", "On") : t("已关闭", "Off"))
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(model.webSearchSettings.enabled ? LumenTheme.green : LumenTheme.textTertiary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(LumenTheme.wellBackground, in: Capsule())
            }
        }
        .accessibilityIdentifier("agent-web-tools-disclosure")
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
        case .saved, .connected, .models, .webSearchSaved: return LumenTheme.green
        case .miraDiscovered(_, _, _, let needsKey):
            return needsKey ? LumenTheme.amber : LumenTheme.green
        case .miraNotFound:
            return LumenTheme.amber
        case .failure: return LumenTheme.red
        case .removedProvider, .removedKey, .webSearchRemovedKey, .canceled: return LumenTheme.textSecondary
        }
    }

    private func activityLabel(_ activity: TranslationPanelModel.Activity) -> String {
        switch activity {
        case .translating: return t("正在翻译…", "Translating…")
        case .testing: return t("正在测试连接…", "Testing connection…")
        case .listing: return t("正在获取模型…", "Listing models…")
        case .discoveringMira:
            return trKey("settings.ai.discover_mira_probing", zh: "正在探测本机 Mira…", en: "Probing local Mira…")
        }
    }

    private func statusMessage(_ status: TranslationPanelModel.Status) -> String {
        switch status {
        case .saved: return t("已保存提供商。", "Provider saved.")
        case .removedProvider: return t("已删除提供商。", "Provider deleted.")
        case .removedKey, .webSearchRemovedKey: return t("已移除 API 密钥。", "API key removed.")
        case .webSearchSaved: return t("已保存联网搜索配置。", "Web search settings saved.")
        case .connected: return t("已连通模型接口。", "The model endpoint responded.")
        case .models(let count): return t("发现 \(count) 个模型。", "Found \(count) models.")
        case .miraDiscovered(let version, let local, let cloud, let needsKey):
            let found = trKey(
                "settings.ai.discover_mira_found",
                zh: "已发现 Mira v{version}（{local} 本地 / {cloud} 云端模型）",
                en: "Found Mira v{version} ({local} local / {cloud} cloud)",
                args: ["version": version, "local": String(local), "cloud": String(cloud)]
            )
            if needsKey {
                let hint = trKey(
                    "settings.ai.discover_mira_auth_hint",
                    zh: "Mira 需要 Bearer 密钥，请填写后保存并拉取模型。",
                    en: "Mira requires a Bearer token. Enter your key, save, and fetch models."
                )
                return "\(found) — \(hint)"
            }
            return found
        case .miraNotFound(let detail):
            return trKey(
                "settings.ai.discover_mira_not_found",
                zh: "未检测到运行中的 Mira（{detail}）。",
                en: "No running Mira found ({detail}).",
                args: ["detail": detail]
            )
        case .canceled: return t("已取消。", "Canceled.")
        case .failure(let failure): return failure.message(chinese: chinese, allowLanHttp: model.allowLanHttp)
        }
    }

    private func trKey(_ key: String, zh: String, en: String, args: [String: String] = [:]) -> String {
        LumenLocale.tr(key, args: args, fallbackZh: zh, fallbackEn: en, chinese: chinese)
    }

    private func t(_ cn: String, _ en: String) -> String { L10n.pick(cn, en, chinese: chinese) }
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
