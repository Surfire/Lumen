import AppKit
import Foundation
import SwiftUI

// MARK: - Settings Locale Environment

private struct LumenSettingsZhKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    var lumenSettingsZh: Bool {
        get { self[LumenSettingsZhKey.self] }
        set { self[LumenSettingsZhKey.self] = newValue }
    }
}

// MARK: - Shared Catalog Schema (lumen-domain::settings_catalog)

enum SettingsCatalogTab: String, Codable, Equatable, Hashable, Sendable {
    case general
    case index
    case ai
    case quicklinks
    case snippets
    case scripts
    case about

    var page: SettingsPage {
        switch self {
        case .general: return .general
        case .index: return .index
        case .ai: return .translation
        case .quicklinks: return .quicklinks
        case .snippets: return .snippets
        case .scripts: return .scripts
        case .about: return .advanced
        }
    }

    func badgeTitle(zh: Bool) -> String {
        switch self {
        case .general: return zh ? "通用" : "General"
        case .index: return zh ? "索引" : "Index"
        case .ai: return zh ? "AI 与模型" : "AI & Models"
        case .quicklinks: return zh ? "快捷链接" : "Quicklinks"
        case .snippets: return zh ? "常用短语" : "Snippets"
        case .scripts: return zh ? "脚本与指令" : "Scripts"
        case .about: return zh ? "状态与关于" : "Status & About"
        }
    }
}

enum SettingsCatalogExpandTarget: String, Codable, Equatable, Hashable, Sendable {
    case panelKeybindings = "panel_keybindings"
    case systemPermissions = "system_permissions"
    case advancedMaintenance = "advanced_maintenance"
    case localEmbeddingEngine = "local_embedding_engine"
}

struct SettingsCatalogEntry: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let tab: SettingsCatalogTab
    let anchor_id: String
    let expand_target: SettingsCatalogExpandTarget?
    let title_zh: String
    let title_en: String
    let summary_zh: String
    let summary_en: String
    let keywords: [String]
    let help_id: String?

    func title(zh: Bool) -> String { zh ? title_zh : title_en }
    func summary(zh: Bool) -> String { zh ? summary_zh : summary_en }
}

struct SettingsHelpTopic: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let title_zh: String
    let title_en: String
    let body_zh: String
    let body_en: String
    let tip_zh: String?
    let tip_en: String?

    func title(zh: Bool) -> String { zh ? title_zh : title_en }
    func body(zh: Bool) -> String { zh ? body_zh : body_en }
    func tip(zh: Bool) -> String? { zh ? tip_zh : tip_en }
}

private struct SettingsCatalogSnapshotPayload: Codable {
    let items: [SettingsCatalogEntry]
    let help: [SettingsHelpTopic]
}

private struct SettingsCatalogFFIReply<T: Decodable>: Decodable {
    let result: T?
    let error: String?
}

private struct SettingsCatalogSearchPayload: Decodable {
    let items: [SettingsCatalogEntry]
}

// MARK: - Config-Time Catalog Store (Loaded Once on First Settings Open)

final class SettingsCatalogStore: @unchecked Sendable {
    static let shared = SettingsCatalogStore(platform: "macos")

    let items: [SettingsCatalogEntry]
    let helpTopics: [SettingsHelpTopic]
    let helpByID: [String: SettingsHelpTopic]

    init(platform: String = "macos") {
        let payload = Self.loadSnapshotViaFFI(platform: platform)
        self.items = payload?.items ?? []
        self.helpTopics = payload?.help ?? []
        var map: [String: SettingsHelpTopic] = [:]
        for topic in self.helpTopics {
            map[topic.id] = topic
        }
        self.helpByID = map
    }

    func help(for id: String) -> SettingsHelpTopic? {
        helpByID[id]
    }

    /// Instant O(N) in-memory multi-token AND scorer mirroring `lumen_domain::settings_catalog::search_entries`.
    func search(_ query: String) -> [SettingsCatalogEntry] {
        let tokens = query
            .split(whereSeparator: { $0.isWhitespace })
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
            .filter { !$0.isEmpty }
        guard !tokens.isEmpty else { return [] }

        var scored: [(Int, Int, SettingsCatalogEntry)] = []
        scored.reserveCapacity(items.count)
        for (idx, item) in items.enumerated() {
            if let score = Self.score(entry: item, tokens: tokens) {
                scored.append((score, idx, item))
            }
        }
        scored.sort { lhs, rhs in
            if lhs.0 != rhs.0 { return lhs.0 > rhs.0 }
            return lhs.1 < rhs.1
        }
        return scored.map(\.2)
    }

    private static func score(entry: SettingsCatalogEntry, tokens: [String]) -> Int? {
        let titleZh = entry.title_zh.lowercased()
        let titleEn = entry.title_en.lowercased()
        let summaryZh = entry.summary_zh.lowercased()
        let summaryEn = entry.summary_en.lowercased()
        let keywords = entry.keywords.map { $0.lowercased() }

        var total = 0
        for tok in tokens {
            var best = 0
            if titleZh == tok || titleEn == tok {
                best = max(best, 120)
            } else if titleZh.hasPrefix(tok) || titleEn.hasPrefix(tok) {
                best = max(best, 100)
            } else if titleZh.contains(tok) || titleEn.contains(tok) {
                best = max(best, 85)
            }

            for kw in keywords {
                if kw == tok {
                    best = max(best, 95)
                } else if kw.hasPrefix(tok) {
                    best = max(best, 78)
                } else if tok.utf8.count >= 2 && kw.contains(tok) {
                    best = max(best, 60)
                }
            }

            if summaryZh.contains(tok) || summaryEn.contains(tok) {
                best = max(best, 45)
            }

            if best == 0 {
                return nil
            }
            total += best
        }
        return total
    }

    static func ffiSearch(_ query: String, platform: String = "macos") -> [SettingsCatalogEntry] {
        let request: [String: Any] = [
            "op": "search",
            "platform": platform,
            "query": query,
        ]
        guard let decoded: SettingsCatalogSearchPayload = callFFI(request: request) else {
            return []
        }
        return decoded.items
    }

    private static func loadSnapshotViaFFI(platform: String) -> SettingsCatalogSnapshotPayload? {
        callFFI(request: ["op": "snapshot", "platform": platform])
    }

    private static func callFFI<T: Decodable>(request: [String: Any]) -> T? {
        guard var data = try? JSONSerialization.data(withJSONObject: request) else { return nil }
        data.append(0)
        let replyString: String? = data.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: CChar.self).baseAddress else { return nil }
            guard let ptr = lumen_domain_settings_catalog_json(base) else { return nil }
            defer { lumen_string_free(ptr) }
            return String(cString: ptr)
        }
        guard let replyData = replyString?.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(SettingsCatalogFFIReply<T>.self, from: replyData) else {
            return nil
        }
        return envelope.result
    }
}

// MARK: - Inline Contextual `?` Help Button & Popover

struct SettingsHelpButton: View {
    let helpID: String
    @Environment(\.lumenSettingsZh) private var zh
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var showPopover = false
    @State private var hovering = false

    var body: some View {
        if let topic = SettingsCatalogStore.shared.help(for: helpID) {
            Button {
                showPopover.toggle()
            } label: {
                Image(systemName: (hovering || showPopover) ? "questionmark.circle.fill" : "questionmark.circle")
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle((hovering || showPopover) ? LumenTheme.amber : LumenTheme.textTertiary)
                    .frame(width: 16, height: 16)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .onHover { if hovering != $0 { hovering = $0 } }
            .help(topic.title(zh: zh))
            .accessibilityLabel(zh ? "说明：\(topic.title(zh: true))" : "Help: \(topic.title(zh: false))")
            .accessibilityIdentifier("settings.help.\(helpID)")
            .popover(isPresented: $showPopover, arrowEdge: .bottom) {
                SettingsHelpPopoverContent(topic: topic, zh: zh, contrast: contrast)
            }
        }
    }
}

private struct SettingsHelpPopoverContent: View {
    let topic: SettingsHelpTopic
    let zh: Bool
    let contrast: ColorSchemeContrast

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack(alignment: .top, spacing: 6) {
                Image(systemName: "questionmark.circle.fill")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(LumenTheme.amber)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                Text(topic.title(zh: zh))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Text(topic.body(zh: zh))
                .font(.system(size: 12))
                .foregroundStyle(LumenTheme.textSecondary)
                .lineSpacing(2.5)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

            if let tip = topic.tip(zh: zh), !tip.isEmpty {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "lightbulb.fill")
                        .font(.system(size: 10.5))
                        .foregroundStyle(LumenTheme.amber)
                        .padding(.top, 2)
                        .accessibilityHidden(true)
                    Text(tip)
                        .font(.system(size: 11.5))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .lineSpacing(2)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                .padding(.horizontal, 9)
                .padding(.vertical, 7)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(LumenTheme.amber.opacity(0.08))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(
                            LumenTheme.amber.opacity(contrast == .increased ? 0.55 : 0.24),
                            lineWidth: contrast == .increased ? 1 : 0.75
                        )
                )
            }
        }
        .padding(14)
        .frame(width: 292, alignment: .leading)
    }
}

// MARK: - Search Scroll Anchor & Highlight Flash Modifier

struct SettingsSearchAnchorModifier: ViewModifier {
    let anchorID: String
    let highlightedAnchorID: String?
    var cornerRadius: CGFloat = LumenTheme.cornerLG

    private var isHighlighted: Bool { highlightedAnchorID == anchorID }

    func body(content: Content) -> some View {
        content
            .id(anchorID)
            .overlay {
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .fill(LumenTheme.amber.opacity(isHighlighted ? 0.06 : 0))
                    .overlay(
                        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                            .strokeBorder(LumenTheme.amber.opacity(isHighlighted ? 0.88 : 0), lineWidth: 2)
                    )
                    .allowsHitTesting(false)
                    .animation(LumenMotion.quickFade(), value: isHighlighted)
            }
    }
}

extension View {
    func settingsSearchAnchor(
        _ anchorID: String,
        highlighted: String?,
        cornerRadius: CGFloat = LumenTheme.cornerLG
    ) -> some View {
        modifier(SettingsSearchAnchorModifier(
            anchorID: anchorID,
            highlightedAnchorID: highlighted,
            cornerRadius: cornerRadius
        ))
    }
}
