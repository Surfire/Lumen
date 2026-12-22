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
    var onRowClick: ((Int64, Int, NSEvent.ModifierFlags) -> Void)? = nil
    let copy: () -> Void
    let openSettings: () -> Void
    /// Optional hook for opening a full-size preview of an image or file clip.
    var onOpenPreview: ((ClipboardItem) -> Void)? = nil
    /// Opens Snippet settings (optionally prefilled with a clip's text).
    var onOpenSnippets: ((String?) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Label(tr("clipboard.clipboard_history_7e969d"), systemImage: "clipboard").font(.headline)
                Spacer()
                if !commands.clipboardRows.isEmpty {
                    Button(commands.clipboardMultiSelect ? tr("common.done") : tr("ui.select_859822")) {
                        commands.toggleClipboardMultiSelect()
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("clipboard-toggle-multiselect")
                }
                Button(tr("clipboard.manage_snippets_777ec5")) {
                    onOpenSnippets?(nil)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("clipboard-manage-snippets")
                if !clipboard.enabled && !commands.clipboardRows.isEmpty {
                    Button(tr("clipboard.enable_clipboard_history_06a4f2")) {
                        clipboard.setEnabled(true)
                    }
                    .buttonStyle(.borderless)
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 9)
            if clipboard.failed {
                Text(tr("clipboard.could_not_access_clipboard_history_0149ba"))
                    .font(.callout).foregroundStyle(.secondary).padding(.horizontal, 16)
            }
            if commands.clipboardRows.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text(emptyMessage).font(.callout).foregroundStyle(.secondary)
                    if !clipboard.enabled {
                        HStack(spacing: 10) {
                            Button(tr("clipboard.enable_clipboard_history_06a4f2")) {
                                clipboard.setEnabled(true)
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                            Button(tr("clipboard.clipboard_settings_3b8de8"), action: openSettings)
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
                            Text(tr("clipboard.selected_count", ["count": "\(selection.count)"])).font(.headline)
                            if selection.allSatisfy({ $0.text != nil }) {
                                LauncherScrollableText(text: selection.compactMap(\.text).joined(separator: "\n"),
                                                       label: tr("clipboard.clipboard_preview_b99240"),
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
                    } else if let item = selection.first ?? commands.selectedClipboardItem {
                        ClipboardItemPreview(item: item, commands: commands, clipboard: clipboard, chinese: chinese,
                                             select: select, copy: copy,
                                             onOpenPreview: onOpenPreview,
                                             onSaveAsSnippet: { onOpenSnippets?($0) })
                            .id(item.id)
                            .frame(width: 330)
                    }
                }
                if commands.clipboardMultiSelect || commands.selectedClips.count > 1 {
                    Divider()
                    batchToolbar
                }
            }
        }
    }

    private var emptyMessage: String {
        if !clipboard.items.isEmpty { return tr("clipboard.no_matching_clips_a7600c") }
        return clipboard.enabled
            ? tr("clipboard.no_clips_yet_text_images_6b711c")
            : tr("clipboard.clipboard_capture_is_off_9f6d36")
    }

    private var rows: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(commands.clipboardRows) { item in
                        let selected = commands.effectiveSelectedClipIDs.contains(item.id)
                        let focused = commands.clipboardSelection == item.id
                        let order = commands.clipboardMultiSelect ? commands.selectionOrder(for: item.id) : nil
                        HStack(spacing: 9) {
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
                                Image(nsImage: Self.typeIcon(path))
                                    .resizable().frame(width: 20, height: 20).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 0) {
                                    Text(verbatim: (path as NSString).lastPathComponent).lineLimit(1)
                                    Text(tr("clipboard.file_2c3caf")).font(.caption2).foregroundStyle(.secondary)
                                }
                            } else {
                                Image(systemName: item.text == nil ? "photo" : "text.alignleft")
                                    .frame(width: 20).foregroundStyle(.secondary).accessibilityHidden(true)
                                Text(verbatim: item.text.map { String($0.drop(while: \.isWhitespace).prefix(120)) } ?? tr("clipboard.image_50e19f"))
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
                        .background(
                            (order != nil || selected)
                                ? LumenTheme.amber.opacity(order != nil ? 0.22 : 0.17)
                                : ((commands.clipboardMultiSelect && focused) ? Color.primary.opacity(0.06) : .clear),
                            in: RoundedRectangle(cornerRadius: LumenTheme.cornerSM, style: .continuous)
                        )
                        .contentShape(Rectangle())
                        .overlay {
                            ClipboardRowClickView { clickCount, modifiers in
                                clickRow(item.id, clickCount: clickCount, modifiers: modifiers)
                            }
                            .accessibilityHidden(true)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(selected ? .isSelected : [])
                        .accessibilityAction { select(item.id) }
                        .accessibilityAction(named: Text(tr("clipboard.paste"))) {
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
            Text(tr("clipboard.selected_count", ["count": "\(selectedCount)"]))
                .font(.caption.weight(.medium))
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("clipboard-batch-count")

            Picker(tr("clipboard.separator"), selection: $commands.clipboardMergeSeparator) {
                Text(tr("clipboard.newline")).tag(ClipboardMergeSeparator.newline)
                Text(tr("clipboard.blank_line")).tag(ClipboardMergeSeparator.blankLine)
                Text(tr("clipboard.sep_space")).tag(ClipboardMergeSeparator.space)
                Text(tr("clipboard.comma")).tag(ClipboardMergeSeparator.comma)
            }
            .labelsHidden()
            .controlSize(.small)
            .fixedSize()
            .accessibilityIdentifier("clipboard-merge-separator")

            Spacer(minLength: 4)

            Button(tr("clipboard.merge_copy")) {
                if let merged = clipboard.mergeItems(
                    ids: textIDs,
                    separator: commands.clipboardMergeSeparator.rawValue,
                    copyMerged: true
                ) {
                    commands.exitClipboardMultiSelect()
                    commands.updateClipboard(clipboard.items)
                    select(merged.id)
                }
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
            .disabled(textIDs.count < 2)
            .accessibilityIdentifier("clipboard-merge-copy")

            Button(tr("common.delete_selected"), role: .destructive) {
                let ids = commands.effectiveSelectedClipIDs
                clipboard.requestDeletion(ids)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(selectedCount == 0)
            .accessibilityIdentifier("clipboard-batch-delete")

            Button(tr("common.done")) {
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

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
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
    @State private var thumbnail: NSImage?
    @State private var loadingThumbnail = true
    @State private var imageCaption: String?
    @State private var filePreview: ClipboardFilePreviewResult?
    @FocusState private var isEditorFocused: Bool

    private var isEditableText: Bool { item.text != nil && item.filePath == nil }
    private var isEditing: Bool { isEditableText && commands.editingClipboardID == item.id }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(item.isFile ? tr("clipboard.file_2c3caf") : (item.isImage ? tr("clipboard.image_50e19f") : tr("clipboard.text_c3328c"))).font(.headline)
                if let alias = item.alias, !alias.isEmpty {
                    ClipboardAliasBadge(alias: alias)
                }
                Spacer()
                Text(item.capturedAt, format: .dateTime.month().day().hour().minute())
                    .font(.caption).foregroundStyle(.secondary)
            }
            Text(verbatim: item.sourceAppName ?? item.sourceBundleID ?? tr("clipboard.unknown_source_09d244"))
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                .help(item.sourceBundleID ?? "")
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
                        .accessibilityLabel(tr("clipboard.edit_text_title"))
                        .accessibilityIdentifier("clipboard-edit-textarea")
                        .onAppear { isEditorFocused = true }
                    if let error = commands.editingClipboardError {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(LumenTheme.red)
                    }
                }
            } else if let text = item.text {
                LauncherScrollableText(text: text, label: tr("clipboard.clipboard_preview_b99240"),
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
                                .accessibilityLabel(tr("clipboard.image_preview_659e19"))
                        } else if !loadingThumbnail {
                            Text(tr("clipboard.preview_unavailable_36d31d")).foregroundStyle(.secondary)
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
            if isEditing {
                HStack(spacing: 6) {
                    Button(tr("agent.save_memory"), action: saveEdit)
                        .buttonStyle(.borderedProminent)
                        .disabled(commands.editingClipboardDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("clipboard-edit-save")
                    Button(tr("common.cancel")) {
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
                            Button(tr("common.copy"), action: copy)
                            if isEditableText {
                                Button(tr("ui.edit_530164")) { commands.beginClipboardEdit(item) }
                                    .accessibilityIdentifier("clipboard-edit-button")
                            }
                            if item.text == nil, let onOpenPreview {
                                Button(tr("clipboard.preview_f1fbb2")) { onOpenPreview(item) }
                            }
                            Button(item.pinned ? tr("clipboard.unpin_2eba6a") : tr("clipboard.pin_9c9184")) { clipboard.togglePin(id: item.id) }
                            Button(tr("agent.delete"), role: .destructive) { clipboard.requestDeletion([item.id]) }
                        }
                        if let text = item.text, let onSaveAsSnippet {
                            Button(tr("clipboard.save_as_snippet_9822d4")) {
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
        }
    }

    @ViewBuilder private var previewActionButtons: some View {
        Button(tr("common.copy"), action: copy)
        if isEditableText {
            Button(tr("ui.edit_530164")) { commands.beginClipboardEdit(item) }
                .accessibilityIdentifier("clipboard-edit-button")
        }
        if let text = item.text, let onSaveAsSnippet {
            Button(tr("clipboard.save_as_snippet_9822d4")) {
                onSaveAsSnippet(text)
            }
            .accessibilityIdentifier("clipboard-save-as-snippet")
        }
        if item.text == nil, let onOpenPreview {
            Button(tr("clipboard.preview_f1fbb2")) { onOpenPreview(item) }
        }
        Button(item.pinned ? tr("clipboard.unpin_2eba6a") : tr("clipboard.pin_9c9184")) { clipboard.togglePin(id: item.id) }
        Button(tr("agent.delete"), role: .destructive) { clipboard.requestDeletion([item.id]) }
    }

    private func saveEdit() {
        let draft = commands.editingClipboardDraft
        guard !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            commands.setClipboardEditError(tr("clipboard.text_empty_error"))
            return
        }
        if clipboard.updateText(id: item.id, text: draft) {
            commands.cancelClipboardEdit()
            commands.updateClipboard(clipboard.items)
            select(item.id)
        } else {
            commands.setClipboardEditError(tr("clipboard.save_failed"))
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
                            .accessibilityLabel(tr("clipboard.image_preview_659e19"))
                        Text(verbatim: sizeLabel).font(.caption).foregroundStyle(.secondary)
                    }
                case .text(let text, let isCode, _)?:
                    ScrollView {
                        Text(verbatim: text)
                            .font(isCode ? .system(size: 11.5, design: .monospaced) : .callout)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityLabel(isCode ? tr("clipboard.code_preview_82337e") : tr("clipboard.text_preview_960373"))
                case .thumbnail(let image, let typeName, _)?:
                    VStack(spacing: 4) {
                        Image(nsImage: image ?? ClipboardHistoryView.typeIcon(path)).resizable().interpolation(.high)
                            .scaledToFit().frame(maxHeight: 160)
                        Text(verbatim: typeName).font(.caption).foregroundStyle(.secondary)
                    }
                case .cloudPlaceholder?:
                    notice("icloud.and.arrow.down", tr("clipboard.this_file_is_cloud_only_7f8c0b"))
                case .missing?:
                    notice("doc.questionmark", tr("clipboard.the_file_was_moved_deleted_96ccd7"))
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

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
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
                    Toggle(tr("clipboard.enable_clipboard_history_06a4f2"), isOn: Binding(
                        get: { clipboard.enabled }, set: { clipboard.setEnabled($0) }
                    ))
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(LumenTheme.textPrimary)

                    Text(tr("clipboard.text_images_and_file_paths_d96f5f"))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    LumenSettingsHairline()

                    Toggle(tr("clipboard.confirm_before_delete"), isOn: $clipboard.confirmDeletion)
                        .toggleStyle(.switch)

                    LumenSettingsHairline()

                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(tr("clipboard.retention_limit_526c50"))
                                .font(.system(size: 13))
                                .foregroundStyle(LumenTheme.textPrimary)
                            Text(tr("clipboard.pinned_clips_are_never_pruned_73e6f9"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.textTertiary)
                        }
                        Spacer(minLength: 8)
                        Picker(tr("clipboard.retention_limit_526c50"), selection: Binding(get: { clipboard.limit }, set: { clipboard.setLimit($0) })) {
                            ForEach(Array(Set([50, 100, 200, 500, clipboard.limit])).sorted(), id: \.self) { limit in
                                Text(limit.formatted()).tag(limit)
                            }
                        }
                        .labelsHidden()
                        .fixedSize()
                    }

                    LumenSettingsHairline()

                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(tr("clipboard.hotkey_title"))
                                    .font(.system(size: 13))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                Text(tr("clipboard.hotkey_desc"))
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(LumenTheme.textTertiary)
                            }
                            Spacer(minLength: 8)
                            if let hotKey = model.clipboardHotKey {
                                ShortcutKeycaps(label: hotKey.label)
                                    .fixedSize()
                                    .accessibilityIdentifier("settings.clipboard-shortcut.value")
                            } else {
                                Text(tr("clipboard.not_set"))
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
                            Button(tr("settings.clear_719ea3"), action: clearShortcut)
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
                }
            }

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(tr("clipboard.manual_cleanup")).font(.headline)
                        Spacer()
                        if counting {
                            Text(tr("clipboard.cleanup_counting"))
                        } else if let matchCount {
                            Text(tr("clipboard.matching_clips", ["count": "\(matchCount)"])).monospacedDigit()
                        } else {
                            Text(tr("clipboard.cleanup_count_unavailable"))
                        }
                    }
                    Text(tr("clipboard.cleanup_hint"))
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    HStack {
                        Picker(tr("clipboard.cleanup_age_label"), selection: $age) {
                            Text(tr("clipboard.cleanup_age_7d")).tag(ClipboardStore.Age.week)
                            Text(tr("clipboard.cleanup_age_15d")).tag(ClipboardStore.Age.days15)
                            Text(tr("clipboard.cleanup_age_1m")).tag(ClipboardStore.Age.month)
                            Text(tr("clipboard.cleanup_type_all")).tag(ClipboardStore.Age.all)
                        }
                        Picker(tr("clipboard.cleanup_type_label"), selection: $kind) {
                            Text(tr("settings.images_09e871")).tag(ClipboardStore.Kind.image)
                            Text(tr("clipboard.text_c3328c")).tag(ClipboardStore.Kind.text)
                            Text(tr("settings.files_6ce6c5")).tag(ClipboardStore.Kind.file)
                            Text(tr("clipboard.cleanup_type_all")).tag(ClipboardStore.Kind.all)
                        }
                        Button(tr("clipboard.cleanup_action")) { confirmingCleanup = true }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .disabled(counting || (matchCount ?? 0) == 0)
                            .confirmationDialog(tr("clipboard.cleanup_confirm_title"),
                                                isPresented: $confirmingCleanup, titleVisibility: .visible) {
                                Button(tr("clipboard.clean_up"), role: .destructive) {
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
                        Label(tr("clipboard.removed_clips", ["count": "\(removedCount)"]),
                              systemImage: "checkmark.circle").font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            .onAppear { refreshCount() }
            .onChange(of: age) { refreshCount(reset: true) }
            .onChange(of: kind) { refreshCount(reset: true) }
            .onReceive(clipboard.cleanupChanged) { refreshCount() }

            if clipboard.failed {
                Text(tr("clipboard.could_not_update_clipboard_history_77241d"))
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.red)
            }
        }
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}
