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
    let select: (Int64) -> Void
    let copy: () -> Void
    let openSettings: () -> Void
    /// Opens Snippet settings (optionally prefilled with a clip's text).
    var onOpenSnippets: ((String?) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Label(t("剪贴板历史", "Clipboard History"), systemImage: "clipboard").font(.headline)
                Spacer()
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
            .padding(.horizontal, 16).padding(.vertical, 9)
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
                        .frame(width: 330)
                    } else if let item = selection.first {
                        ClipboardItemPreview(item: item, clipboard: clipboard, chinese: chinese)
                            .id(item.id)
                            .frame(width: 330)
                    }
                }
            }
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
                        let selected = commands.selectedClipIDs.contains(item.id)
                        HStack(spacing: 9) {
                            if let path = item.filePath {
                                Image(nsImage: Self.typeIcon(path))
                                    .resizable().frame(width: 20, height: 20).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 0) {
                                    Text(verbatim: (path as NSString).lastPathComponent).lineLimit(1)
                                    Text(t("文件", "File")).font(.caption2).foregroundStyle(.secondary)
                                }
                            } else {
                                Image(systemName: item.text == nil ? "photo" : "text.alignleft")
                                    .frame(width: 20).foregroundStyle(.secondary).accessibilityHidden(true)
                                Text(verbatim: item.text.map { String($0.drop(while: \.isWhitespace).prefix(120)) } ?? t("图片", "Image"))
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 0)
                            if let alias = item.alias, !alias.isEmpty {
                                ClipboardAliasBadge(alias: alias)
                                    .layoutPriority(1)
                            }
                            if item.pinned { Image(systemName: "pin.fill").foregroundStyle(.secondary) }
                        }
                        .padding(.horizontal, 8).frame(height: 34)
                        .background(selected ? LumenTheme.amber.opacity(0.17) : .clear,
                                    in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous))
                        .contentShape(Rectangle())
                        .onTapGesture { clickRow(item.id) }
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

    private func clickRow(_ id: Int64) {
        select(id)
        // Select on mouseUp without waiting to see if it becomes a double click.
        let event = NSApp.currentEvent
        if event?.modifierFlags.intersection([.control, .command, .shift]).isEmpty == true, event?.type == .leftMouseUp, event?.clickCount == 2 { copy() }
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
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

@MainActor
private struct ClipboardItemPreview: View {
    let item: ClipboardItem
    let clipboard: ClipboardManager
    let chinese: Bool
    @State private var thumbnail: NSImage?
    @State private var loadingThumbnail = true
    @State private var imageCaption: String?
    @State private var filePreview: ClipboardFilePreviewResult?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(item.isFile ? t("文件", "File") : (item.isImage ? t("图片", "Image") : t("文本", "Text"))).font(.headline)
                if let alias = item.alias, !alias.isEmpty {
                    ClipboardAliasBadge(alias: alias)
                }
                Spacer()
                Text(item.capturedAt, format: .dateTime.month().day().hour().minute())
                    .font(.caption).foregroundStyle(.secondary)
            }
            Text(verbatim: item.sourceAppName ?? item.sourceBundleID ?? t("未知来源", "Unknown source"))
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                .help(item.sourceBundleID ?? "")
            if let text = item.text {
                LauncherScrollableText(text: text, label: t("剪贴板预览", "Clipboard Preview"),
                                       identifier: "clipboard-text-preview")
                    .frame(maxHeight: .infinity)
            } else if let path = item.filePath {
                filePreviewBody(path)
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
                }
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
        }
        .padding(12)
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

    @ObservedObject var clipboard: ClipboardManager
    let chinese: Bool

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

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}
