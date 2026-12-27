import AppKit
import SwiftUI
import UniformTypeIdentifiers

// MARK: - Deterministic Quick Tour Animation Timeline (#169)

/// Pure phase calculator for the 3-card 30-Second Quick Tour visual showcase.
/// Supports live 30fps `TimelineView` animation, macOS Reduce Motion accessibility,
/// and deterministic `staticPhase` (`0.0...1.0`) snapshots for automated visual QA.
enum QuickTourShowcaseMetrics: Sendable {
    static let loopDurationSeconds: Double = 6.0
    static let defaultSnapshotPhase: Double = 0.74

    static func normalizedPhase(at date: Date, staticPhase: Double?, reduceMotion: Bool) -> Double {
        if let staticPhase {
            return min(max(staticPhase, 0.0), 1.0)
        }
        if reduceMotion {
            return defaultSnapshotPhase
        }
        let raw = date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: loopDurationSeconds)
        let positive = raw >= 0 ? raw : raw + loopDurationSeconds
        return positive / loopDurationSeconds
    }

    /// Card 1 typed query substring (`"Q4 报告 pdf"` / `"Q4 report pdf"`).
    static func typedQuery(fullQuery: String, phase: Double) -> String {
        let clamped = min(max(phase, 0.0), 1.0)
        if clamped >= 0.22 { return fullQuery }
        let progress = clamped / 0.22
        let count = max(1, Int((Double(fullQuery.count) * progress).rounded(.up)))
        return String(fullQuery.prefix(min(count, fullQuery.count)))
    }

    /// Card 1 inline `⌘Y` preview expansion (`0.0...1.0`).
    static func previewHighlightStrength(phase: Double) -> Double {
        let clamped = min(max(phase, 0.0), 1.0)
        if clamped < 0.20 { return 0.35 + clamped * 2.0 }
        return 0.75 + 0.25 * sin((clamped - 0.20) * .pi * 2.5)
    }

    /// Card 1 multi-file drag travel progress (`0.0...1.0`) from selected rows to drop zone.
    static func dragTravelProgress(phase: Double) -> Double {
        let clamped = min(max(phase, 0.0), 1.0)
        if clamped < 0.30 { return 0.15 }
        if clamped < 0.78 {
            let t = (clamped - 0.30) / 0.48
            return 0.15 + 0.85 * (t * t * (3.0 - 2.0 * t))
        }
        return 1.0
    }

    /// Card 2 whether `win swap` has flipped the 2:1 split windows (`false` -> left 2/3, `true` -> swapped).
    static func isWindowSplitSwapped(phase: Double) -> Bool {
        let clamped = min(max(phase, 0.0), 1.0)
        return clamped >= 0.45 && clamped < 0.88
    }

    /// Card 2 vertical OCR scan beam position (`0.0...1.0`).
    static func ocrScanProgress(phase: Double) -> Double {
        let clamped = min(max(phase, 0.0), 1.0)
        let wave = 0.5 - 0.5 * cos(clamped * .pi * 2.0)
        return min(max(wave, 0.08), 0.92)
    }

    /// Card 3 active highlighted `?` palette category index (`0..<5`).
    static func activePaletteCategoryIndex(phase: Double) -> Int {
        let clamped = min(max(phase, 0.0), 0.9999)
        return min(4, max(0, Int(clamped * 5.0)))
    }
}

// MARK: - Two-Zone Visual Quick Tour Showcase (#169)

@MainActor
struct QuickTourShowcaseView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast
    @ObservedObject var model: Launcher
    @Binding var tourState: QuickTourState
    var onTryCommand: ((String) -> Void)? = nil
    var staticPhase: Double? = nil
    var compactMode: Bool = false

    private var zh: Bool { model.zh }
    private var hotKeyLabel: String { model.hotKey?.label ?? "⌥Space" }
    private var previewLabel: String { model.keybindings.label(for: .toggleInlinePreview) ?? "⌘Y" }

    var body: some View {
        VStack(alignment: .leading, spacing: compactMode ? 10 : 12) {
            cardHeaderBar

            Group {
                if let staticPhase {
                    heroStage(phase: QuickTourShowcaseMetrics.normalizedPhase(
                        at: Date(timeIntervalSinceReferenceDate: 0),
                        staticPhase: staticPhase,
                        reduceMotion: false
                    ))
                } else {
                    TimelineView(.animation(minimumInterval: 1.0 / 30.0, paused: LumenMotion.prefersReducedMotion)) { timeline in
                        let phase = QuickTourShowcaseMetrics.normalizedPhase(
                            at: timeline.date,
                            staticPhase: nil,
                            reduceMotion: LumenMotion.prefersReducedMotion
                        )
                        heroStage(phase: phase)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            takeawayStrip
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("quick-tour-cards")
    }

    // MARK: - Card Title & Step Selector Pills

    private var cardHeaderBar: some View {
        HStack(alignment: .center, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: cardHeaderIcon)
                    .font(.system(size: 14, weight: .bold))
                    .foregroundStyle(LumenTheme.amber)
                    .frame(width: 26, height: 26)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(LumenTheme.amber.opacity(0.14))
                    )
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 1) {
                    Text(cardHeadline)
                        .font(.system(size: compactMode ? 14 : 15, weight: .bold))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .lineLimit(1)
                    Text(cardSubheadline)
                        .font(.system(size: 11.5))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 8)

            HStack(spacing: 6) {
                ForEach(0..<QuickTourState.totalCards, id: \.self) { idx in
                    let active = tourState.cardIndex == idx
                    Button {
                        withAnimation(LumenMotion.selectionSpring()) {
                            tourState.selectCard(idx)
                        }
                    } label: {
                        HStack(spacing: 5) {
                            Text("\(idx + 1)")
                                .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                                .foregroundStyle(active ? Color.white : LumenTheme.textTertiary)
                                .frame(width: 16, height: 16)
                                .background(
                                    Circle()
                                        .fill(active ? LumenTheme.primaryCtaFill : LumenTheme.cardBackground)
                                )
                            Text(tabShortLabel(for: idx))
                                .font(.system(size: 11.5, weight: active ? .semibold : .medium))
                                .foregroundStyle(active ? LumenTheme.textPrimary : LumenTheme.textSecondary)
                                .lineLimit(1)
                        }
                        .padding(.horizontal, 9)
                        .padding(.vertical, 4.5)
                        .fixedSize(horizontal: true, vertical: false)
                        .background(
                            Capsule()
                                .fill(active ? LumenTheme.amber.opacity(0.15) : LumenTheme.wellBackground)
                        )
                        .overlay(
                            Capsule()
                                .strokeBorder(
                                    active ? LumenTheme.amber.opacity(0.45) : LumenTheme.wellBorder(contrast: contrast),
                                    lineWidth: active ? 1 : 0.75
                                )
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("quick-tour-tab-\(idx)")
                }
            }
        }
    }

    private func tabShortLabel(for index: Int) -> String {
        switch index {
        case 0: return model.t("检索与直拖", "Search & Drag")
        case 1: return model.t("分屏与标签", "Split & Tabs")
        default: return model.t("搜图与问答", "Visual & AI")
        }
    }

    private var cardHeaderIcon: String {
        switch tourState.cardIndex {
        case 0: return "sparkle.magnifyingglass"
        case 1: return "rectangle.split.2x1.fill"
        default: return "sparkles.rectangle.stack.fill"
        }
    }

    private var cardHeadline: String {
        switch tourState.cardIndex {
        case 0:
            return model.t("毫秒全盘检索 · 即时内嵌预览 · 多选直拖", "Sub-ms Search · Inline Preview · Multi-File Drag")
        case 1:
            return model.t("智能比例分屏 · 免插件浏览器标签 · 离线 OCR 剪贴板", "Smart Window Split · Browser Tabs · Offline OCR Clipboard")
        default:
            return model.t("离线以文搜图 · 本地目录 AI 问答 · 五大分类命令面板", "Offline Visual Search · Scoped AI Q&A · Command Palette")
        }
    }

    private var cardSubheadline: String {
        switch tourState.cardIndex {
        case 0:
            return model.t("秒搜文件名与正文，按 \(previewLabel) 内嵌预览，多选文件直拖发送",
                           "Instant file & text search, \(previewLabel) inline preview, multi-file drag out")
        case 1:
            return model.t("win 21 比例分屏互换 · tab 免插件切网页 · cb 离线 OCR 与 90s 防泄密",
                           "win 21 split & swap · tab switcher · cb offline OCR & 90s auto-expiry")
        default:
            return model.t("img 离线按画面搜图 · Tab 进目录 AI 引用问答 · ? 分类命令面板",
                           "img offline visual search · Tab folder cited AI Q&A · ? command palette")
        }
    }

    // MARK: - Zone 1: Theme-Aware macOS Desktop Hero Stage

    @ViewBuilder
    private func heroStage(phase: Double) -> some View {
        ZStack {
            stageDesktopBackdrop

            switch tourState.cardIndex {
            case 0:
                card1Stage(phase: phase)
            case 1:
                card2Stage(phase: phase)
            default:
                card3Stage(phase: phase)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(stageOuterBorderColor, lineWidth: 1)
        )
    }

    private var isDark: Bool { colorScheme == .dark }

    private var stageOuterBorderColor: Color {
        isDark ? Color.white.opacity(0.12) : Color.black.opacity(0.10)
    }

    private var stagePanelFill: Color {
        isDark ? Color(red: 0.145, green: 0.148, blue: 0.172) : Color.white.opacity(0.97)
    }

    private var stageSubtleFill: Color {
        isDark ? Color(red: 0.190, green: 0.194, blue: 0.224) : Color(red: 0.955, green: 0.946, blue: 0.930)
    }

    private var stagePanelBorder: Color {
        isDark ? Color.white.opacity(0.13) : Color.black.opacity(0.09)
    }

    private var stageDesktopBackdrop: some View {
        ZStack {
            LinearGradient(
                colors: isDark
                    ? [
                        Color(red: 0.082, green: 0.086, blue: 0.110),
                        Color(red: 0.114, green: 0.104, blue: 0.132),
                        Color(red: 0.090, green: 0.098, blue: 0.122),
                    ]
                    : [
                        Color(red: 0.949, green: 0.933, blue: 0.902),
                        Color(red: 0.968, green: 0.953, blue: 0.926),
                        Color(red: 0.925, green: 0.937, blue: 0.952),
                    ],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )

            // Warm editorial ambient glow orbs
            Circle()
                .fill(LumenTheme.amber.opacity(isDark ? 0.16 : 0.14))
                .frame(width: 280, height: 280)
                .blur(radius: 48)
                .offset(x: -210, y: -90)

            Circle()
                .fill(LumenTheme.infoBlue.opacity(isDark ? 0.14 : 0.11))
                .frame(width: 240, height: 240)
                .blur(radius: 46)
                .offset(x: 240, y: 85)
        }
    }

    // MARK: - Card 1 Hero Stage: Search -> Inline PDF Preview -> Multi-File Drag

    private func card1Stage(phase: Double) -> some View {
        let fullQuery = model.t("Q4 报告 pdf", "Q4 report pdf")
        let typed = QuickTourShowcaseMetrics.typedQuery(fullQuery: fullQuery, phase: phase)
        let caretVisible = Int(phase * 12) % 2 == 0
        let previewGlow = QuickTourShowcaseMetrics.previewHighlightStrength(phase: phase)
        let dragProgress = QuickTourShowcaseMetrics.dragTravelProgress(phase: phase)

        return VStack(spacing: 8) {
            // Top mini macOS desktop status bar
            HStack(spacing: 8) {
                stageKeycapPill(hotKeyLabel, highlighted: phase < 0.25)
                Text(model.t("全局秒唤出", "Summon Anywhere"))
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(LumenTheme.textSecondary)
                Spacer()
                HStack(spacing: 4) {
                    Circle().fill(LumenTheme.green).frame(width: 6, height: 6)
                    Text(model.t("0.8 ms 全盘命中 · 零云盘误下载", "0.8 ms hit · Zero cloud auto-download"))
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(LumenTheme.green)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(Capsule().fill(LumenTheme.green.opacity(isDark ? 0.16 : 0.12)))
            }

            HStack(spacing: 12) {
                // Left/Center Floating Mini Lumen Panel (Search + Split Inline PDF Preview)
                VStack(spacing: 0) {
                    // Search bar header
                    HStack(spacing: 7) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(LumenTheme.amber)
                        HStack(spacing: 1) {
                            Text(typed)
                                .font(.system(size: 12.5, weight: .semibold))
                                .foregroundStyle(LumenTheme.textPrimary)
                            Rectangle()
                                .fill(LumenTheme.amber.opacity(caretVisible ? 1.0 : 0.25))
                                .frame(width: 1.6, height: 14)
                        }
                        Spacer(minLength: 4)
                        Text("0.8 ms")
                            .font(.system(size: 10, weight: .bold, design: .monospaced))
                            .foregroundStyle(LumenTheme.green)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(LumenTheme.green.opacity(0.14)))
                        stageKeycapPill("\(previewLabel) \(model.t("预览", "Preview"))", highlighted: previewGlow > 0.8)
                    }
                    .padding(.horizontal, 11)
                    .padding(.vertical, 8)
                    .background(stageSubtleFill.opacity(0.65))

                    Divider().overlay(stagePanelBorder)

                    // Split results + inline PDF preview
                    HStack(spacing: 0) {
                        // Left file rows (with 2 multi-selected rows)
                        VStack(alignment: .leading, spacing: 5) {
                            HStack(spacing: 5) {
                                Text(model.t("已选 2 个文件 · 可直接拖出", "2 selected · Drag out"))
                                    .font(.system(size: 9.5, weight: .semibold))
                                    .foregroundStyle(LumenTheme.amber)
                                Spacer()
                            }
                            .padding(.horizontal, 4)

                            miniFileRow(
                                checked: true,
                                selected: true,
                                extBadge: "PDF",
                                extColor: LumenTheme.red,
                                name: model.t("2026_Q4_财务报告.pdf", "2026_Q4_Financial_Report.pdf"),
                                meta: "~/Documents/Finance · 2.4 MB"
                            )
                            miniFileRow(
                                checked: true,
                                selected: false,
                                extBadge: "PDF",
                                extColor: LumenTheme.red,
                                name: model.t("Q4_产品路线图_终版.pdf", "Q4_Product_Roadmap_Final.pdf"),
                                meta: "~/Desktop · 1.8 MB"
                            )
                            miniFileRow(
                                checked: false,
                                selected: false,
                                extBadge: "XLS",
                                extColor: LumenTheme.green,
                                name: model.t("Q4_预算汇总表.xlsx", "Q4_Budget_Summary.xlsx"),
                                meta: "~/Documents/Finance · 640 KB"
                            )
                            Spacer(minLength: 0)
                        }
                        .padding(8)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

                        Rectangle()
                            .fill(stagePanelBorder)
                            .frame(width: 1)

                        // Right Inline PDF Preview Pane (`⌘Y`)
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 5) {
                                Image(systemName: "doc.richtext.fill")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(LumenTheme.amber)
                                Text(model.t("PDF 内嵌预览 · P.12", "Inline PDF · P.12"))
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                    .lineLimit(1)
                                Spacer(minLength: 2)
                                Text(model.t("本地", "Local"))
                                    .font(.system(size: 9, weight: .bold))
                                    .foregroundStyle(LumenTheme.green)
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1.5)
                                    .background(Capsule().fill(LumenTheme.green.opacity(0.14)))
                            }

                            VStack(alignment: .leading, spacing: 5) {
                                Text(model.t("Q4 核心经营摘要", "Q4 Executive Summary"))
                                    .font(.system(size: 10.5, weight: .bold))
                                    .foregroundStyle(LumenTheme.textPrimary)

                                HStack(spacing: 4) {
                                    RoundedRectangle(cornerRadius: 2)
                                        .fill(LumenTheme.amber)
                                        .frame(width: 3, height: 15)
                                    Text(model.t("季度营收同比增长 +38.4%", "Quarterly revenue grew +38.4% YoY"))
                                        .font(.system(size: 9.5, weight: .semibold))
                                        .foregroundStyle(LumenTheme.textPrimary)
                                        .lineLimit(1)
                                }
                                .padding(.horizontal, 6)
                                .padding(.vertical, 3)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(
                                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                                        .fill(LumenTheme.amber.opacity(0.14 + 0.10 * previewGlow))
                                )

                                RoundedRectangle(cornerRadius: 2)
                                    .fill(LumenTheme.textTertiary.opacity(0.26))
                                    .frame(height: 5)
                                RoundedRectangle(cornerRadius: 2)
                                    .fill(LumenTheme.textTertiary.opacity(0.20))
                                    .frame(width: 132, height: 5)

                                HStack(spacing: 4) {
                                    Text(model.t("毛利率提升 4.2%", "Gross margin +4.2%"))
                                        .font(.system(size: 9.5, weight: .medium))
                                        .foregroundStyle(LumenTheme.amber)
                                        .lineLimit(1)
                                }
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2.5)
                                .background(
                                    RoundedRectangle(cornerRadius: 4, style: .continuous)
                                        .fill(LumenTheme.amber.opacity(0.12))
                                )
                            }
                            .padding(8)
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                            .background(
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .fill(stageSubtleFill.opacity(0.75))
                            )
                        }
                        .padding(8)
                        .frame(width: compactMode ? 196 : 226)
                    }
                }
                .background(
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(stagePanelFill)
                        .shadow(color: Color.black.opacity(isDark ? 0.36 : 0.10), radius: 10, x: 0, y: 4)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .strokeBorder(stagePanelBorder, lineWidth: 1)
                )

                // Right External Drop Target Window (WeChat / Feishu / Browser Upload)
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 5) {
                        trafficLights
                        Spacer(minLength: 4)
                        Text(model.t("微信 / 网页上传", "Chat / Web Upload"))
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .lineLimit(1)
                    }

                    VStack(spacing: 7) {
                        Spacer(minLength: 0)

                        // Floating Multi-File Drag Stack + `+2` Count Pill
                        ZStack(alignment: .topTrailing) {
                            ZStack {
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .fill(stagePanelFill)
                                    .frame(width: 44, height: 44)
                                    .offset(x: -4, y: 3)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                                            .strokeBorder(LumenTheme.amber.opacity(0.35), lineWidth: 1)
                                            .offset(x: -4, y: 3)
                                    )
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .fill(stagePanelFill)
                                    .frame(width: 44, height: 44)
                                    .overlay(
                                        Image(systemName: "doc.on.doc.fill")
                                            .font(.system(size: 18, weight: .semibold))
                                            .foregroundStyle(LumenTheme.amber)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                                            .strokeBorder(LumenTheme.amber.opacity(0.75), lineWidth: 1.2)
                                    )
                            }

                            Text("2")
                                .font(.system(size: 10.5, weight: .bold, design: .rounded))
                                .foregroundStyle(Color.white)
                                .frame(width: 19, height: 19)
                                .background(Circle().fill(LumenTheme.primaryCtaFill))
                                .offset(x: 6, y: -6)
                        }
                        .offset(x: CGFloat((1.0 - dragProgress) * -26.0), y: CGFloat((1.0 - dragProgress) * 6.0))

                        Text(dragProgress >= 0.75
                             ? model.t("已拖入 2 个文件", "Dropped 2 files")
                             : model.t("多选直拖到此发送", "Drag files here"))
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(dragProgress >= 0.75 ? LumenTheme.green : LumenTheme.textPrimary)
                            .lineLimit(1)

                        Text(model.t("面板自动淡出让位", "Panel auto-fades out"))
                            .font(.system(size: 9.5))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .lineLimit(1)

                        Spacer(minLength: 0)
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .fill(dragProgress >= 0.75 ? LumenTheme.green.opacity(0.10) : LumenTheme.amber.opacity(0.08))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .strokeBorder(
                                dragProgress >= 0.75 ? LumenTheme.green.opacity(0.55) : LumenTheme.amber.opacity(0.45),
                                style: StrokeStyle(lineWidth: 1.25, dash: [5, 3])
                            )
                    )
                }
                .padding(10)
                .frame(width: compactMode ? 156 : 182)
                .background(
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(stagePanelFill)
                        .shadow(color: Color.black.opacity(isDark ? 0.32 : 0.09), radius: 8, x: 0, y: 3)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .strokeBorder(stagePanelBorder, lineWidth: 1)
                )
            }
        }
        .padding(compactMode ? 11 : 13)
    }

    private func miniFileRow(
        checked: Bool,
        selected: Bool,
        extBadge: String,
        extColor: Color,
        name: String,
        meta: String
    ) -> some View {
        HStack(spacing: 6) {
            Image(systemName: checked ? "checkmark.square.fill" : "square")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(checked ? LumenTheme.amber : LumenTheme.textTertiary)

            Text(extBadge)
                .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                .foregroundStyle(extColor)
                .padding(.horizontal, 4.5)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: 4, style: .continuous)
                        .fill(extColor.opacity(0.14))
                )

            VStack(alignment: .leading, spacing: 1) {
                Text(name)
                    .font(.system(size: 10.5, weight: selected ? .bold : .medium))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .lineLimit(1)
                Text(meta)
                    .font(.system(size: 9))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 5)
        .background(
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(selected ? LumenTheme.amber.opacity(isDark ? 0.20 : 0.14) : stageSubtleFill.opacity(0.5))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .strokeBorder(selected ? LumenTheme.amber.opacity(0.48) : Color.clear, lineWidth: 0.9)
        )
    }

    // MARK: - Card 2 Hero Stage: Window Ratio/Swap + Browser Tabs + Offline OCR & 90s Shield

    private func card2Stage(phase: Double) -> some View {
        let swapped = QuickTourShowcaseMetrics.isWindowSplitSwapped(phase: phase)
        let ocrY = QuickTourShowcaseMetrics.ocrScanProgress(phase: phase)

        return VStack(spacing: 10) {
            // Top Row: Left = `win 21` / `win swap` Window Tiling, Right = `tab github` Browser Tab Switcher
            HStack(spacing: 10) {
                // Top-Left: Window Tiling & Swap
                VStack(alignment: .leading, spacing: 7) {
                    HStack(spacing: 6) {
                        stageKeycapPill(swapped ? "win swap" : "win 21", highlighted: true)
                        Image(systemName: "arrow.left.arrow.right.circle.fill")
                            .font(.system(size: 12))
                            .foregroundStyle(LumenTheme.amber)
                        Text(swapped
                             ? model.t("左右双窗秒级互换", "Instant Slot Swap")
                             : model.t("2:1 黄金比例分屏", "2:1 Golden Ratio Split"))
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(1)
                        Spacer(minLength: 2)
                        Text("win restore")
                            .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                            .foregroundStyle(LumenTheme.textTertiary)
                    }

                    GeometryReader { geo in
                        let gap: CGFloat = 7
                        let usable = max(120, geo.size.width - gap)
                        let wideW = usable * 0.65
                        let narrowW = usable - wideW
                        HStack(spacing: gap) {
                            if !swapped {
                                miniTiledWindow(
                                    title: model.t("代码编辑器 · 2/3", "Code Editor · 2/3"),
                                    accent: LumenTheme.amber,
                                    icon: "chevron.left.forwardslash.chevron.right",
                                    width: wideW
                                )
                                miniTiledWindow(
                                    title: model.t("终端 · 1/3", "Terminal · 1/3"),
                                    accent: LumenTheme.infoBlue,
                                    icon: "terminal.fill",
                                    width: narrowW
                                )
                            } else {
                                miniTiledWindow(
                                    title: model.t("终端 · 1/3", "Terminal · 1/3"),
                                    accent: LumenTheme.infoBlue,
                                    icon: "terminal.fill",
                                    width: narrowW
                                )
                                miniTiledWindow(
                                    title: model.t("代码编辑器 · 2/3", "Code Editor · 2/3"),
                                    accent: LumenTheme.amber,
                                    icon: "chevron.left.forwardslash.chevron.right",
                                    width: wideW
                                )
                            }
                        }
                        .animation(.spring(response: 0.36, dampingFraction: 0.84), value: swapped)
                    }
                    .frame(maxHeight: .infinity)
                }
                .padding(10)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))

                // Top-Right: Zero-Extension Browser Tab Switcher (`tab github`)
                VStack(alignment: .leading, spacing: 7) {
                    HStack(spacing: 6) {
                        stageKeycapPill("tab github", highlighted: true)
                        Text(model.t("免插件切标签页", "Zero-Ext Tabs"))
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(1)
                        Spacer(minLength: 2)
                        HStack(spacing: 3) {
                            browserMiniPill("Edge", color: LumenTheme.infoBlue)
                            browserMiniPill("Chrome", color: LumenTheme.amber)
                            browserMiniPill("Safari", color: LumenTheme.green)
                        }
                    }

                    VStack(spacing: 5) {
                        HStack(spacing: 7) {
                            Image(systemName: "globe.badge.chevron.backward")
                                .font(.system(size: 11, weight: .bold))
                                .foregroundStyle(LumenTheme.amber)
                            VStack(alignment: .leading, spacing: 1) {
                                Text("PR #167 · Browser Tab Search")
                                    .font(.system(size: 10.5, weight: .bold))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                    .lineLimit(1)
                                Text(model.t("github.com · Edge · 回车秒切 ↵", "github.com · Edge · Enter to switch ↵"))
                                    .font(.system(size: 9))
                                    .foregroundStyle(LumenTheme.amber)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5.5)
                        .background(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .fill(LumenTheme.amber.opacity(isDark ? 0.20 : 0.14))
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .strokeBorder(LumenTheme.amber.opacity(0.45), lineWidth: 0.9)
                        )

                        HStack(spacing: 7) {
                            Image(systemName: "globe")
                                .font(.system(size: 10.5))
                                .foregroundStyle(LumenTheme.textSecondary)
                            Text(model.t("Rust 标准库文档 · Safari", "Rust Std Docs · Safari"))
                                .font(.system(size: 10))
                                .foregroundStyle(LumenTheme.textSecondary)
                                .lineLimit(1)
                            Spacer(minLength: 0)
                            Text(model.t("跳过无痕", "No Incognito"))
                                .font(.system(size: 8.5, weight: .semibold))
                                .foregroundStyle(LumenTheme.green)
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1.5)
                                .background(Capsule().fill(LumenTheme.green.opacity(0.14)))
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4.5)
                        .background(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(stageSubtleFill.opacity(0.55))
                        )
                    }
                    Spacer(minLength: 0)
                }
                .padding(10)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))
            }

            // Bottom Full-Width: `cb` Screenshot Offline Vision OCR + 90s Sensitive Auto-Expiry
            HStack(spacing: 12) {
                stageKeycapPill("cb", highlighted: true)

                // Screenshot card with animated amber OCR scan line
                GeometryReader { geo in
                    ZStack(alignment: .leading) {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(stageSubtleFill)

                        HStack(spacing: 7) {
                            Image(systemName: "viewfinder.rectangular")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(LumenTheme.amber)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(model.t("截图_登录验证.png", "Screenshot_OTP.png"))
                                    .font(.system(size: 9.5, weight: .medium))
                                    .foregroundStyle(LumenTheme.textSecondary)
                                    .lineLimit(1)
                                Text(model.t("验证码 839201", "Code 839201"))
                                    .font(.system(size: 12, weight: .bold, design: .monospaced))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                    .lineLimit(1)
                            }
                        }
                        .padding(.horizontal, 9)

                        // Glowing horizontal OCR laser scan beam
                        Rectangle()
                            .fill(
                                LinearGradient(
                                    colors: [LumenTheme.amber.opacity(0.0), LumenTheme.amber, LumenTheme.amber.opacity(0.0)],
                                    startPoint: .leading,
                                    endPoint: .trailing
                                )
                            )
                            .frame(height: 2.2)
                            .position(x: geo.size.width / 2, y: max(6, min(geo.size.height - 6, geo.size.height * ocrY)))
                    }
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(LumenTheme.amber.opacity(0.42), lineWidth: 1)
                    )
                }
                .frame(width: compactMode ? 170 : 196, height: 48)

                Image(systemName: "arrow.right")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(LumenTheme.amber)

                // Extracted OCR Result Pill
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 4) {
                        Image(systemName: "doc.on.clipboard.fill")
                            .font(.system(size: 10))
                            .foregroundStyle(LumenTheme.amber)
                        Text(model.t("离线 OCR 秒提文字", "Offline Vision OCR"))
                            .font(.system(size: 10, weight: .bold))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(1)
                    }
                    Text(model.t("已复制 \"839201\"", "Copied \"839201\""))
                        .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(LumenTheme.amber)
                        .lineLimit(1)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(LumenTheme.amber.opacity(0.12))
                )

                Spacer(minLength: 4)

                // 90s Sensitive Auto-Expiry Shield
                HStack(spacing: 7) {
                    Image(systemName: "checkmark.shield.fill")
                        .font(.system(size: 16))
                        .foregroundStyle(LumenTheme.green)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(model.t("90s 敏感自动过期", "90s Secret Auto-Expiry"))
                            .font(.system(size: 10.5, weight: .bold))
                            .foregroundStyle(LumenTheme.green)
                            .lineLimit(1)
                        Text(model.t("验证码与 API 密钥自动清除", "OTPs & API keys auto-purge"))
                            .font(.system(size: 9.5))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .lineLimit(1)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(LumenTheme.green.opacity(isDark ? 0.15 : 0.11))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(LumenTheme.green.opacity(0.35), lineWidth: 0.9)
                )
            }
            .padding(.horizontal, 11)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
            .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))
        }
        .padding(compactMode ? 11 : 13)
    }

    private func miniTiledWindow(title: String, accent: Color, icon: String, width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                trafficLights
                Spacer(minLength: 2)
                Image(systemName: icon)
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(accent)
            }
            Spacer(minLength: 0)
            Text(title)
                .font(.system(size: 10, weight: .bold))
                .foregroundStyle(LumenTheme.textPrimary)
                .lineLimit(1)
        }
        .padding(8)
        .frame(width: width)
        .frame(maxHeight: .infinity)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(accent.opacity(isDark ? 0.18 : 0.13))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(accent.opacity(0.50), lineWidth: 1.1)
        )
    }

    private func browserMiniPill(_ label: String, color: Color) -> some View {
        Text(label)
            .font(.system(size: 8.5, weight: .bold))
            .foregroundStyle(color)
            .padding(.horizontal, 5)
            .padding(.vertical, 1.5)
            .background(Capsule().fill(color.opacity(0.14)))
    }

    // MARK: - Card 3 Hero Stage: Offline Image Search + Scoped Cited AI Q&A + 5-Category `?` Palette

    private func card3Stage(phase: Double) -> some View {
        let activeCat = QuickTourShowcaseMetrics.activePaletteCategoryIndex(phase: phase)

        return HStack(spacing: 11) {
            // Left Column: `img 鹿` 2x3 Offline Visual Photo Grid
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    stageKeycapPill(model.t("img 鹿", "img deer"), highlighted: true)
                    Spacer(minLength: 4)
                    Text(model.t("100% 离线 · 15ms", "100% Offline · 15ms"))
                        .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(LumenTheme.green)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(LumenTheme.green.opacity(0.14)))
                }

                let tiles: [(icon: String, label: String, score: String, c1: Color, c2: Color, selected: Bool)] = [
                    ("sparkles", model.t("林间小鹿.jpg", "Forest_Deer.jpg"), "98%",
                     Color(red: 0.85, green: 0.54, blue: 0.18), Color(red: 0.55, green: 0.32, blue: 0.12), true),
                    ("sun.horizon.fill", model.t("奈良晨光.heic", "Nara_Dawn.heic"), "95%",
                     Color(red: 0.78, green: 0.44, blue: 0.22), Color(red: 0.36, green: 0.48, blue: 0.34), false),
                    ("tree.fill", model.t("秋日鹿影.png", "Autumn_Park.png"), "91%",
                     Color(red: 0.25, green: 0.56, blue: 0.38), Color(red: 0.16, green: 0.34, blue: 0.26), false),
                    ("mountain.2.fill", model.t("雪山草甸.jpg", "Alpine_Meadow.jpg"), "86%",
                     Color(red: 0.26, green: 0.49, blue: 0.76), Color(red: 0.18, green: 0.30, blue: 0.52), false),
                    ("leaf.fill", model.t("金秋落叶.jpg", "Golden_Leaves.jpg"), "84%",
                     Color(red: 0.79, green: 0.49, blue: 0.16), Color(red: 0.56, green: 0.26, blue: 0.14), false),
                    ("camera.macro", model.t("自然特写.heic", "Nature_Macro.heic"), "81%",
                     Color(red: 0.34, green: 0.52, blue: 0.58), Color(red: 0.20, green: 0.32, blue: 0.38), false),
                ]

                LazyVGrid(
                    columns: [
                        GridItem(.flexible(), spacing: 6),
                        GridItem(.flexible(), spacing: 6),
                        GridItem(.flexible(), spacing: 6),
                    ],
                    spacing: 6
                ) {
                    ForEach(Array(tiles.enumerated()), id: \.offset) { _, tile in
                        ZStack(alignment: .bottomLeading) {
                            LinearGradient(colors: [tile.c1, tile.c2], startPoint: .topLeading, endPoint: .bottomTrailing)

                            Image(systemName: tile.icon)
                                .font(.system(size: 18, weight: .semibold))
                                .foregroundStyle(Color.white.opacity(0.88))
                                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
                                .offset(y: -5)

                            HStack(spacing: 3) {
                                Text(tile.label)
                                    .font(.system(size: 8.5, weight: .semibold))
                                    .foregroundStyle(Color.white)
                                    .lineLimit(1)
                                Spacer(minLength: 1)
                                Text(tile.score)
                                    .font(.system(size: 8, weight: .bold, design: .monospaced))
                                    .foregroundStyle(Color.white.opacity(0.95))
                            }
                            .padding(.horizontal, 5)
                            .padding(.vertical, 3)
                            .background(Color.black.opacity(0.42))
                        }
                        .frame(height: compactMode ? 76 : 88)
                        .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .strokeBorder(tile.selected ? LumenTheme.amber : Color.white.opacity(0.18), lineWidth: tile.selected ? 2 : 0.75)
                        )
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(width: compactMode ? 300 : 346)
            .frame(maxHeight: .infinity)
            .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
            .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))

            // Right Column: Top = Scoped Directory Cited AI Q&A, Bottom = `?` 5-Category Command Palette
            VStack(spacing: 10) {
                // Top-Right: `Tab -> ~/Documents + ai` Cited Q&A
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 5) {
                        stageKeycapPill("Tab ⇥", highlighted: false)
                        HStack(spacing: 3) {
                            Image(systemName: "folder.fill")
                                .font(.system(size: 9.5))
                            Text("~/Documents")
                                .font(.system(size: 10, weight: .semibold, design: .monospaced))
                        }
                        .foregroundStyle(LumenTheme.infoBlue)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2.5)
                        .background(Capsule().fill(LumenTheme.infoBlue.opacity(0.14)))

                        stageKeycapPill(model.t("ai 总结营收", "ai revenue"), highlighted: true)
                        Spacer(minLength: 0)
                    }

                    VStack(alignment: .leading, spacing: 5) {
                        Text(model.t("根据本机文档检索：2026 Q4 营收同比增长 38.4%，企业订阅续费率达 96%。",
                                     "From local docs: 2026 Q4 revenue grew 38.4% YoY with 96% enterprise renewal."))
                            .font(.system(size: 10.5, weight: .medium))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)

                        HStack(spacing: 6) {
                            HStack(spacing: 4) {
                                Image(systemName: "doc.text.magnifyingglass")
                                    .font(.system(size: 9.5))
                                Text(model.t("[1] Q4财务报告.pdf · P.12", "[1] Q4_Report.pdf · P.12"))
                                    .font(.system(size: 9.5, weight: .bold))
                            }
                            .foregroundStyle(LumenTheme.amber)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2.5)
                            .background(Capsule().fill(LumenTheme.amber.opacity(0.15)))

                            Text(model.t("点击直达原文档页码", "Click to jump to page"))
                                .font(.system(size: 9))
                                .foregroundStyle(LumenTheme.textTertiary)
                                .lineLimit(1)
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(stageSubtleFill.opacity(0.75)))
                }
                .padding(10)
                .frame(maxWidth: .infinity)
                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))

                // Bottom-Right: `?` 5-Category Command Palette
                VStack(alignment: .leading, spacing: 7) {
                    HStack(spacing: 6) {
                        stageKeycapPill("?", highlighted: true)
                        Text(model.t("五大分类命令速查面板", "5-Category Command Palette"))
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(LumenTheme.textPrimary)
                            .lineLimit(1)
                        Spacer(minLength: 2)
                        Text(model.t("回车即填前缀 ↵", "Enter to prefill ↵"))
                            .font(.system(size: 9.5, weight: .semibold))
                            .foregroundStyle(LumenTheme.amber)
                    }

                    let categories: [(icon: String, name: String, sample: String, accent: Color)] = [
                        ("magnifyingglass", model.t("搜索", "Search"), "s:>10mb", LumenTheme.amber),
                        ("rectangle.split.2x1", model.t("分屏", "Window"), "win 21", LumenTheme.infoBlue),
                        ("doc.on.clipboard", model.t("剪贴板", "Clipboard"), "cb", LumenTheme.green),
                        ("sparkles", "AI", "ai / img", Color(red: 0.68, green: 0.44, blue: 0.92)),
                        ("globe", model.t("标签页", "Tabs"), "tab", Color(red: 0.88, green: 0.44, blue: 0.36)),
                    ]

                    HStack(spacing: 5) {
                        ForEach(Array(categories.enumerated()), id: \.offset) { idx, cat in
                            let selected = idx == activeCat
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 3) {
                                    Image(systemName: cat.icon)
                                        .font(.system(size: 9, weight: .bold))
                                    Text(cat.name)
                                        .font(.system(size: 9.5, weight: .bold))
                                        .lineLimit(1)
                                }
                                .foregroundStyle(selected ? cat.accent : LumenTheme.textPrimary)

                                Text(cat.sample)
                                    .font(.system(size: 8.5, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(selected ? cat.accent : LumenTheme.textTertiary)
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 6)
                            .padding(.vertical, 6)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .fill(selected ? cat.accent.opacity(isDark ? 0.22 : 0.14) : stageSubtleFill.opacity(0.65))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .strokeBorder(selected ? cat.accent.opacity(0.6) : Color.clear, lineWidth: 1)
                            )
                        }
                    }

                    let activePreview: (cmd: String, desc: String) = {
                        switch activeCat {
                        case 0: return ("report s:>10mb ext:pdf", model.t("按大小与类型毫秒精筛文件", "Filter files by size & type"))
                        case 1: return ("win 21  /  win swap", model.t("2:1 黄金分屏或互换双窗", "2:1 ratio split or swap windows"))
                        case 2: return ("cb  →  离线 OCR", model.t("搜历史记录、识别截图文字", "Search history & offline OCR"))
                        case 3: return ("img 鹿  /  ai 总结", model.t("离线以文搜图与本地文档问答", "Offline photo search & local AI"))
                        default: return ("tab github", model.t("免插件直切已打开浏览器标签", "Jump straight to open browser tab"))
                        }
                    }()
                    HStack(spacing: 7) {
                        Text(verbatim: activePreview.cmd)
                            .font(.system(size: 10, weight: .bold, design: .monospaced))
                            .foregroundStyle(categories[activeCat].accent)
                            .lineLimit(1)
                        Text("→")
                            .font(.system(size: 10, weight: .bold))
                            .foregroundStyle(LumenTheme.textTertiary)
                        Text(activePreview.desc)
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                        Text("↵")
                            .font(.system(size: 10, weight: .bold, design: .monospaced))
                            .foregroundStyle(categories[activeCat].accent)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1.5)
                            .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(categories[activeCat].accent.opacity(0.14)))
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 6)
                    .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(stageSubtleFill.opacity(0.75)))
                    Spacer(minLength: 0)
                }
                .padding(10)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(stagePanelFill))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(stagePanelBorder, lineWidth: 1))
            }
        }
        .padding(compactMode ? 11 : 13)
    }

    // MARK: - Zone 2: Bottom 3-Column Feature Takeaway Strip

    private var takeawayStrip: some View {
        let items = currentTakeaways
        return HStack(alignment: .top, spacing: compactMode ? 9 : 11) {
            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 6) {
                        Text(verbatim: item.badge)
                            .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(LumenTheme.amber)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2.5)
                            .background(
                                RoundedRectangle(cornerRadius: 5, style: .continuous)
                                    .fill(LumenTheme.amber.opacity(0.13))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 5, style: .continuous)
                                    .strokeBorder(LumenTheme.amber.opacity(0.30), lineWidth: 0.75)
                            )

                        Spacer(minLength: 4)

                        if let prefix = item.tryPrefix, let onTryCommand {
                            Button(model.t("试一试", "Try")) {
                                onTryCommand(prefix)
                            }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .controlSize(.mini)
                        }
                    }

                    Text(item.title)
                        .font(.system(size: 12, weight: .bold))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .lineLimit(1)

                    Text(item.detail)
                        .font(.system(size: 10.5))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, 11)
                .padding(.vertical, 9)
                .frame(maxWidth: .infinity, minHeight: compactMode ? 84 : 88, alignment: .topLeading)
                .background(
                    RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                        .fill(LumenTheme.cardBackground)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                        .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: contrast == .increased ? 1.25 : 1)
                )
            }
        }
    }

    private struct TakeawayItem {
        let badge: String
        let title: String
        let detail: String
        let tryPrefix: String?
    }

    private var currentTakeaways: [TakeawayItem] {
        switch tourState.cardIndex {
        case 0:
            return [
                TakeawayItem(
                    badge: hotKeyLabel,
                    title: model.t("毫秒全盘与拼音检索", "Sub-ms Global & Pinyin Search"),
                    detail: model.t("文件名、应用、文档正文与汇率计算即输即得。",
                                    "Files, apps, document text, math, and FX rates as you type."),
                    tryPrefix: ""
                ),
                TakeawayItem(
                    badge: previewLabel,
                    title: model.t("即时内嵌预览", "Rich Inline Preview"),
                    detail: model.t("秒开 PDF / Office / 代码高亮，零云盘后台误下载。",
                                    "Preview PDF, Office, and code inline with zero cloud auto-downloads."),
                    tryPrefix: "ext:pdf "
                ),
                TakeawayItem(
                    badge: model.t("⌘点选直拖", "Multi-Drag"),
                    title: model.t("多选直拖外部应用", "Multi-File Drag Out"),
                    detail: model.t("勾选多份文件或截图，一把拖入微信、飞书或浏览器。",
                                    "Select multiple files or clips and drag straight into chat or browsers."),
                    tryPrefix: "ext:png "
                ),
            ]
        case 1:
            return [
                TakeawayItem(
                    badge: "win 21",
                    title: model.t("智能比例分屏与互换", "Ratio Split & Window Swap"),
                    detail: model.t("win 21 黄金分屏，win swap 互换，win restore 撤销。",
                                    "win 21 ratio split, win swap slots, and win restore undo."),
                    tryPrefix: "win 21"
                ),
                TakeawayItem(
                    badge: "tab",
                    title: model.t("免插件切浏览器标签", "Zero-Extension Browser Tabs"),
                    detail: model.t("直连 Safari / Chrome / Edge / Arc，自动跳过无痕窗口。",
                                    "Switch Safari, Chrome, Edge, and Arc tabs — incognito skipped."),
                    tryPrefix: "tab "
                ),
                TakeawayItem(
                    badge: "cb",
                    title: model.t("离线截图 OCR 与防泄密", "Offline OCR & 90s Expiry"),
                    detail: model.t("本机提取剪贴板图片文字；验证码与密钥 90s 自动清除。",
                                    "Extract text offline from image clips; OTPs & keys expire in 90s."),
                    tryPrefix: "cb "
                ),
            ]
        default:
            return [
                TakeawayItem(
                    badge: "img",
                    title: model.t("离线语义以文搜图", "Offline Visual Photo Search"),
                    detail: model.t("按画面描述秒搜本机照片与截图，全程离线不上传。",
                                    "Find local photos by natural scene description 100% offline."),
                    tryPrefix: "img "
                ),
                TakeawayItem(
                    badge: "Tab + ai",
                    title: model.t("目录穿透与引用问答", "Scoped Cited AI Q&A"),
                    detail: model.t("对文件夹按 Tab 限定范围，输入 ai 总结并附页码引用。",
                                    "Press Tab on a folder + ai for answers citing exact PDF pages."),
                    tryPrefix: "ai "
                ),
                TakeawayItem(
                    badge: "?",
                    title: model.t("五大分类命令面板", "5-Category Command Palette"),
                    detail: model.t("输入 ? 浏览全部命令与示例，回车即填。",
                                    "Type ? to browse all 5 groups and Enter to prefill."),
                    tryPrefix: "?"
                ),
            ]
        }
    }

    // MARK: - Shared Mini Chrome Primitives

    private var trafficLights: some View {
        HStack(spacing: 4) {
            Circle().fill(Color(red: 1.0, green: 0.37, blue: 0.34)).frame(width: 7, height: 7)
            Circle().fill(Color(red: 0.99, green: 0.74, blue: 0.18)).frame(width: 7, height: 7)
            Circle().fill(Color(red: 0.16, green: 0.78, blue: 0.25)).frame(width: 7, height: 7)
        }
        .accessibilityHidden(true)
    }

    private func stageKeycapPill(_ label: String, highlighted: Bool) -> some View {
        Text(verbatim: label)
            .font(.system(size: 10, weight: .bold, design: .monospaced))
            .foregroundStyle(highlighted ? Color.white : LumenTheme.amber)
            .padding(.horizontal, 7)
            .padding(.vertical, 2.5)
            .background(
                RoundedRectangle(cornerRadius: 5.5, style: .continuous)
                    .fill(highlighted ? LumenTheme.primaryCtaFill : LumenTheme.amber.opacity(0.14))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 5.5, style: .continuous)
                    .strokeBorder(LumenTheme.amber.opacity(highlighted ? 0.85 : 0.35), lineWidth: 0.8)
            )
    }
}

// MARK: - Standalone 860x580 Quick Tour Sheet & Automated Visual QA Snapshot Renderer

@MainActor
struct QuickTourStandaloneContainerView: View {
    @ObservedObject var model: Launcher
    @Binding var tourState: QuickTourState
    var onTryCommand: ((String) -> Void)?
    var onClose: () -> Void
    var staticPhase: Double? = nil
    var brandIconOverride: NSImage? = nil

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(nsImage: brandIconOverride ?? Self.resolvedBrandIcon())
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 38, height: 38)
                    .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(model.tr("onboarding.tour_title"))
                        .font(.system(size: 17, weight: .bold))
                        .foregroundStyle(LumenTheme.textPrimary)
                    Text(model.t(
                        "一眼看懂核心效率动作：\(model.hotKey?.label ?? "⌥Space") 唤出 · \(model.keybindings.label(for: .toggleInlinePreview) ?? "⌘Y") 预览 · Tab 进目录 · win 21 分屏 · ? 命令速查",
                        "Core workflows at a glance: \(model.hotKey?.label ?? "⌥Space") summon · \(model.keybindings.label(for: .toggleInlinePreview) ?? "⌘Y") preview · Tab scope · win 21 split · ? palette"
                    ))
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineLimit(1)
                }
                Spacer()
            }
            .padding(.horizontal, 24)
            .padding(.top, 26)
            .padding(.bottom, 12)

            LumenSettingsHairline()

            QuickTourShowcaseView(
                model: model,
                tourState: $tourState,
                onTryCommand: onTryCommand,
                staticPhase: staticPhase,
                compactMode: false
            )
            .padding(.horizontal, 24)
            .padding(.vertical, 16)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

            LumenSettingsHairline()

            HStack(spacing: 10) {
                Button(model.t("跳过", "Skip")) {
                    tourState.skip()
                    onClose()
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .accessibilityIdentifier("quick-tour-skip")

                Spacer()

                Text(model.t("← / → 切换卡片 · Esc 关闭", "← / → Switch Cards · Esc Close"))
                    .font(.system(size: 11))
                    .foregroundStyle(LumenTheme.textTertiary)

                Spacer()

                if !tourState.isFirstCard {
                    Button(model.t("上一张", "Previous")) {
                        withAnimation(LumenMotion.selectionSpring()) {
                            tourState.previous()
                        }
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                }

                if !tourState.isLastCard {
                    Button(model.t("下一张", "Next")) {
                        withAnimation(LumenMotion.selectionSpring()) {
                            tourState.next()
                        }
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("quick-tour-next")
                } else {
                    Button(model.t("完成", "Done")) {
                        tourState.next()
                        onClose()
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("quick-tour-done")
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 13)
        }
        .background(LumenTheme.canvasBackground)
        .frame(width: 860, height: 580)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("quick-tour-window")
    }

    static func resolvedBrandIcon() -> NSImage {
        if Bundle.main.bundleURL.pathExtension == "app" {
            return NSApp.applicationIconImage
        }
        let repoIcon = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
            .appendingPathComponent("app/Assets/Lumen-1024.png")
        if let loaded = NSImage(contentsOf: repoIcon) {
            return loaded
        }
        return NSApp.applicationIconImage
    }
}

/// Renders all 3 Quick Tour cards in Light and Dark appearances (`860x580 @2x`) via `ImageRenderer`
/// when `LUMEN_RENDER_TOUR_PREVIEW_DIR` is specified for automated visual verification.
@MainActor
enum QuickTourPreviewRenderer {
    static let windowSize = CGSize(width: 860, height: 580)
    static let expectedFileNames = [
        "card1_light.png", "card2_light.png", "card3_light.png",
        "card1_dark.png", "card2_dark.png", "card3_dark.png",
    ]

    @discardableResult
    static func exportAllCards(
        to directory: URL,
        model: Launcher,
        staticPhase: Double = QuickTourShowcaseMetrics.defaultSnapshotPhase,
        scale: CGFloat = 2.0
    ) throws -> [URL] {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let brandIcon = QuickTourStandaloneContainerView.resolvedBrandIcon()
        let savedAppAppearance = NSApp?.appearance
        defer { NSApp?.appearance = savedAppAppearance }

        var written: [URL] = []
        let schemes: [(ColorScheme, NSAppearance.Name, String)] = [
            (.light, .aqua, "light"),
            (.dark, .darkAqua, "dark"),
        ]

        for (scheme, appearanceName, suffix) in schemes {
            guard let nsAppearance = NSAppearance(named: appearanceName) else { continue }
            NSApp?.appearance = nsAppearance

            for cardIdx in 0..<QuickTourState.totalCards {
                var state = QuickTourState()
                state.selectCard(cardIdx)
                let view = QuickTourStandaloneContainerView(
                    model: model,
                    tourState: .constant(state),
                    onTryCommand: { _ in },
                    onClose: {},
                    staticPhase: staticPhase,
                    brandIconOverride: brandIcon
                )
                .environment(\.colorScheme, scheme)

                var renderedCG: CGImage?
                nsAppearance.performAsCurrentDrawingAppearance {
                    let renderer = ImageRenderer(content: view)
                    renderer.scale = scale
                    renderer.proposedSize = ProposedViewSize(width: windowSize.width, height: windowSize.height)
                    renderedCG = renderer.cgImage
                }

                guard let cgImage = renderedCG else {
                    throw NSError(
                        domain: "QuickTourPreviewRenderer",
                        code: 1,
                        userInfo: [NSLocalizedDescriptionKey: "ImageRenderer returned nil CGImage for card \(cardIdx + 1) (\(suffix))"]
                    )
                }

                let pngData = NSMutableData()
                guard let dest = CGImageDestinationCreateWithData(
                    pngData,
                    UTType.png.identifier as CFString,
                    1,
                    nil
                ) else {
                    throw NSError(
                        domain: "QuickTourPreviewRenderer",
                        code: 2,
                        userInfo: [NSLocalizedDescriptionKey: "CGImageDestinationCreateWithData failed"]
                    )
                }
                CGImageDestinationAddImage(dest, cgImage, nil)
                guard CGImageDestinationFinalize(dest) else {
                    throw NSError(
                        domain: "QuickTourPreviewRenderer",
                        code: 3,
                        userInfo: [NSLocalizedDescriptionKey: "CGImageDestinationFinalize failed"]
                    )
                }

                let outURL = directory.appendingPathComponent("card\(cardIdx + 1)_\(suffix).png")
                try (pngData as Data).write(to: outURL, options: .atomic)
                written.append(outURL)
            }
        }
        return written
    }
}
