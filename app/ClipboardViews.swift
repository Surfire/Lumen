import AppKit
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

@MainActor
struct ClipboardHistoryView: View {
    static let height: CGFloat = 320

    @ObservedObject var commands: LauncherCommands
    @ObservedObject var clipboard: ClipboardManager
    let chinese: Bool
    var density: PanelDensity = .standard
    let select: (Int64) -> Void
    var onRowClick: ((Int64, Int, NSEvent.ModifierFlags) -> Void)? = nil
    var onSelectFilter: ((ClipboardFilterKind) -> Void)? = nil
    var onSelectSort: ((SearchSortOrder) -> Void)? = nil
    let copy: () -> Void
    let openSettings: () -> Void
    /// Optional hook for opening a full-size preview of an image or file clip.
    var onOpenPreview: ((ClipboardItem) -> Void)? = nil
    /// Opens Snippet settings (optionally prefilled with a clip's text).
    var onOpenSnippets: ((String?) -> Void)? = nil
    /// On-demand offline OCR action for image clips (`#168`).
    var onExtractImageOCR: ((ClipboardItem) async -> ClipboardImageOCR.Outcome)? = nil
    var onDragDropSucceeded: () -> Void = {}
    @State private var mergeTask: Task<Void, Never>?

    private var layoutMetrics: PanelLayoutMetrics {
        PanelGeometry.metrics(density: density)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Label(t("剪贴板历史", "Clipboard History"), systemImage: "clipboard").font(.headline)
                Spacer()
                if !commands.clipboardRows.isEmpty {
                    Button(commands.clipboardMultiSelect ? t("完成", "Done") : t("多选", "Select")) {
                        commands.toggleClipboardMultiSelect()
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("clipboard-toggle-multiselect")
                }
                Button(t("管理短语…", "Manage Snippets…")) {
                    onOpenSnippets?(nil)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("clipboard-manage-snippets")
                if !clipboard.enabled && !commands.clipboardRows.isEmpty {
                    Button(t("开启剪贴板历史", "Enable Clipboard History")) {
                        clipboard.setEnabled(true)
                    }
                    .buttonStyle(.borderless)
                }
            }
            .padding(.horizontal, 16).padding(.top, 7).padding(.bottom, 5)
            filterBar
            if clipboard.failed {
                Text(t("无法访问剪贴板历史。", "Could not access clipboard history."))
                    .font(.callout).foregroundStyle(.secondary).padding(.horizontal, 16)
            }
            if commands.clipboardRows.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text(emptyMessage).font(.callout).foregroundStyle(.secondary)
                    if !clipboard.enabled {
                        HStack(spacing: 10) {
                            Button(t("开启剪贴板历史", "Enable Clipboard History")) {
                                clipboard.setEnabled(true)
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                            Button(t("剪贴板设置…", "Clipboard Settings…"), action: openSettings)
                                .buttonStyle(.borderless)
                                .controlSize(.small)
                        }
                    }
                }
                .padding(16)
                Spacer(minLength: 0)
            } else {
                Divider()
                HStack(spacing: 0) {
                    rows.frame(maxWidth: .infinity)
                    Divider()
                    let selection = commands.selectedClips
                    if selection.count > 1 {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(t("已选 \(selection.count) 项", "\(selection.count) selected")).font(.headline)
                            if selection.allSatisfy({ $0.text != nil }) {
                                LauncherScrollableText(text: selection.compactMap(\.text).joined(separator: "\n"),
                                                       label: t("剪贴板预览", "Clipboard Preview"),
                                                       identifier: "clipboard-text-preview")
                                    .frame(maxHeight: .infinity)
                            } else {
                                ScrollView {
                                    LazyVStack(alignment: .leading, spacing: 8) {
                                        ForEach(selection) { clip in
                                            if let text = clip.text ?? clip.filePath {
                                                Text(verbatim: text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                            } else {
                                                ClipboardSelectionImage(clipboard: clipboard, id: clip.id)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        .padding(12)
                        .frame(width: layoutMetrics.clipboardPreviewPaneWidth)
                    } else if let item = selection.first ?? commands.selectedClipboardItem {
                        ClipboardItemPreview(item: item, commands: commands, clipboard: clipboard, chinese: chinese,
                                             select: select, copy: copy,
                                             onOpenPreview: onOpenPreview,
                                             onSaveAsSnippet: { onOpenSnippets?($0) },
                                             onExtractImageOCR: onExtractImageOCR,
                                             onDragDropSucceeded: onDragDropSucceeded)
                            .id(item.id)
                            .frame(width: layoutMetrics.clipboardPreviewPaneWidth)
                    }
                }
                if commands.clipboardMultiSelect || commands.selectedClips.count > 1 {
                    Divider()
                    batchToolbar
                }
            }
        }
        .onDisappear {
            mergeTask?.cancel()
            mergeTask = nil
            commands.setMergingClipboard(false)
        }
    }

    private var filterBar: some View {
        let activeFilter = commands.clipboardEffectiveFilter
        return HStack(spacing: density == .compact ? 5 : 6) {
            ForEach(ClipboardFilterKind.allCases, id: \.self) { kind in
                let active = activeFilter == kind
                Button {
                    if let onSelectFilter {
                        onSelectFilter(kind)
                    } else {
                        commands.setClipboardFilterKind(kind, items: clipboard.items)
                    }
                } label: {
                    Text(filterLabel(for: kind))
                        .font(.system(size: density == .compact ? 11 : 11.5, weight: active ? .semibold : .medium))
                        .foregroundStyle(active ? LumenTheme.amber : LumenTheme.textSecondary)
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, density == .compact ? 7 : 9)
                        .padding(.vertical, 3)
                        .background(
                            active ? LumenTheme.amber.opacity(0.16) : Color.primary.opacity(0.05),
                            in: Capsule()
                        )
                        .overlay(
                            Capsule()
                                .strokeBorder(active ? LumenTheme.amber.opacity(0.45) : Color.clear, lineWidth: 0.75)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(active ? .isSelected : [])
                .accessibilityIdentifier("clipboard-filter-\(kind.rawValue)")
            }
            Spacer(minLength: 4)
            if let backfill = clipboard.backfillStatus, backfill.total > 0 {
                HStack(spacing: 4) {
                    ProgressView()
                        .controlSize(.mini)
                        .scaleEffect(0.62)
                        .frame(width: 10, height: 10)
                    Text(t("语义索引 \(backfill.indexed)/\(backfill.total)…", "Indexing \(backfill.indexed)/\(backfill.total)…"))
                        .font(.system(size: density == .compact ? 10 : 10.5, weight: .medium).monospacedDigit())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(Color.primary.opacity(0.05), in: Capsule())
                .accessibilityIdentifier("clipboard-backfill-pill")
            }
            Text(t("Tab 切换", "Tab"))
                .font(.system(size: 10, weight: .regular, design: .monospaced))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .accessibilityHidden(true)
            clipboardSortPill
        }
        .padding(.horizontal, 16)
        .frame(height: 26)
        .padding(.bottom, 4)
    }

    private static let clipboardUISortOptions: [SearchSortOrder] = [.relevance, .timeDesc, .timeAsc]

    private var clipboardSortPill: some View {
        let activeSort = commands.clipboardEffectiveSort
        let activeLocale: LumenLocale = chinese ? .zhHans : L10n.current
        return Menu {
            ForEach(Self.clipboardUISortOptions, id: \.self) { order in
                Button {
                    if let onSelectSort {
                        onSelectSort(order)
                    } else {
                        commands.setClipboardSortOrder(order, items: clipboard.items)
                    }
                } label: {
                    if activeSort == order {
                        Label(clipboardSortLabel(for: order, locale: activeLocale), systemImage: "checkmark")
                    } else {
                        Text(clipboardSortLabel(for: order, locale: activeLocale))
                    }
                }
            }
        } label: {
            HStack(spacing: 3) {
                Image(systemName: "arrow.up.arrow.down")
                    .font(.system(size: 9.5, weight: .semibold))
                Text(clipboardSortLabel(for: activeSort, locale: activeLocale))
                    .font(.system(size: density == .compact ? 10.5 : 11, weight: activeSort.isExplicit ? .semibold : .medium))
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
            }
            .foregroundStyle(activeSort.isExplicit ? LumenTheme.amber : LumenTheme.textSecondary)
            .padding(.horizontal, density == .compact ? 6.5 : 8)
            .padding(.vertical, 3)
            .background(
                activeSort.isExplicit ? LumenTheme.amber.opacity(0.16) : Color.primary.opacity(0.05),
                in: Capsule()
            )
            .overlay(
                Capsule()
                    .strokeBorder(activeSort.isExplicit ? LumenTheme.amber.opacity(0.45) : Color.clear, lineWidth: 0.75)
            )
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(L10n.t("clipboard.sort.aria", locale: activeLocale))
        .accessibilityIdentifier("clipboard-sort-menu")
    }

    private func clipboardSortLabel(for sort: SearchSortOrder, locale: LumenLocale) -> String {
        switch sort {
        case .relevance: return L10n.t("clipboard.sort.default", locale: locale)
        case .timeDesc: return L10n.t("clipboard.sort.newest", locale: locale)
        case .timeAsc: return L10n.t("clipboard.sort.oldest", locale: locale)
        case .sizeDesc: return L10n.t("sort.pill.size_desc", locale: locale)
        case .sizeAsc: return L10n.t("sort.pill.size_asc", locale: locale)
        }
    }

    private func filterLabel(for kind: ClipboardFilterKind) -> String {
        switch kind {
        case .all: return t("全部", "All")
        case .text: return t("文本", "Text")
        case .image: return t("图片", "Image")
        case .file: return t("文件", "File")
        case .pinned: return t("置顶", "Pinned")
        }
    }

    private var emptyMessage: String {
        if !clipboard.items.isEmpty { return t("没有匹配的记录。", "No matching clips.") }
        return clipboard.enabled
            ? t("暂无记录。复制文本、图片或文件后会出现在这里。", "No clips yet. Text, images, or files you copy will appear here.")
            : t("剪贴板记录已关闭。", "Clipboard capture is off.")
    }

    private var rows: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(commands.clipboardRows) { item in
                        let selected = commands.effectiveSelectedClipIDs.contains(item.id)
                        let focused = commands.clipboardSelection == item.id
                        let order = commands.clipboardMultiSelect ? commands.selectionOrder(for: item.id) : nil
                        let sourceIcon = clipboard.sourceAppIcon(forBundleID: item.sourceBundleID)
                        let sourceTooltip = item.sourceAppName ?? item.sourceBundleID ?? t("未知来源", "Unknown source")
                        let match = commands.clipboardMatches[item.id]
                        let matchExcerpt = match?.excerpt?.trimmingCharacters(in: .whitespacesAndNewlines)
                        let hasExcerpt = matchExcerpt?.isEmpty == false
                        let baseRowHeight = item.isImage ? layoutMetrics.clipboardImageRowHeight : layoutMetrics.clipboardRowHeight
                        let rowHeight = hasExcerpt ? max(baseRowHeight, density == .compact ? 42 : 46) : baseRowHeight
                        HStack(spacing: density == .compact ? 7 : 9) {
                            if commands.clipboardMultiSelect {
                                if let order {
                                    Text("\(order)")
                                        .font(.system(size: 10, weight: .semibold, design: .rounded))
                                        .foregroundStyle(.white)
                                        .frame(width: 18, height: 18)
                                        .background(LumenTheme.amber, in: Circle())
                                        .accessibilityHidden(true)
                                } else {
                                    Image(systemName: "circle")
                                        .font(.system(size: 14))
                                        .foregroundStyle(.secondary)
                                        .frame(width: 18, height: 18)
                                        .accessibilityHidden(true)
                                }
                            }
                            if let path = item.filePath {
                                if let sourceIcon {
                                    Image(nsImage: sourceIcon)
                                        .resizable()
                                        .interpolation(.high)
                                        .frame(width: 20, height: 20)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                } else {
                                    Image(nsImage: Self.typeIcon(path))
                                        .resizable()
                                        .frame(width: 20, height: 20)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                }
                                VStack(alignment: .leading, spacing: 0) {
                                    Text(verbatim: (path as NSString).lastPathComponent).lineLimit(1)
                                    if let matchExcerpt, !matchExcerpt.isEmpty {
                                        Text(verbatim: matchExcerpt).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                                    } else {
                                        Text(t("文件", "File")).font(.caption2).foregroundStyle(.secondary)
                                    }
                                }
                            } else if item.isImage {
                                if let sourceIcon {
                                    Image(nsImage: sourceIcon)
                                        .resizable()
                                        .interpolation(.high)
                                        .frame(width: 20, height: 20)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                } else {
                                    Image(systemName: "photo")
                                        .frame(width: 20)
                                        .foregroundStyle(.secondary)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                }
                                ClipboardRowThumbnail(
                                    clipboard: clipboard,
                                    id: item.id,
                                    width: density == .compact ? 28 : 32,
                                    height: density == .compact ? 20 : 22
                                )
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(verbatim: imageRowLabel(for: item))
                                        .lineLimit(1)
                                    if let matchExcerpt, !matchExcerpt.isEmpty {
                                        Text(verbatim: matchExcerpt)
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                }
                            } else {
                                if let sourceIcon {
                                    Image(nsImage: sourceIcon)
                                        .resizable()
                                        .interpolation(.high)
                                        .frame(width: 20, height: 20)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                } else {
                                    Image(systemName: "text.alignleft")
                                        .frame(width: 20)
                                        .foregroundStyle(.secondary)
                                        .help(sourceTooltip)
                                        .accessibilityHidden(true)
                                }
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(verbatim: item.text.map { String($0.drop(while: \.isWhitespace).prefix(120)) } ?? "")
                                        .lineLimit(1)
                                    if let matchExcerpt, !matchExcerpt.isEmpty {
                                        Text(verbatim: matchExcerpt)
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                }
                            }
                            Spacer(minLength: 0)
                            if let match, match.matchKind.showsBadge {
                                ClipboardMatchBadge(kind: match.matchKind, chinese: chinese)
                                    .layoutPriority(1)
                            }
                            if item.isExpiringSensitive {
                                ClipboardExpiringBadge(chinese: chinese)
                                    .layoutPriority(1)
                            }
                            if let alias = item.alias, !alias.isEmpty {
                                ClipboardAliasBadge(alias: alias)
                                    .layoutPriority(1)
                            }
                            if item.pinned { Image(systemName: "pin.fill").foregroundStyle(.secondary) }
                        }
                        .padding(.horizontal, 8).frame(height: rowHeight)
                        .background(
                            (order != nil || selected)
                                ? LumenTheme.amber.opacity(order != nil ? 0.22 : 0.17)
                                : ((commands.clipboardMultiSelect && focused) ? Color.primary.opacity(0.06) : .clear),
                            in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous)
                        )
                        .contentShape(Rectangle())
                        .fileDragSource(
                            isEnabled: item.isFile || item.isImage,
                            resolveURLs: { [weak commands = self.commands, weak clipboard = self.clipboard] in
                                guard let commands, let clipboard else { return [] }
                                return FileDragSession.resolveClipboardDragURLs(
                                    primaryItem: item,
                                    selectedClips: commands.selectedClips,
                                    imageLoader: { try? clipboard.store.image(id: $0) }
                                )
                            },
                            onDropSucceeded: onDragDropSucceeded
                        )
                        .overlay {
                            ClipboardRowClickView { clickCount, modifiers in
                                clickRow(item.id, clickCount: clickCount, modifiers: modifiers)
                            }
                            .accessibilityHidden(true)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(selected ? .isSelected : [])
                        .accessibilityAction { select(item.id) }
                        .accessibilityAction(named: Text(t("粘贴", "Paste"))) {
                            select(item.id)
                            copy()
                        }
                        .id(item.id)
                    }
                }
                .padding(8)
            }
            .onChange(of: commands.clipboardSelection, initial: true) { _, id in
                if let id { proxy.scrollTo(id) }
            }
        }
    }

    /// Type-based icon: no filesystem access, so cloud-only paths are never touched.
    static func typeIcon(_ path: String) -> NSImage {
        let ext = (path as NSString).pathExtension.lowercased()
        return NSWorkspace.shared.icon(for: UTType(filenameExtension: ext) ?? .data)
    }

    private var batchToolbar: some View {
        let selectedCount = commands.selectedClips.count
        let textIDs = commands.selectedClipboardTextIDs
        return HStack(spacing: 8) {
            Text(t("已选 \(selectedCount) 项", "\(selectedCount) selected"))
                .font(.caption.weight(.medium))
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("clipboard-batch-count")

            Picker(t("分隔符", "Separator"), selection: $commands.clipboardMergeSeparator) {
                Text(t("换行", "Newline")).tag(ClipboardMergeSeparator.newline)
                Text(t("空行", "Blank Line")).tag(ClipboardMergeSeparator.blankLine)
                Text(t("空格", "Space")).tag(ClipboardMergeSeparator.space)
                Text(t("逗号", "Comma")).tag(ClipboardMergeSeparator.comma)
            }
            .labelsHidden()
            .controlSize(.small)
            .fixedSize()
            .accessibilityIdentifier("clipboard-merge-separator")

            Spacer(minLength: 4)

            Button(t("合并并复制", "Merge & Copy")) {
                guard mergeTask == nil, !commands.isMergingClipboard, textIDs.count >= 2 else { return }
                let separator = commands.clipboardMergeSeparator.rawValue
                let expectedGeneration = clipboard.clearGeneration
                commands.setMergingClipboard(true)
                mergeTask = Task { @MainActor in
                    defer {
                        mergeTask = nil
                        commands.setMergingClipboard(false)
                    }
                    let merged = await clipboard.mergeItems(
                        ids: textIDs,
                        separator: separator,
                        copyMerged: true
                    )
                    guard !Task.isCancelled,
                          clipboard.clearGeneration == expectedGeneration,
                          let merged else { return }
                    commands.exitClipboardMultiSelect()
                    commands.updateClipboard(clipboard.items)
                    select(merged.id)
                }
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
            .disabled(textIDs.count < 2 || commands.isMergingClipboard || mergeTask != nil)
            .accessibilityIdentifier("clipboard-merge-copy")

            Button(t("删除所选", "Delete Selected"), role: .destructive) {
                let ids = commands.effectiveSelectedClipIDs
                clipboard.requestDeletion(ids)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(selectedCount == 0)
            .accessibilityIdentifier("clipboard-batch-delete")

            Button(t("完成", "Done")) {
                commands.exitClipboardMultiSelect()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityIdentifier("clipboard-batch-done")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
    }

    private func clickRow(_ id: Int64, clickCount: Int, modifiers: NSEvent.ModifierFlags) {
        if let onRowClick {
            onRowClick(id, clickCount, modifiers)
        } else if commands.clipboardMultiSelect {
            commands.toggleClipboardSelected(id)
        } else {
            select(id)
        }
        if !commands.clipboardMultiSelect,
           modifiers.intersection([.control, .command, .shift]).isEmpty,
           clickCount == 2 {
            copy()
        }
    }

    private func imageRowLabel(for item: ClipboardItem) -> String {
        if let appName = item.sourceAppName?.trimmingCharacters(in: .whitespacesAndNewlines), !appName.isEmpty {
            return t("图片 · \(appName)", "Image · \(appName)")
        }
        return t("图片", "Image")
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}

@MainActor
private struct ClipboardRowThumbnail: View {
    let clipboard: ClipboardManager
    let id: Int64
    let width: CGFloat
    let height: CGFloat
    @State private var thumbnail: NSImage?

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 4, style: .continuous)
                .fill(LumenTheme.wellBackground)
            if let thumbnail {
                Image(nsImage: thumbnail)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFill()
                    .frame(width: width, height: height)
                    .clipped()
            } else {
                Image(systemName: "photo")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: width, height: height)
        .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 4, style: .continuous)
                .strokeBorder(LumenTheme.cardBorder, lineWidth: 0.75)
        )
        .accessibilityHidden(true)
        .task(id: id) {
            thumbnail = await clipboard.loadThumbnail(id: id)
        }
    }
}

@MainActor
private struct ClipboardRowClickView: NSViewRepresentable {
    let onClick: (Int, NSEvent.ModifierFlags) -> Void

    func makeNSView(context: Context) -> ClipboardRowClickTarget { ClipboardRowClickTarget() }
    func updateNSView(_ view: ClipboardRowClickTarget, context: Context) { view.onClick = onClick }
}

final class ClipboardRowClickTarget: NSView {
    var onClick: ((Int, NSEvent.ModifierFlags) -> Void)?

    override var mouseDownCanMoveWindow: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDown(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {
        if bounds.contains(convert(event.locationInWindow, from: nil)) {
            onClick?(event.clickCount, event.modifierFlags)
        }
    }
}

@MainActor
private struct ClipboardSelectionImage: View {
    let clipboard: ClipboardManager
    let id: Int64
    @State private var thumbnail: NSImage?

    var body: some View {
        Group {
            if let thumbnail {
                Image(nsImage: thumbnail).resizable().scaledToFit()
            } else {
                Image(systemName: "photo")
            }
        }
        .task(id: id) { thumbnail = await clipboard.loadThumbnail(id: id) }
    }
}

private struct ClipboardAliasBadge: View {
    let alias: String

    var body: some View {
        Text(verbatim: alias)
            .font(.system(size: 10.5, weight: .medium, design: .monospaced))
            .foregroundStyle(LumenTheme.textSecondary)
            .lineLimit(1)
            .truncationMode(.tail)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(LumenTheme.wellBackground, in: Capsule())
    }
}

private struct ClipboardExpiringBadge: View {
    let chinese: Bool

    var body: some View {
        HStack(spacing: 3) {
            Image(systemName: "timer")
                .font(.system(size: 9, weight: .semibold))
                .accessibilityHidden(true)
            Text(L10n.t("clipboard.badge.expiring", locale: chinese ? .zhHans : L10n.current))
                .font(.system(size: 10, weight: .medium))
                .lineLimit(1)
        }
        .foregroundStyle(LumenTheme.amber)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(LumenTheme.amber.opacity(0.12), in: Capsule())
        .accessibilityIdentifier("clipboard-expiring-badge")
    }
}

private struct ClipboardMatchBadge: View {
    let kind: ClipboardMatchKind
    let chinese: Bool

    private var title: String {
        switch kind {
        case .body: return L10n.pick("正文", "Body", chinese: chinese)
        case .ocr: return L10n.pick("图内文字", "OCR", chinese: chinese)
        case .fileBody: return L10n.pick("文件正文", "File", chinese: chinese)
        case .semanticText: return L10n.pick("语义", "Semantic", chinese: chinese)
        case .semanticImage: return L10n.pick("搜图", "Visual", chinese: chinese)
        case .exact, .fuzzy: return ""
        }
    }

    private var tint: Color {
        switch kind {
        case .body: return LumenTheme.textSecondary
        case .ocr: return LumenTheme.amber
        case .fileBody: return Color.accentColor
        case .semanticText: return Color.purple
        case .semanticImage: return Color.teal
        case .exact, .fuzzy: return LumenTheme.textSecondary
        }
    }

    var body: some View {
        Text(verbatim: title)
            .font(.system(size: 9.5, weight: .medium))
            .foregroundStyle(tint)
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 5.5)
            .padding(.vertical, 1.5)
            .background(tint.opacity(0.12), in: Capsule())
            .accessibilityIdentifier("clipboard-match-badge-\(kind.rawValue)")
    }
}

@MainActor
private struct ClipboardItemPreview: View {
    let item: ClipboardItem
    @ObservedObject var commands: LauncherCommands
    let clipboard: ClipboardManager
    let chinese: Bool
    let select: (Int64) -> Void
    let copy: () -> Void
    var onOpenPreview: ((ClipboardItem) -> Void)? = nil
    var onSaveAsSnippet: ((String) -> Void)? = nil
    var onExtractImageOCR: ((ClipboardItem) async -> ClipboardImageOCR.Outcome)? = nil
    var onDragDropSucceeded: () -> Void = {}
    @State private var thumbnail: NSImage?
    @State private var loadingThumbnail = true
    @State private var imageCaption: String?
    @State private var filePreview: ClipboardFilePreviewResult?
    @State private var saveEditTask: Task<Void, Never>?
    @State private var ocrTask: Task<Void, Never>?
    @State private var ocrRunning = false
    @State private var ocrFeedbackText: String?
    @State private var ocrFeedbackIsError = false
    @State private var ocrSectionExpanded = true
    @FocusState private var isEditorFocused: Bool

    private var isEditableText: Bool { item.text != nil && item.filePath == nil }
    private var isEditing: Bool { isEditableText && commands.editingClipboardID == item.id }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(item.isFile ? t("文件", "File") : (item.isImage ? t("图片", "Image") : t("文本", "Text"))).font(.headline)
                if item.isExpiringSensitive {
                    ClipboardExpiringBadge(chinese: chinese)
                }
                if let alias = item.alias, !alias.isEmpty {
                    ClipboardAliasBadge(alias: alias)
                }
                Spacer()
                Text(item.capturedAt, format: .dateTime.month().day().hour().minute())
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack(spacing: 5) {
                if let sourceIcon = clipboard.sourceAppIcon(forBundleID: item.sourceBundleID) {
                    Image(nsImage: sourceIcon)
                        .resizable()
                        .interpolation(.high)
                        .frame(width: 16, height: 16)
                        .accessibilityHidden(true)
                }
                Text(verbatim: item.sourceAppName ?? item.sourceBundleID ?? t("未知来源", "Unknown source"))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            .help(item.sourceBundleID ?? "")
            if let match = commands.clipboardMatches[item.id],
               match.matchKind.showsBadge,
               let excerpt = match.excerpt?.trimmingCharacters(in: .whitespacesAndNewlines),
               !excerpt.isEmpty {
                HStack(alignment: .top, spacing: 6) {
                    ClipboardMatchBadge(kind: match.matchKind, chinese: chinese)
                    Text(verbatim: excerpt)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(LumenTheme.wellBackground, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
            if isEditing {
                VStack(alignment: .leading, spacing: 6) {
                    TextEditor(text: $commands.editingClipboardDraft)
                        .font(.system(size: 12.5))
                        .scrollContentBackground(.hidden)
                        .padding(6)
                        .background(LumenTheme.inputBackground, in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous)
                                .strokeBorder(LumenTheme.cardBorder, lineWidth: 1)
                        )
                        .frame(maxHeight: .infinity)
                        .focused($isEditorFocused)
                        .accessibilityLabel(t("编辑剪贴板文本", "Edit Clipboard Text"))
                        .accessibilityIdentifier("clipboard-edit-textarea")
                        .onAppear { isEditorFocused = true }
                    if let error = commands.editingClipboardError {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(LumenTheme.red)
                    }
                }
            } else if let text = item.text {
                LauncherScrollableText(text: text, label: t("剪贴板预览", "Clipboard Preview"),
                                       identifier: "clipboard-text-preview")
                    .frame(maxHeight: .infinity)
            } else if let path = item.filePath {
                filePreviewBody(path)
                    .fileDragSource(
                        isEnabled: true,
                        resolveURLs: { [weak commands = self.commands, weak clipboard = self.clipboard] in
                            guard let commands, let clipboard else { return [] }
                            return FileDragSession.resolveClipboardDragURLs(
                                primaryItem: item,
                                selectedClips: commands.selectedClips,
                                imageLoader: { try? clipboard.store.image(id: $0) }
                            )
                        },
                        onDropSucceeded: onDragDropSucceeded
                    )
            } else {
                VStack(spacing: 4) {
                    Group {
                        if let thumbnail {
                            Image(nsImage: thumbnail).resizable().interpolation(.high).scaledToFit()
                                .clipShape(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                                    .strokeBorder(LumenTheme.cardBorder, lineWidth: 0.75))
                                .accessibilityLabel(t("图片预览", "Image Preview"))
                        } else if !loadingThumbnail {
                            Text(t("无法预览", "Preview unavailable")).foregroundStyle(.secondary)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    if let imageCaption {
                        Text(verbatim: imageCaption).font(.caption).foregroundStyle(.secondary)
                    }
                    if let ocrFeedbackText {
                        Text(verbatim: ocrFeedbackText)
                            .font(.caption)
                            .foregroundStyle(ocrFeedbackIsError ? LumenTheme.amber : LumenTheme.green)
                            .lineLimit(1)
                            .accessibilityIdentifier("clipboard-ocr-status")
                    }
                    if let persistedOCR = item.ocrText?.trimmingCharacters(in: .whitespacesAndNewlines),
                       !persistedOCR.isEmpty {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 4) {
                                Button {
                                    ocrSectionExpanded.toggle()
                                } label: {
                                    HStack(spacing: 3) {
                                        Image(systemName: ocrSectionExpanded ? "chevron.down" : "chevron.right")
                                            .font(.system(size: 9, weight: .semibold))
                                        Text(t("图内文字", "Recognized Text"))
                                            .font(.system(size: 10.5, weight: .medium))
                                    }
                                    .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                                Spacer(minLength: 4)
                                Button(t("复制文字", "Copy Text")) {
                                    if ClipboardManager.writeInternalString(persistedOCR, to: clipboard.pasteboard) {
                                        ocrFeedbackIsError = false
                                        ocrFeedbackText = L10n.t("clipboard.ocr.success", locale: chinese ? .zhHans : L10n.current)
                                    }
                                }
                                .buttonStyle(.borderless)
                                .font(.system(size: 10.5))
                                .accessibilityIdentifier("clipboard-image-ocr-copy")
                            }
                            if ocrSectionExpanded {
                                ScrollView {
                                    Text(verbatim: persistedOCR)
                                        .font(.system(size: 11))
                                        .foregroundStyle(LumenTheme.textSecondary)
                                        .textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .frame(maxHeight: 62)
                            }
                        }
                        .padding(.horizontal, 7)
                        .padding(.vertical, 5)
                        .background(LumenTheme.wellBackground, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        .accessibilityIdentifier("clipboard-image-ocr-preview")
                    }
                }
                .contentShape(Rectangle())
                .fileDragSource(
                    isEnabled: true,
                    resolveURLs: { [weak commands = self.commands, weak clipboard = self.clipboard] in
                        guard let commands, let clipboard else { return [] }
                        return FileDragSession.resolveClipboardDragURLs(
                            primaryItem: item,
                            selectedClips: commands.selectedClips,
                            imageLoader: { try? clipboard.store.image(id: $0) }
                        )
                    },
                    onDropSucceeded: onDragDropSucceeded
                )
                .task {
                    thumbnail = await clipboard.loadThumbnail(id: item.id)
                    loadingThumbnail = false
                    // Upgrade the 240 px thumbnail to a crisp preview sized for this pane.
                    if let full = await Self.loadFullImage(store: clipboard.store, id: item.id) {
                        thumbnail = NSImage(cgImage: full.cgImage,
                                            size: NSSize(width: full.cgImage.width, height: full.cgImage.height))
                        imageCaption = full.caption
                    }
                }
            }
            if isEditing {
                HStack(spacing: 6) {
                    Button(t("保存", "Save"), action: saveEdit)
                        .buttonStyle(.borderedProminent)
                        .disabled(commands.isSavingClipboardEdit || saveEditTask != nil || commands.editingClipboardDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("clipboard-edit-save")
                    Button(t("取消", "Cancel")) {
                        saveEditTask?.cancel()
                        saveEditTask = nil
                        commands.cancelClipboardEdit()
                    }
                    .accessibilityIdentifier("clipboard-edit-cancel")
                    Spacer()
                    Text("⌘↩")
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                }
                .controlSize(.small)
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 5) {
                        previewActionButtons
                    }
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 6) {
                            Button(t("复制", "Copy"), action: copy)
                            if isEditableText {
                                Button(t("编辑", "Edit")) { commands.beginClipboardEdit(item) }
                                    .accessibilityIdentifier("clipboard-edit-button")
                            }
                            if item.isImage, onExtractImageOCR != nil {
                                ocrButton
                            }
                            if item.text == nil, let onOpenPreview {
                                Button(t("预览", "Preview")) { onOpenPreview(item) }
                            }
                            Button(item.pinned ? t("取消固定", "Unpin") : t("固定", "Pin")) { clipboard.togglePin(id: item.id) }
                            Button(t("删除", "Delete"), role: .destructive) { clipboard.requestDeletion([item.id]) }
                        }
                        if let text = item.text, let onSaveAsSnippet {
                            Button(t("存为短语…", "Save as Snippet…")) {
                                onSaveAsSnippet(text)
                            }
                            .accessibilityIdentifier("clipboard-save-as-snippet")
                        }
                    }
                }
                .controlSize(.small)
            }
        }
        .padding(12)
        .onChange(of: isEditing) { _, editing in
            isEditorFocused = editing
            if !editing {
                saveEditTask?.cancel()
                saveEditTask = nil
            }
        }
        .onDisappear {
            saveEditTask?.cancel()
            saveEditTask = nil
            ocrTask?.cancel()
            ocrTask = nil
            ocrRunning = false
            commands.setSavingClipboardEdit(false)
        }
    }

    @ViewBuilder private var previewActionButtons: some View {
        Button(t("复制", "Copy"), action: copy)
        if isEditableText {
            Button(t("编辑", "Edit")) { commands.beginClipboardEdit(item) }
                .accessibilityIdentifier("clipboard-edit-button")
        }
        if let text = item.text, let onSaveAsSnippet {
            Button(t("存为短语…", "Save as Snippet…")) {
                onSaveAsSnippet(text)
            }
            .accessibilityIdentifier("clipboard-save-as-snippet")
        }
        if item.isImage, onExtractImageOCR != nil {
            ocrButton
        }
        if item.text == nil, let onOpenPreview {
            Button(t("预览", "Preview")) { onOpenPreview(item) }
        }
        Button(item.pinned ? t("取消固定", "Unpin") : t("固定", "Pin")) { clipboard.togglePin(id: item.id) }
        Button(t("删除", "Delete"), role: .destructive) { clipboard.requestDeletion([item.id]) }
    }

    private var ocrButton: some View {
        Button {
            guard !ocrRunning, let onExtractImageOCR else { return }
            ocrRunning = true
            ocrFeedbackText = nil
            let targetItem = item
            ocrTask = Task { @MainActor in
                defer {
                    ocrRunning = false
                    ocrTask = nil
                }
                let outcome = await onExtractImageOCR(targetItem)
                guard !Task.isCancelled else { return }
                let loc: LumenLocale = chinese ? .zhHans : L10n.current
                switch outcome {
                case .text:
                    ocrFeedbackIsError = false
                    ocrFeedbackText = L10n.t("clipboard.ocr.success", locale: loc)
                case .empty:
                    ocrFeedbackIsError = true
                    ocrFeedbackText = L10n.t("clipboard.ocr.empty", locale: loc)
                case .failed:
                    ocrFeedbackIsError = true
                    ocrFeedbackText = L10n.t("clipboard.ocr.failed", locale: loc)
                }
            }
        } label: {
            if ocrRunning {
                ProgressView().controlSize(.mini)
            } else {
                Text(L10n.t("clipboard.action.ocr", locale: chinese ? .zhHans : L10n.current))
            }
        }
        .disabled(ocrRunning)
        .accessibilityIdentifier("clipboard-ocr-button")
    }

    private func saveEdit() {
        guard saveEditTask == nil, !commands.isSavingClipboardEdit else { return }
        let draft = commands.editingClipboardDraft
        guard !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            commands.setClipboardEditError(t("内容不能为空。", "Text cannot be empty."))
            return
        }
        let targetID = item.id
        let expectedGeneration = clipboard.clearGeneration
        commands.setSavingClipboardEdit(true)
        saveEditTask = Task { @MainActor in
            defer {
                saveEditTask = nil
                commands.setSavingClipboardEdit(false)
            }
            let updated = await clipboard.updateText(id: targetID, text: draft)
            guard !Task.isCancelled,
                  clipboard.clearGeneration == expectedGeneration,
                  commands.editingClipboardID == targetID else { return }
            if updated {
                commands.cancelClipboardEdit()
                commands.updateClipboard(clipboard.items)
                select(targetID)
            } else {
                commands.setClipboardEditError(t("无法保存更改。", "Could not save changes."))
            }
        }
    }

    @ViewBuilder private func filePreviewBody(_ path: String) -> some View {
        let url = URL(fileURLWithPath: path)
        VStack(alignment: .leading, spacing: 6) {
            Group {
                switch filePreview {
                case nil:
                    ProgressView().controlSize(.small)
                case .image(let image, let sizeLabel, _)?:
                    VStack(spacing: 4) {
                        Image(nsImage: image).resizable().interpolation(.high).scaledToFit()
                            .clipShape(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                                .strokeBorder(LumenTheme.cardBorder, lineWidth: 0.75))
                            .accessibilityLabel(t("图片预览", "Image Preview"))
                        Text(verbatim: sizeLabel).font(.caption).foregroundStyle(.secondary)
                    }
                case .text(let text, let isCode, _)?:
                    ScrollView {
                        Text(verbatim: text)
                            .font(isCode ? .system(size: 11.5, design: .monospaced) : .callout)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityLabel(isCode ? t("代码预览", "Code preview") : t("文本预览", "Text preview"))
                case .thumbnail(let image, let typeName, _)?:
                    VStack(spacing: 4) {
                        Image(nsImage: image ?? ClipboardHistoryView.typeIcon(path)).resizable().interpolation(.high)
                            .scaledToFit().frame(maxHeight: 160)
                        Text(verbatim: typeName).font(.caption).foregroundStyle(.secondary)
                    }
                case .cloudPlaceholder?:
                    notice("icloud.and.arrow.down", t("文件仍在云端，未下载，无法预览", "This file is cloud-only and has not been downloaded"))
                case .missing?:
                    notice("doc.questionmark", t("文件已移动、被删除或无法访问", "The file was moved, deleted, or could not be accessed"))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            Text(verbatim: path).font(.caption).foregroundStyle(.secondary)
                .lineLimit(2).truncationMode(.middle).textSelection(.enabled)
            if let size = fileSize {
                Text(verbatim: ByteCountFormatter.string(fromByteCount: size, countStyle: .file))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .task(id: path) {
            filePreview = await MacPreviewRenderer.clipboardFilePreview(at: url)
        }
    }

    private func notice(_ symbol: String, _ message: String) -> some View {
        VStack(spacing: 6) {
            Image(systemName: symbol).font(.title2)
            Text(message).font(.callout).multilineTextAlignment(.center)
        }
        .foregroundStyle(.secondary)
    }

    private var fileSize: Int64? {
        switch filePreview {
        case .image(_, _, let bytes)?, .text(_, _, let bytes)?, .thumbnail(_, _, let bytes)?: return bytes > 0 ? bytes : nil
        default: return nil
        }
    }

    nonisolated private static func loadFullImage(store: ClipboardStore, id: Int64) async -> (cgImage: CGImage, caption: String)? {
        await Task.detached(priority: .utility) { () -> (cgImage: CGImage, caption: String)? in
            guard !Task.isCancelled, let data = try? store.image(id: id), let source = ClipboardStore.imageSource(data),
                  let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                      kCGImageSourceCreateThumbnailFromImageAlways: true,
                      kCGImageSourceCreateThumbnailWithTransform: true,
                      kCGImageSourceShouldCacheImmediately: true,
                      kCGImageSourceThumbnailMaxPixelSize: 800,
                  ] as CFDictionary) else { return nil }
            var caption = "PNG"
            if let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
               let w = props[kCGImagePropertyPixelWidth] as? Int, let h = props[kCGImagePropertyPixelHeight] as? Int {
                caption = "\(w) × \(h) · PNG"
            }
            return (image, caption)
        }.value
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}

@MainActor
struct ClipboardSettingsView: View {
    @State private var age = ClipboardStore.Age.week
    @State private var kind = ClipboardStore.Kind.all
    @State private var confirmingCleanup = false
    @State private var matchCount: Int?
    @State private var removedCount: Int?
    @State private var counting = true
    @State private var cleaning = false
    @State private var countRequest = 0

    private func refreshCount(reset: Bool = false) {
        if reset { removedCount = nil }
        countRequest += 1
        let request = countRequest
        counting = true
        clipboard.cleanupCount(age: age, kind: kind) { count in
            guard countRequest == request else { return }
            matchCount = count
            counting = false
        }
    }

    @ObservedObject var model: Launcher
    @ObservedObject var clipboard: ClipboardManager
    let chinese: Bool
    var recordShortcut: (NSEvent) -> Void = { _ in }
    var clearShortcut: () -> Void = {}
    var onShortcutRecordingChanged: (Bool) -> Void = { _ in }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 10) {
                    Toggle(t("启用剪贴板历史", "Enable Clipboard History"), isOn: Binding(
                        get: { clipboard.enabled }, set: { clipboard.setEnabled($0) }
                    ))
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(LumenTheme.textPrimary)

                    Text(t("文本、图片和文件路径仅保存在本机。关闭记录不会删除已有历史。",
                           "Text, images, and file paths are kept on this Mac. Turning off capture does not delete existing history."))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    LumenSettingsHairline()

                    Toggle(t("删除记录前确认", "Confirm before deleting clips"), isOn: $clipboard.confirmDeletion)
                        .toggleStyle(.switch)

                    LumenSettingsHairline()

                    Toggle(t("复制与粘贴提示音", "Copy & Paste Sound"), isOn: $clipboard.feedbackSoundEnabled)
                        .toggleStyle(.switch)
                        .accessibilityIdentifier("settings.clipboard-feedback-sound")

                    LumenSettingsHairline()

                    Toggle(t("右下角轻提示", "Bottom-Right Notification"), isOn: $clipboard.feedbackHUDEnabled)
                        .toggleStyle(.switch)
                        .accessibilityIdentifier("settings.clipboard-feedback-hud")

                    LumenSettingsHairline()

                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(t("保留条数", "Retention Limit"))
                                .font(.system(size: 13))
                                .foregroundStyle(LumenTheme.textPrimary)
                            Text(t("固定项目不会被自动删除，并计入保留条数。",
                                   "Pinned clips are never pruned and count toward the limit."))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.textTertiary)
                        }
                        Spacer(minLength: 8)
                        Picker(t("保留条数", "Retention Limit"), selection: Binding(get: { clipboard.limit }, set: { clipboard.setLimit($0) })) {
                            ForEach(Array(Set([50, 100, 200, 500, clipboard.limit])).sorted(), id: \.self) { limit in
                                Text(limit.formatted()).tag(limit)
                            }
                        }
                        .labelsHidden()
                        .fixedSize()
                    }

                    LumenSettingsHairline()

                    HStack(spacing: 12) {
                        let ttlLocale: LumenLocale = chinese ? .zhHans : L10n.current
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L10n.t("settings.clipboard_sensitive_ttl_label", locale: ttlLocale))
                                .font(.system(size: 13))
                                .foregroundStyle(LumenTheme.textPrimary)
                            Text(L10n.t("settings.clipboard_sensitive_ttl_desc", locale: ttlLocale))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.textTertiary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Picker(
                            L10n.t("settings.clipboard_sensitive_ttl_label", locale: ttlLocale),
                            selection: Binding(
                                get: { clipboard.sensitiveAutoExpirySeconds },
                                set: { clipboard.setSensitiveAutoExpirySeconds($0) }
                            )
                        ) {
                            Text(L10n.t("settings.clipboard_sensitive_ttl_off", locale: ttlLocale)).tag(0)
                            Text(L10n.t("settings.clipboard_sensitive_ttl_60s", locale: ttlLocale)).tag(60)
                            Text(L10n.t("settings.clipboard_sensitive_ttl_90s", locale: ttlLocale)).tag(90)
                            Text(L10n.t("settings.clipboard_sensitive_ttl_120s", locale: ttlLocale)).tag(120)
                        }
                        .labelsHidden()
                        .fixedSize()
                        .accessibilityIdentifier("settings.clipboard-sensitive-ttl")
                    }

                    LumenSettingsHairline()

                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(t("剪贴板快捷键", "Clipboard Hotkey"))
                                    .font(.system(size: 13))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                Text(t("在任意应用中直接呼出或关闭剪贴板历史。",
                                       "Summon or toggle Clipboard History directly from any app."))
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(LumenTheme.textTertiary)
                            }
                            Spacer(minLength: 8)
                            if let hotKey = model.clipboardHotKey {
                                ShortcutKeycaps(label: hotKey.label)
                                    .fixedSize()
                                    .accessibilityIdentifier("settings.clipboard-shortcut.value")
                            } else {
                                Text(t("未设置", "Not Set"))
                                    .font(.system(size: 12.5))
                                    .foregroundStyle(LumenTheme.textSecondary)
                                    .accessibilityIdentifier("settings.clipboard-shortcut.value")
                            }
                            ShortcutControl(
                                model: model,
                                record: recordShortcut,
                                onRecordingChanged: onShortcutRecordingChanged
                            )
                            .fixedSize()
                            .accessibilityIdentifier("settings.clipboard-shortcut.record")
                            Button(t("清除", "Clear"), action: clearShortcut)
                                .buttonStyle(LumenSecondaryButtonStyle())
                                .fixedSize()
                                .disabled(model.clipboardHotKey == nil && model.clipboardHotKeyIssue == nil)
                                .accessibilityIdentifier("settings.clipboard-shortcut.clear")
                        }
                        if let issue = model.clipboardHotKeyIssue {
                            Label(issue.title(model), systemImage: "exclamationmark.circle")
                                .font(.system(size: 12))
                                .foregroundStyle(LumenTheme.amber)
                                .accessibilityIdentifier("settings.clipboard-shortcut.issue")
                        }
                    }

                    LumenSettingsHairline()

                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(t("忽略的应用", "Ignored Applications"))
                                    .font(.system(size: 13))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                Text(t("在这些应用处于前台时，Lumen 不会记录剪贴板内容。",
                                       "Lumen skips capturing clipboard items copied while these apps are frontmost."))
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(LumenTheme.textTertiary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 8)
                            Button(t("添加应用…", "Add Application…"), action: pickIgnoredApplication)
                                .buttonStyle(LumenSecondaryButtonStyle())
                                .fixedSize()
                                .accessibilityIdentifier("settings.clipboard-ignored-apps.add")
                        }

                        if clipboard.ignoredBundleIDs.isEmpty {
                            Text(t("未添加忽略应用。", "No ignored applications."))
                                .font(.system(size: 12))
                                .foregroundStyle(LumenTheme.textTertiary)
                                .accessibilityIdentifier("settings.clipboard-ignored-apps.empty")
                        } else {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(clipboard.ignoredBundleIDs, id: \.self) { bundleID in
                                    let meta = resolvedAppMetadata(for: bundleID)
                                    HStack(spacing: 8) {
                                        if let icon = meta.icon {
                                            Image(nsImage: icon)
                                                .resizable()
                                                .frame(width: 18, height: 18)
                                        } else {
                                            Image(systemName: "app.dashed")
                                                .font(.system(size: 14))
                                                .foregroundStyle(LumenTheme.textTertiary)
                                                .frame(width: 18, height: 18)
                                        }
                                        VStack(alignment: .leading, spacing: 1) {
                                            if let name = meta.name, !name.isEmpty {
                                                Text(name)
                                                    .font(.system(size: 12.5, weight: .medium))
                                                    .foregroundStyle(LumenTheme.textPrimary)
                                                    .lineLimit(1)
                                            }
                                            Text(bundleID)
                                                .font(.system(size: 11, design: .monospaced))
                                                .foregroundStyle(LumenTheme.textSecondary)
                                                .lineLimit(1)
                                        }
                                        Spacer(minLength: 8)
                                        Button(t("移除", "Remove")) {
                                            clipboard.removeIgnoredBundleID(bundleID)
                                        }
                                        .buttonStyle(LumenSecondaryButtonStyle())
                                        .fixedSize()
                                        .accessibilityIdentifier("settings.clipboard-ignored-apps.remove.\(bundleID)")
                                    }
                                }
                            }
                        }
                    }
                }
            }

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(t("手动清理", "Manual Cleanup")).font(.headline)
                        Spacer()
                        if counting {
                            Text(t("统计中…", "Counting…"))
                        } else if let matchCount {
                            Text(t("符合条件 \(matchCount) 条", "\(matchCount) matching clips")).monospacedDigit()
                        } else {
                            Text(t("无法统计记录", "Count unavailable"))
                        }
                    }
                    Text(t("按上次粘贴时间清理，未粘贴过的按记录时间计算。保留固定项目，不删除原文件。",
                           "Uses the last paste time, or capture time if never pasted. Keeps pinned clips and original files."))
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    HStack {
                        Picker(t("时间", "Age"), selection: $age) {
                            Text(t("7 天以前", "Older than 7 days")).tag(ClipboardStore.Age.week)
                            Text(t("15 天以前", "Older than 15 days")).tag(ClipboardStore.Age.days15)
                            Text(t("1 个月以前", "Older than 1 month")).tag(ClipboardStore.Age.month)
                            Text(t("全部", "All")).tag(ClipboardStore.Age.all)
                        }
                        Picker(t("类型", "Type"), selection: $kind) {
                            Text(t("图片", "Images")).tag(ClipboardStore.Kind.image)
                            Text(t("文本", "Text")).tag(ClipboardStore.Kind.text)
                            Text(t("文件", "Files")).tag(ClipboardStore.Kind.file)
                            Text(t("全部", "All")).tag(ClipboardStore.Kind.all)
                        }
                        Button(t("清理…", "Clean Up…")) { confirmingCleanup = true }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .disabled(counting || (matchCount ?? 0) == 0)
                            .confirmationDialog(t("清理符合条件的未固定记录？", "Remove matching unpinned clips?"),
                                                isPresented: $confirmingCleanup, titleVisibility: .visible) {
                                Button(t("清理", "Clean Up"), role: .destructive) {
                                    cleaning = true
                                    removedCount = nil
                                    clipboard.clean(age: age, kind: kind) { removed in
                                        removedCount = removed
                                        cleaning = false
                                    }
                                }
                            }
                    }
                    .disabled(cleaning)
                    if let removedCount {
                        Label(t("已清理 \(removedCount) 条记录", "Removed \(removedCount) clips"),
                              systemImage: "checkmark.circle").font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            .onAppear { refreshCount() }
            .onChange(of: age) { refreshCount(reset: true) }
            .onChange(of: kind) { refreshCount(reset: true) }
            .onReceive(clipboard.cleanupChanged) { refreshCount() }

            if clipboard.failed {
                Text(t("无法更新剪贴板历史。", "Could not update clipboard history."))
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.red)
            }
        }
    }

    private func pickIgnoredApplication() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.allowedContentTypes = [.application]
        panel.directoryURL = URL(fileURLWithPath: "/Applications", isDirectory: true)
        let handleSelection: (NSApplication.ModalResponse) -> Void = { response in
            guard response == .OK else { return }
            for url in panel.urls {
                if let bundleID = Bundle(url: url)?.bundleIdentifier {
                    clipboard.addIgnoredBundleID(bundleID)
                }
            }
        }
        if let window = NSApp.keyWindow ?? NSApp.mainWindow {
            panel.beginSheetModal(for: window, completionHandler: handleSelection)
        } else {
            handleSelection(panel.runModal())
        }
    }

    private func resolvedAppMetadata(for bundleID: String) -> (name: String?, icon: NSImage?) {
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) else {
            return (nil, nil)
        }
        let name = Bundle(url: url)?.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
            ?? Bundle(url: url)?.object(forInfoDictionaryKey: "CFBundleName") as? String
            ?? url.deletingPathExtension().lastPathComponent
        let icon = NSWorkspace.shared.icon(forFile: url.path)
        return (name, icon)
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}
