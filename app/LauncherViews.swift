import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct SearchWindow: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @ObservedObject var model: Launcher
    @ObservedObject var applicationIcons: ResultIconDisplay
    @ObservedObject var contextActions: ContextActions
    @ObservedObject var translation: TranslationPanelModel
    @ObservedObject var commands: LauncherCommands
    @ObservedObject var windowManagement: WindowManagement
    @ObservedObject var inlinePreview: LauncherInlinePreview
    @ObservedObject var imageSearch: LauncherImageSearch
    @ObservedObject var clipboard: ClipboardManager
    let selectClipboard: (Int64) -> Void
    var onClipboardRowClick: ((Int64, Int, NSEvent.ModifierFlags) -> Void)? = nil
    let previewClipboard: (ClipboardItem) -> Void
    let deleteClipboard: () -> Void
    let activateCommand: () -> Void
    let activateExecution: () -> Void
    let copyOutput: () -> Void
    let cancelExecution: () -> Void
    let copyDefinition: () -> Void
    let closeDefinition: () -> Void
    let searchCommandAsFiles: () -> Void
    let closeInlinePreview: () -> Void
    let activateTranslation: () -> Void
    let toggleContextActions: () -> Void
    let showSettings: () -> Void
    let openSnippets: (String?) -> Void
    let beginIndex: () -> Void
    let open: (LauncherResult) -> Void
    let selectRow: (LauncherResult, Bool) -> Void
    let moveSelection: (Int) -> Void
    let fileAction: (FileAction, SearchHit) -> Void
    let contextItemsForResult: (LauncherResult) -> [ContextActions.Item]
    let dismissFileDialog: () -> Void
    let dismissContext: () -> Void
    let replaceTranslationSelection: () -> Void
    var openCitation: (RagCitationPayload) -> Void = { _ in }
    var applyFilterHint: (String) -> Void = { _ in }
    var openAgentWindow: () -> Void = {}
    var runContextQuickAction: (ContextQuickAction) -> Void = { _ in }
    var toggleFileSelection: (String) -> Void = { _ in }
    var askAIWithSelectedFiles: () -> Void = {}
    var clearSelectedFiles: () -> Void = {}

    static let headerHeight: CGFloat = PanelGeometry.headerHeight
    static let footerHeight: CGFloat = PanelGeometry.footerHeight
    static let maximumVisibleRows = PanelGeometry.maximumVisibleRows

    private static func rowHeight(_ hit: SearchHit) -> CGFloat { hit.hasPreview ? PanelGeometry.previewRowHeight : PanelGeometry.standardRowHeight }

    private var showsResults: Bool { model.showsResults }

    var body: some View {
        let state = PanelState.resolve(
            model: model,
            commands: commands,
            translation: translation,
            contextActions: contextActions,
            inlinePreview: inlinePreview
        )
        VStack(spacing: 0) {
            if let dialog = model.activeFileDialog {
                FileDialogBanner(dialog: dialog, chinese: model.zh, locale: model.resolvedLocale, dismiss: dismissFileDialog)
                    .frame(height: FileDialogBanner.launcherHeight)
            }
            if let context = model.activeContext {
                SelectionContextBanner(context: context, chinese: model.zh, dismiss: dismissContext)
                    .frame(height: SelectionContextBanner.launcherHeight)
                if state.mode == .search, case .none = state.overlay, !model.hasQuery {
                    ContextQuickActionsBar(
                        context: context,
                        chinese: model.zh,
                        shortcutLabels: [
                            model.keybindings.label(for: .quickAction1),
                            model.keybindings.label(for: .quickAction2),
                            model.keybindings.label(for: .quickAction3),
                            model.keybindings.label(for: .quickAction4),
                        ],
                        onAction: runContextQuickAction
                    )
                    .frame(height: ContextQuickActionsBar.launcherHeight)
                }
            }
            if state.mode == .search, case .none = state.overlay, !model.selectedFilePaths.isEmpty {
                MultiSelectActionBar(
                    count: model.selectedFilePaths.count,
                    chinese: model.zh,
                    askAIShortcutLabel: model.keybindings.label(for: .askAiSelected),
                    onAskAI: askAIWithSelectedFiles,
                    onClear: clearSelectedFiles
                )
                .frame(height: MultiSelectActionBar.launcherHeight)
            }
            if state.mode == .search,
               case .none = state.overlay,
               let hints = QueryFilterHints.suggestions(for: model.query), !hints.isEmpty {
                QueryFilterHintBar(hints: hints, apply: applyFilterHint)
                    .frame(height: QueryFilterHintBar.launcherHeight)
            }
            switch (state.mode, state.overlay) {
            case (.scriptOutput(let execution), _):
                LauncherCommandOutputCard(commands: commands, execution: execution, chinese: model.zh, locale: model.resolvedLocale,
                                          run: activateExecution, copy: copyOutput, cancel: cancelExecution)
            case (.translation(let command), _):
                TranslationResultCard(
                    model: translation,
                    command: command,
                    chinese: model.zh,
                    activate: activateTranslation,
                    contextBadge: model.activeContext?.textPayload != nil
                        ? model.activeContext?.badgeTitle(chinese: model.zh)
                        : nil,
                    canReplaceSelection: model.activeContext?.canReplaceInPlace == true,
                    onReplaceSelection: replaceTranslationSelection
                )
            case (.imageSetup, _):
                VStack(alignment: .leading, spacing: 8) {
                    Label(model.tr("ui.image_search_6a8fba"), systemImage: "photo")
                        .font(.headline)
                    Text(imageSearch.loading
                         ? model.tr("ui.checking_image_settings_99ca76")
                         : model.tr("ui.choose_a_local_folder_and_ab8adb"))
                        .foregroundStyle(.secondary)
                    Button(model.tr("ui.open_image_settings_0f26c3"), action: showSettings)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
            case (.clipboard, .contextMenu):
                contextRows
            case (.clipboard, _):
                ClipboardHistoryView(commands: commands, clipboard: clipboard, chinese: model.zh,
                                     select: selectClipboard, onRowClick: onClipboardRowClick,
                                     copy: activateCommand, openSettings: showSettings,
                                     onOpenPreview: previewClipboard, onOpenSnippets: openSnippets)
            case (.window, _):
                windowRowsView
            case (.commandCard, .inlinePreview):
                HStack(spacing: 0) {
                    LauncherCommandCard(
                        commands: commands,
                        provider: translation,
                        chinese: model.zh,
                        locale: model.resolvedLocale,
                        activate: activateCommand,
                        openSettings: showSettings,
                        contextBadge: commandContextBadge,
                        onOpenCitation: openCitation,
                        onOpenAgentWindow: openAgentWindow
                    )
                    Divider()
                    inlinePreviewColumn(for: state)
                }
            case (.commandCard, _):
                LauncherCommandCard(
                    commands: commands,
                    provider: translation,
                    chinese: model.zh,
                    locale: model.resolvedLocale,
                    activate: activateCommand,
                    openSettings: showSettings,
                    contextBadge: commandContextBadge,
                    onOpenCitation: openCitation,
                    onOpenAgentWindow: openAgentWindow
                )
            case (.definition(let word, let text, let loading), _):
                LauncherDefinitionCard(commands: commands, word: word, text: text, loading: loading,
                                       chinese: model.zh, locale: model.resolvedLocale, copy: copyDefinition, close: closeDefinition)
            case (.search, .contextMenu):
                contextRows
            case (.search, .inlinePreview), (.search, .inlinePreviewStandby):
                HStack(spacing: 0) {
                    results
                    Divider()
                    inlinePreviewColumn(for: state)
                }
            case (.search, .localQuickLook), (.search, .none):
                if showsResults {
                    results.overlay {
                        if model.visibleResults.isEmpty {
                            Text(emptyResultsLabel)
                                .font(.callout).foregroundStyle(.secondary)
                                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                                .padding(16)
                        }
                    }
                }
            }
            if windowManagement.issue == .permissionRequired {
                WindowAccessibilityBanner(model: model, clipboard: state.mode == .clipboard,
                                          openSettings: windowManagement.requestAccessibilityAccess)
                    .frame(height: WindowAccessibilityBanner.launcherHeight)
            }
            footer(for: state)
        }
        .disabled(!clipboard.pendingDeletion.isEmpty)
        .overlay {
            if !clipboard.pendingDeletion.isEmpty {
                let count = clipboard.pendingDeletion.count
                ZStack {
                    Color.black.opacity(0.25)
                    VStack(alignment: .leading, spacing: 14) {
                        Text(model.tr("clipboard.delete_selected_confirm", ["count": "\(count)"])).font(.headline)
                        Toggle(model.tr("clipboard.dont_ask_again"), isOn: $clipboard.skipNextConfirmation)
                            .toggleStyle(.checkbox)
                        HStack {
                            Spacer()
                            Button(model.tr("common.cancel")) { clipboard.finishDeletion(confirm: false) }
                            Button(model.tr("agent.delete")) { clipboard.finishDeletion(confirm: true) }
                                .buttonStyle(.borderedProminent).tint(.red)
                        }
                    }
                    .padding(20).frame(width: 310)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
                }
            }
        }
        .overlay(alignment: .top) {
            Rectangle()
                .fill(LumenTheme.hairline(contrast: colorSchemeContrast))
                .frame(height: 0.5)
                .allowsHitTesting(false)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
    }

    private var commandContextBadge: String? {
        if let scope = model.activeScopedDirectory {
            let folderName = (scope as NSString).lastPathComponent
            return L10n.t("rag.scope_prefix", locale: model.resolvedLocale, ["scope": folderName.isEmpty ? scope : folderName])
        }
        if let files = model.activeContext?.filePaths, !files.isEmpty {
            return L10n.t("rag.selected_files_prefix", locale: model.resolvedLocale, ["count": "\(files.count)"])
        }
        if model.activeContext?.textPayload != nil {
            return model.activeContext?.badgeTitle(chinese: model.zh)
        }
        return nil
    }

    @ViewBuilder
    private func inlinePreviewColumn(for state: PanelState) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 6) {
                let previewTitle: String = {
                    switch state.overlay {
                    case .inlinePreview(let hit): return hit.name
                    case .inlinePreviewStandby(let title): return title
                    default: return ""
                    }
                }()
                Text(previewTitle).font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 2)
                Button(action: closeInlinePreview) {
                    keyHint(model.keybindings.label(for: .toggleInlinePreview) ?? "", model.tr("launcher.hide"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(model.tr("ui.close_preview_ed326d"))
            }
            if case .inlinePreview = state.overlay {
                MacInlinePreviewView(
                    state: inlinePreview.state,
                    image: inlinePreview.image,
                    locale: model.resolvedLocale,
                    onWebContainerReady: { [weak inlinePreview] container in
                        inlinePreview?.activeWebContainer = container
                    }
                )
            } else {
                Spacer(minLength: 0)
                Text(model.tr("ui.inline_preview_is_not_available_ee72a9"))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .center)
                Spacer(minLength: 0)
            }
        }
        .padding(12)
        .frame(width: 550)
    }

    private func footer(for state: PanelState) -> some View {
        let isTranslation: Bool
        if case .translation = state.mode { isTranslation = true }
        else { isTranslation = false }
        return HStack(spacing: 12) {
            switch state.mode {
            case .scriptOutput(let execution):
                keyHint("esc", execution.running ? model.tr("common.cancel") : model.tr("ui.close_result_da9291"))
                if execution.command.mode == .fullOutput && execution.hasOutput {
                    keyHint("PgUp/PgDn", model.tr("ui.scroll_090a3c"))
                }
                Spacer(minLength: 8)
            case .translation:
                if translation.activity == .translating {
                    keyHint("esc", model.tr("common.cancel"))
                } else if !translation.output.isEmpty {
                    keyHint("↵", model.tr("common.copy"))
                    if model.activeContext?.canReplaceInPlace == true,
                       let altLabel = model.keybindings.label(for: .alternateAction) {
                        keyHint(altLabel, model.tr("ui.replace_selection_883b75"))
                    }
                    if translation.copied { Text(model.tr("agent.copied")).accessibilityIdentifier("translation-copied") }
                } else if translation.canTranslate {
                    keyHint("↵", model.tr("ui.translate_2be17a"))
                }
                Spacer(minLength: 8)
            case .definition(_, let text, let loading):
                keyHint("esc", model.tr("common.close"))
                if !loading, let text, !text.isEmpty {
                    keyHint("↵", model.tr("common.copy"))
                    keyHint("PgUp/PgDn", model.tr("ui.scroll_090a3c"))
                    if commands.definitionCopied { Text(model.tr("agent.copied")) }
                }
                Spacer(minLength: 8)
            case .imageSetup, .clipboard, .window, .commandCard:
                commandFooter(overlay: state.overlay)
            case .search:
                searchFooter(overlay: state.overlay)
            }
            Button(action: showSettings) {
                Image(systemName: "gearshape").font(.system(size: 12))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(model.tr("common.settings"))
            .help(isTranslation ? model.tr("ui.translation_settings_759809")
                  : model.tr("ui.settings_and_index_details_da8bdb"))
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 15)
        .frame(height: Self.footerHeight)
        .background(.primary.opacity(0.035))
        .overlay(alignment: .top) { Divider() }
    }

    @ViewBuilder private func commandFooter(overlay: PanelOverlay) -> some View {
        switch commands.resolution {
        case .discovery:
            keyHint("↑↓", model.tr("ui.select_859822"))
            keyHint("↵", model.tr("ui.fill_command_a84610"))
        case .clipboard:
            if case .contextMenu = overlay {
                keyHint("↑↓", model.tr("ui.select_action_f78d25"))
                keyHint("↵", model.tr("ui.run_b1b392"))
            } else {
                HStack(spacing: 8) {
                    keyHint("⌃/⌘", model.tr("clipboard.footer_multi_click"))
                    keyHint("⇧", model.tr("clipboard.footer_range"))
                    keyHint("↵", model.tr("clipboard.footer_paste_copy"))
                    keyHint("⌃/⌘↵", model.tr("clipboard.footer_paste_return"))
                    if commands.previewableClip != nil {
                        keyHint("␣", model.tr("clipboard.preview_f1fbb2"))
                    }
                }
                .lineLimit(1)
                .minimumScaleFactor(0.85)
                Button(action: deleteClipboard) {
                    keyHint("⌫", model.tr("agent.delete"))
                }
                .buttonStyle(.borderless)
                .disabled(commands.effectiveSelectedClipIDs.isEmpty)
                Button(action: toggleContextActions) {
                    keyHint(model.keybindings.label(for: .toggleContextMenu) ?? "", model.tr("ui.actions_c3cd63"))
                }
                    .buttonStyle(.borderless)
            }
        case .window:
            keyHint("↑↓", model.tr("ui.select_859822"))
            keyHint("↵", model.tr("ui.apply_cfea41"))
        case .question:
            switch commands.answer {
            case .loading: keyHint("esc", model.tr("common.cancel"))
            case .answer:
                keyHint("↵", model.tr("common.copy"))
                keyHint("PgUp/PgDn", model.tr("ui.scroll_090a3c"))
                if commands.copied { Text(model.tr("agent.copied")) }
            case .failed: keyHint("↵", model.tr("ui.retry_9f5cd8"))
            case .idle: EmptyView()
            }
        default: EmptyView()
        }
        Spacer(minLength: 8)
        Button(model.tr("ui.search_files_6687d7"), action: searchCommandAsFiles)
            .buttonStyle(.borderless)
    }

    @ViewBuilder private func searchFooter(overlay: PanelOverlay) -> some View {
        if model.isImageSearch {
            Label(model.tr("ui.image_content_1cd803"), systemImage: "photo")
        }
        if showsResults {
            if let dialog = model.activeFileDialog {
                switch model.selectedResult {
                case .file(let file):
                    let isDir = file.kind == "directory"
                    let enterLabel = (isDir || dialog.kind == .save)
                        ? model.tr("ui.jump_to_folder_9a03b9")
                        : model.tr("ui.select_in_dialog_fb42c9")
                    keyHint("↵", enterLabel)
                    if isDir && !file.name.lowercased().hasSuffix(".app") {
                        keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                    }
                case .finderFolder:
                    keyHint("↵", model.tr("ui.jump_to_folder_9a03b9"))
                    keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                case .shortcut(let shortcut):
                    if case .folder = shortcut.target {
                        keyHint("↵", model.tr("ui.jump_to_folder_9a03b9"))
                        keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                    } else {
                        keyHint("↵", fileActionTitle(.open))
                    }
                case .snippet:
                    keyHint("↵", model.tr("clipboard.paste"))
                case .calculation:
                    keyHint("↵", model.tr("common.copy"))
                case .dictionary:
                    keyHint("↵", model.tr("ui.define_9954e1"))
                case .bookmark:
                    keyHint("↵", model.tr("common.open"))
                case .calendarEvent(let event):
                    keyHint("↵", event.meetingURL != nil ? model.tr("ui.join_e0d731") : model.tr("common.open"))
                case .reminder:
                    keyHint("↵", model.tr("ui.complete_1f5a1a"))
                case .askAI:
                    keyHint("↵", model.tr("launcher.ask_local_ai"))
                case .contact, .action, .none:
                    keyHint("↵", fileActionTitle(.open))
                }
            } else {
                switch model.selectedResult {
                case .file(let file):
                    keyHint("↵", fileActionTitle(model.primaryFileAction(for: file)))
                    if file.kind == "directory", !file.name.lowercased().hasSuffix(".app") {
                        keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                    } else if file.kind == "file" {
                        if let previewLabel = model.keybindings.label(for: .toggleInlinePreview) {
                            keyHint(previewLabel, model.tr("clipboard.preview_f1fbb2"))
                        }
                        keyHint("⇧↓", model.tr("launcher.multi_select"))
                    }
                case .finderFolder:
                    keyHint("↵", fileActionTitle(.open))
                    keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                case .shortcut(let shortcut):
                    keyHint("↵", fileActionTitle(.open))
                    if case .folder = shortcut.target {
                        keyHint("⇥", model.tr("ui.search_inside_525e6f"))
                    }
                case .snippet:
                    keyHint("↵", model.tr("clipboard.paste"))
                case .calculation:
                    keyHint("↵", model.tr("common.copy"))
                case .dictionary:
                    keyHint("↵", model.tr("ui.define_9954e1"))
                case .bookmark:
                    keyHint("↵", model.tr("common.open"))
                case .calendarEvent(let event):
                    keyHint("↵", event.meetingURL != nil ? model.tr("ui.join_e0d731") : model.tr("common.open"))
                case .reminder:
                    keyHint("↵", model.tr("ui.complete_1f5a1a"))
                case .askAI:
                    keyHint("↵", model.tr("launcher.ask_local_ai"))
                case .contact, .action, .none:
                    keyHint("↵", fileActionTitle(.open))
                }
            }
        }
        if !model.fileIndexingEnabled {
            Label(
                model.tr("status.file_indexing_off"),
                systemImage: "internaldrive"
            )
            .lineLimit(1)
            .accessibilityIdentifier("file-indexing-off-status")
        } else if !model.canSearch {
            Label(model.tr("ui.index_accessible_files_on_this_b49b24"), systemImage: "internaldrive")
                .lineLimit(1)
        }
        if let issue = windowManagement.issue, issue != .permissionRequired {
            Text(issue.title(model)).lineLimit(1).help(issue.title(model))
        } else if let notice = model.searchNotice, !model.visibleResults.isEmpty {
            Text(model.title(for: notice)).lineLimit(1).help(model.title(for: notice))
                .accessibilityIdentifier("launcher-notice")
        }
        Spacer(minLength: 8)
        Button(action: { applyFilterHint("?") }) {
            keyHint("?", showsResults ? model.tr("launcher.help_commands") : model.tr("footer.commands_filters"))
        }
        .buttonStyle(.borderless)
        .help(model.tr("footer.commands_filters_help"))
        .accessibilityIdentifier("query-filter-hints")
        if !model.canSearch && model.fileIndexingEnabled {
            Button(model.tr("ui.build_in_background_da7d59"), action: beginIndex)
                .buttonStyle(.borderless).fontWeight(.semibold)
                .accessibilityIdentifier("build-index")
        } else {
            keyHint("esc", escapeHintLabel(overlay: overlay))
        }
        if model.selectedResult != nil {
            Button(action: toggleContextActions) {
                keyHint(model.keybindings.label(for: .toggleContextMenu) ?? "", model.tr("ui.actions_c3cd63"))
            }
            .buttonStyle(.borderless)
        }
    }

    private func escapeHintLabel(overlay: PanelOverlay) -> String {
        if overlay.isInlinePreview { return model.tr("ui.close_preview_ed326d") }
        if case .contextMenu = overlay { return model.tr("ui.close_actions_e7cb91") }
        if model.activeScopedDirectory != nil && model.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return model.tr("ui.exit_folder_a883ff")
        }
        if model.hasQuery { return model.tr("settings.clear_719ea3") }
        return model.tr("common.close")
    }

    private func keyHint(_ key: String, _ action: String) -> some View {
        HStack(spacing: 4) {
            if !key.isEmpty {
                Text(key).font(.system(size: 10, weight: .semibold, design: .monospaced))
                    .padding(.horizontal, 4.5).padding(.vertical, 1.5)
                    .background(.primary.opacity(0.065), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .strokeBorder(.primary.opacity(0.11), lineWidth: 0.75)
                    }
            }
            Text(action)
        }
        .fixedSize()
        .accessibilityElement(children: .combine)
    }

    private var results: some View {
        let highlight = LauncherHighlight(model.activeHighlightQuery)
        let selection = model.selectedID
        let disambiguatedParents = model.disambiguatedParents
        let installedAITools = LauncherAITools.cachedInstalled()
        let showScrollIndicators = model.visibleResults.count > Self.maximumVisibleRows
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(model.visibleResults) { result in
                        let selected = selection == result.id
                        switch result {
                        case .file(let hit):
                            resultRow(hit, parentLabel: disambiguatedParents[hit.path], highlight: highlight, selected: selected, installedAITools: installedAITools).id(result.id)
                        case .action(let action): actionRow(action, highlight: highlight, selected: selected).id(result.id)
                        case .shortcut(let shortcut):
                            utilityRow(result, title: shortcut.title, detail: shortcut.detail, symbol: shortcut.symbol,
                                       highlight: highlight, selected: selected,
                                       badge: (model.tr("ui.quicklink_61c9eb"), "bolt", false)).id(result.id)
                        case .calculation(let calculation):
                            utilityRow(result, title: calculation.display,
                                       detail: calculation.detail ?? model.tr("ui.return_to_copy_499ed8"),
                                       symbol: "plus.forwardslash.minus", highlight: nil, selected: selected,
                                       badge: calculation.detail != nil ? (model.tr("ui.fx_b66179"), "banknote", false) : nil)
                            .id(result.id)
                        case .dictionary(let dict):
                            utilityRow(result, title: dict.word, detail: dict.summary, symbol: "book.closed",
                                       highlight: highlight, highlightDetail: false, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.tr("ui.dict_3550a4"), "book.closed", false)).id(result.id)
                        case .bookmark(let bookmark):
                            utilityRow(result, title: bookmark.title.isEmpty ? bookmark.domain : bookmark.title,
                                       detail: bookmark.domain.isEmpty ? bookmark.browser : "\(bookmark.domain) · \(bookmark.browser)",
                                       symbol: "safari", highlight: highlight, selected: selected,
                                       badge: (model.tr("ui.bookmark_441da1"), "bookmark", false)).id(result.id)
                        case .contact(let contact):
                            utilityRow(result, title: contact.fullName, detail: contact.subtitle,
                                       symbol: "person.crop.circle", highlight: highlight, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.tr("ui.contact_b37456"), "person.crop.circle", false)).id(result.id)
                        case .calendarEvent(let event):
                            utilityRow(result, title: event.title, detail: "\(event.dateSummary) · \(event.calendarTitle)",
                                       symbol: "calendar", highlight: highlight, selected: selected,
                                       detailTruncation: .tail,
                                       badge: event.meetingURL != nil
                                           ? (model.tr("ui.join_e0d731"), "video", true)
                                           : (model.tr("ui.event_ad8919"), "calendar", false)).id(result.id)
                        case .reminder(let reminder):
                            utilityRow(result, title: reminder.title, detail: "\(reminder.dueSummary) · \(reminder.listTitle)",
                                       symbol: reminder.isCompleted ? "checkmark.circle.fill" : "checklist",
                                       highlight: highlight, selected: selected, detailTruncation: .tail,
                                       badge: (model.tr("ui.reminder_b87a19"), "checklist", false)).id(result.id)
                        case .snippet(let snippet):
                            snippetRow(snippet, highlight: highlight, selected: selected).id(result.id)
                        case .finderFolder(let folder):
                            utilityRow(result, title: folder.name,
                                       detail: (folder.path as NSString).abbreviatingWithTildeInPath,
                                       symbol: "folder.fill", highlight: highlight, selected: selected,
                                       badge: (model.tr("ui.finder_85d939"), "macwindow", true)).id(result.id)
                        case .askAI(let prompt):
                            utilityRow(result, title: prompt,
                                       detail: model.tr("launcher.ask_local_ai_return"),
                                       symbol: "sparkles", highlight: nil, highlightDetail: false, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.tr("window.ask_ai_8dbaeb"), "sparkles", true)).id(result.id)
                        }
                    }
                }
                .padding(.horizontal, 10)
            }
            .scrollIndicators(showScrollIndicators ? .automatic : .hidden)
            .onChange(of: selection) { _, value in
                guard let value else { return }
                if value == model.visibleResults.first?.id {
                    proxy.scrollTo(value, anchor: .top)
                } else if value == model.visibleResults.last?.id {
                    proxy.scrollTo(value, anchor: .bottom)
                } else {
                    proxy.scrollTo(value)
                }
            }
            .onChange(of: model.scrollResetToken) { _, _ in
                if let first = model.visibleResults.first?.id {
                    proxy.scrollTo(first, anchor: .top)
                }
            }
            .onKeyPress(.upArrow) { moveSelection(-1); return .handled }
            .onKeyPress(.downArrow) { moveSelection(1); return .handled }
            .onKeyPress(keys: [.return]) { press in
                guard press.modifiers.isEmpty, let result = model.selectedResult else { return .ignored }
                open(result)
                return .handled
            }
        }
    }

    private var windowRowsView: some View {
        let filterQuery: String = {
            if case .window(let payload) = commands.resolution { return payload }
            return ""
        }()
        let highlight = LauncherHighlight(filterQuery)
        let selection = commands.windowSelection
        let showScrollIndicators = commands.windowRows.count > Self.maximumVisibleRows
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(Array(commands.windowRows.enumerated()), id: \.element.id) { index, action in
                        actionRow(action, highlight: highlight, selected: selection == index)
                            .id(action.id)
                    }
                }
                .padding(.horizontal, 10)
            }
            .scrollIndicators(showScrollIndicators ? .automatic : .hidden)
            .onChange(of: selection) { _, index in
                if commands.windowRows.indices.contains(index) {
                    proxy.scrollTo(commands.windowRows[index].id)
                }
            }
        }
    }

    private var contextRows: some View {
        let showScrollIndicators = contextActions.items.count > Self.maximumVisibleRows
        return ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(Array(contextActions.items.enumerated()), id: \.element.id) { index, item in
                    Button {
                        contextActions.run(index)
                    } label: {
                        Label(item.title, systemImage: item.symbol)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10)
                            .frame(height: 44)
                            .modifier(ResultRowChrome(selected: contextActions.selected == index))
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(contextActions.selected == index ? .isSelected : [])
                }
            }.padding(.horizontal, 8)
        }
        .scrollIndicators(showScrollIndicators ? .automatic : .hidden)
    }

    private func snippetRow(_ snippet: SavedSnippet, highlight: LauncherHighlight, selected: Bool) -> some View {
        let expanded = model.snippets.expand(snippet, liveClipboardText: clipboard.currentPasteboardPreviewText())
        let titleText = snippet.displayTitle
        let expandedSingleLine = expanded
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        let rawSingleLine = snippet.content
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        let detailText: String = {
            if !expandedSingleLine.isEmpty && expandedSingleLine != titleText {
                return expandedSingleLine
            }
            if ClipboardTemplateExpander.containsVariables(snippet.content) {
                return rawSingleLine
            }
            return model.tr("ui.snippet_657d1e")
        }()

        return HStack(spacing: 10) {
            Image(systemName: "text.quote").frame(width: 28, height: 28)
                .foregroundStyle(selected ? Color.accentColor : .secondary)
                .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 6))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(highlight.text(titleText, size: 13, colorScheme: colorScheme, mode: .action, selected: selected))
                    .font(.system(size: 13, weight: .medium)).lineLimit(1).truncationMode(.tail)
                Text(verbatim: detailText)
                    .font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                    .help(expanded)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 6) {
                if snippet.pinnedToHome {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .accessibilityLabel(model.tr("ui.pinned_to_home_82ec46"))
                }
                Text(verbatim: snippet.alias)
                    .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6).padding(.vertical, 2)
                    .background(Color.primary.opacity(0.075), in: Capsule())
                    .lineLimit(1)
            }
            .fixedSize()
        }
        .padding(.horizontal, 8)
        .frame(height: 44)
        .modifier(ResultRowChrome(selected: selected))
        .overlay { ActionRowClickView { selectRow(.snippet(snippet), $0 == 2) }.accessibilityHidden(true) }
        .contextMenu {
            ForEach(contextItemsForResult(.snippet(snippet))) { actionItem in
                Button {
                    actionItem.perform()
                } label: {
                    Label(actionItem.title, systemImage: actionItem.symbol)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(model.tr("clipboard.paste"))) { open(.snippet(snippet)) }
    }

    private func utilityRow(_ result: LauncherResult, title: String, detail: String, symbol: String,
                            highlight: LauncherHighlight?, highlightDetail: Bool = true, selected: Bool,
                            detailTruncation: Text.TruncationMode = .middle,
                            badge: (title: String, symbol: String, emphasized: Bool)? = nil) -> some View {
        return HStack(spacing: 10) {
            if case .shortcut(let shortcut) = result, let action = model.application(for: shortcut) {
                ActionResultIcon(action: action, image: ApplicationIcons.Key(action).flatMap { applicationIcons.images[$0] },
                                 selected: selected)
            } else {
                Image(systemName: symbol).frame(width: 28, height: 28)
                    .foregroundStyle(selected ? Color.accentColor : .secondary)
                    .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 6))
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(highlight?.text(title, size: 13, colorScheme: colorScheme, mode: .action, selected: selected) ?? AttributedString(title))
                    .font(.system(size: 13, weight: .medium)).lineLimit(1).truncationMode(.tail)
                Text((highlightDetail ? highlight?.text(detail, size: 11, colorScheme: colorScheme, selected: selected) : nil) ?? AttributedString(detail))
                    .font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1).truncationMode(detailTruncation)
                    .help(detail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let badge {
                ResultCategory(title: badge.title, symbol: badge.symbol, emphasized: badge.emphasized)
            }
        }
        .padding(.horizontal, 8)
        .frame(height: 44)
        .modifier(ResultRowChrome(selected: selected))
        .overlay { ActionRowClickView { selectRow(result, $0 == 2) }.accessibilityHidden(true) }
        .contextMenu {
            ForEach(contextItemsForResult(result)) { item in
                Button {
                    item.perform()
                } label: {
                    Label(item.title, systemImage: item.symbol)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(model.tr("ui.run_b1b392"))) { open(result) }
    }

    private var emptyResultsLabel: String {
        if let notice = model.searchNotice {
            if model.isImageSearch {
                return model.tr("ui.image_search_failed_check_the_b86637")
            }
            return model.title(for: notice)
        }
        if !model.canSearch && model.fileIndexingEnabled {
            if model.isIndexing || model.watchState == .starting {
                return model.tr("launcher.building_index")
            }
            switch model.indexPhase {
            case .checking:
                return model.tr("launcher.checking_index")
            case .needsIndex:
                return model.tr("launcher.index_not_built")
            case .unreadable:
                return model.tr("launcher.index_unreadable")
            case .ready:
                break
            }
        }
        if model.searching {
            return model.tr("ui.searching_1a6a5b")
        }
        if model.semanticBusy {
            return model.tr("ui.no_literal_matches_checking_related_7c7b5d")
        }
        return model.isImageSearch ? model.tr("ui.no_close_image_matches_63f73c")
            : model.tr("ui.no_matches_cd0af6")
    }

    private func actionRow(_ action: LaunchAction, highlight: LauncherHighlight, selected: Bool) -> some View {
        let category: ResultCategory
        let detail: String?
        switch action.destination {
        case .application(let url, _):
            category = ResultCategory(title: model.tr("ui.app_fc4a69"), symbol: "app")
            detail = (url.path as NSString).abbreviatingWithTildeInPath
        case .settings:
            category = ResultCategory(title: model.tr("ui.system_settings_142fad"), symbol: "gearshape")
            detail = nil
        case .system(let operation):
            category = ResultCategory(title: model.tr("ui.system_action_2b8752"), symbol: "bolt")
            if case .define(let word) = operation { detail = word }
            else { detail = nil }
        case .window:
            category = ResultCategory(title: model.tr("ui.window_management_483e7a"), symbol: "macwindow")
            detail = nil
        case .executable(let command):
            switch command.source {
            case .script(_, _, let name, _):
                category = ResultCategory(title: model.tr("ui.local_script_2e1668"), symbol: "terminal")
                detail = command.description.isEmpty ? (command.alias.isEmpty ? name : command.alias) : command.description
            case .shortcut:
                category = ResultCategory(title: model.tr("ui.apple_shortcut_fe588b"), symbol: "square.stack")
                detail = nil
            }
        }
        let title = action.title(chinese: model.zh)
        return HStack(spacing: 10) {
            ActionResultIcon(action: action, image: ApplicationIcons.Key(action).flatMap { applicationIcons.images[$0] },
                             selected: selected)
            VStack(alignment: .leading, spacing: 2) {
                Text(highlight.text(title, size: 13, colorScheme: colorScheme, mode: .action, selected: selected))
                    .font(.system(size: 13, weight: .medium)).lineLimit(1)
                if let detail {
                    Text(highlight.text(detail, size: 11, colorScheme: colorScheme, selected: selected))
                        .font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1)
                        .truncationMode(.middle).help(detail)
                }
            }
            Spacer(minLength: 2)
            category
        }
        .padding(.horizontal, 8)
        .frame(height: 44)
        .modifier(ResultRowChrome(selected: selected))
        .overlay { ActionRowClickView { selectRow(.action(action), $0 == 2) }.accessibilityHidden(true) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(model.tr("common.open"))) { open(.action(action)) }
        .accessibilityIdentifier(action.id)
    }

    static func disambiguatedParentMap(for hits: [SearchHit]) -> [String: String] {
        var groups: [String: [SearchHit]] = [:]
        for hit in hits {
            groups[hit.name.lowercased(), default: []].append(hit)
        }
        var result: [String: String] = [:]
        for (_, siblings) in groups where siblings.count >= 2 {
            let parents = siblings.map { (($0.path as NSString).deletingLastPathComponent as NSString).abbreviatingWithTildeInPath }
            let segLists = parents.map { $0.split(separator: "/").map(String.init) }
            let maxDepth = segLists.map(\.count).max() ?? 0
            guard maxDepth > 0 else { continue }
            var chosenDepth = maxDepth
            for depth in 1...maxDepth {
                var seen = Set<String>()
                var allUnique = true
                for segs in segLists {
                    let start = max(0, segs.count - depth)
                    let tail = segs[start...].joined(separator: "/").lowercased()
                    if !seen.insert(tail).inserted {
                        allUnique = false
                        break
                    }
                }
                if allUnique {
                    chosenDepth = depth
                    break
                }
            }
            for (idx, hit) in siblings.enumerated() {
                let segs = segLists[idx]
                if segs.isEmpty || chosenDepth >= segs.count {
                    result[hit.path] = parents[idx]
                } else {
                    let tail = segs[(segs.count - chosenDepth)...].joined(separator: "/")
                    result[hit.path] = "…/\(tail)"
                }
            }
        }
        return result
    }

    private func resultRow(_ hit: SearchHit, parentLabel: String? = nil, highlight: LauncherHighlight, selected: Bool, installedAITools: [LauncherAITool] = []) -> some View {
        fileRow(hit, parentLabel: parentLabel, highlight: highlight, selected: selected, installedAITools: installedAITools).onDrag {
            guard hit.isResident, model.containsCurrentFile(hit), let url = LocalFile.dragURL(for: hit) else {
                return NSItemProvider()
            }
            return NSItemProvider(object: url as NSURL)
        }
    }

    private func fileRow(_ hit: SearchHit, parentLabel: String? = nil, highlight: LauncherHighlight, selected: Bool, installedAITools: [LauncherAITool] = []) -> some View {
        let folder = hit.kind == "directory"
        let isMultiSelected = model.isFileSelected(hit.path)
        return HStack(spacing: 10) {
            if isMultiSelected || !model.selectedFilePaths.isEmpty {
                Button {
                    toggleFileSelection(hit.path)
                } label: {
                    Image(systemName: isMultiSelected ? "checkmark.circle.fill" : "circle")
                        .font(.system(size: 14))
                        .foregroundStyle(isMultiSelected ? LumenTheme.amber : LumenTheme.textTertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isMultiSelected
                                    ? model.tr("launcher.deselect_item", ["name": "\(hit.name)"])
                                    : model.tr("launcher.select_item_for_ai", ["name": "\(hit.name)"]))
            }
            FileTypeIcon(hit: hit, directory: folder, size: hit.hasPreview ? 32 : 28)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text(highlight.text(hit.name, size: 13, colorScheme: colorScheme, mode: .name, selected: selected))
                        .font(.system(size: 13, weight: .medium)).lineLimit(1)
                    if hit.isResident, let category = fileCategory(hit, folder: folder) {
                        Spacer(minLength: 2)
                        category
                    }
                }
                let parent = parentLabel ?? ((hit.path as NSString).deletingLastPathComponent as NSString).abbreviatingWithTildeInPath
                Text(highlight.text(parent, size: 11, colorScheme: colorScheme, selected: selected))
                    .font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    .help(hit.path)
                if hit.hasPreview, let snippet = hit.snippet {
                    let cleanSnippet = Self.cleanedSnippet(snippet)
                    HStack(spacing: 6) {
                        if let page = hit.pdf_page {
                            Text(model.tr("launcher.page_number", ["page": "\(page)"])).fontWeight(.medium).fixedSize()
                        }
                        Text(highlight.text(cleanSnippet, size: 11, colorScheme: colorScheme, selected: selected)).lineLimit(1)
                    }.font(.system(size: 11)).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if hit.isPlaceholder {
                Label(model.tr("ui.online_only_f79cb9"), systemImage: "icloud")
                    .font(.caption).foregroundStyle(.secondary).fixedSize()
            }
        }
        .padding(.horizontal, 8)
        .frame(height: Self.rowHeight(hit))
        .modifier(ResultRowChrome(selected: selected))
        .onTapGesture { selectRow(.file(hit), false) }
        .simultaneousGesture(TapGesture(count: 2).onEnded { selectRow(.file(hit), true) })
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(fileActionTitle(.open))) { fileAction(.open, hit) }
        .accessibilityAction(named: Text(fileActionTitle(.reveal))) { fileAction(.reveal, hit) }
        .accessibilityActions {
            if hit.kind == "file" && !hit.name.lowercased().hasSuffix(".app") {
                Button(model.tr("ui.inline_preview_5a0ed8")) { fileAction(.preview, hit) }
            }
            Button(model.tr("ui.copy_name_ba659e")) { fileAction(.copyName, hit) }
            Button(model.tr("ui.copy_path_dc3431")) { fileAction(.copyPath, hit) }
        }
        .contextMenu {
            let primary = model.primaryFileAction(for: hit)
            let secondary = model.secondaryFileAction(for: hit)
            Button("\(fileActionTitle(primary)) · ↵") { fileAction(primary, hit) }
            Button("\(fileActionTitle(secondary)) · ⌘↵") { fileAction(secondary, hit) }
            Button(model.tr("ui.inline_preview_y_4fde24")) { fileAction(.preview, hit) }
                .disabled(hit.kind != "file" || hit.name.lowercased().hasSuffix(".app"))
            if hit.kind == "file" {
                Button(fileActionTitle(.searchInFolder)) { fileAction(.searchInFolder, hit) }
            }
            Divider()
            Button(isMultiSelected
                   ? model.tr("launcher.deselect_file")
                   : model.tr("launcher.select_for_ai_hint")) {
                toggleFileSelection(hit.path)
            }
            Button(model.tr("ui.copy_name_c_f946e6")) { fileAction(.copyName, hit) }
            Button(model.tr("ui.copy_path_c_152b5c")) { fileAction(.copyPath, hit) }
            Button(fileActionTitle(.copyFile)) { fileAction(.copyFile, hit) }
            Button(fileActionTitle(.openInTerminal)) { fileAction(.openInTerminal, hit) }
            Menu(model.tr("ui.open_in_ai_tool")) {
                let aiTools = installedAITools
                if aiTools.isEmpty {
                    Text(model.tr("ui.no_ai_tools_detected"))
                } else {
                    ForEach(aiTools) { tool in
                        Button(tool.displayName) { fileAction(.openInAITool(tool), hit) }
                    }
                }
            }
        }
    }

    private func fileActionTitle(_ action: FileAction) -> String {
        switch action {
        case .open: return model.tr("common.open")
        case .reveal: return model.tr("settings.show_in_finder_f1ec2b")
        case .preview: return model.tr("ui.inline_preview_5a0ed8")
        case .copyName: return model.tr("ui.copy_name_ba659e")
        case .copyPath: return model.tr("ui.copy_path_dc3431")
        case .copyFile: return model.tr("ui.copy_file_e1199d")
        case .openInTerminal: return model.tr("agent.open_in_terminal")
        case .openInAITool(let tool): return tool.displayName
        case .openWith: return model.tr("ui.open_with_a1d3c7")
        case .searchInFolder: return model.tr("ui.search_in_parent_folder_c7d3ed")
        }
    }

    private func fileCategory(_ hit: SearchHit, folder: Bool) -> ResultCategory? {
        if hit.isSemanticCandidate {
            return ResultCategory(title: model.relatedExcerptsLabel, symbol: "text.quote", emphasized: true)
        }
        if hit.isImageMatch { return ResultCategory(title: model.tr("ui.image_content_1cd803"), symbol: "photo") }
        return nil
    }

    /// Strips raw Markdown formatting markers (`**`, `__`, `` ` ``, `#` headings) for clean single-line row excerpts.
    private static func cleanedSnippet(_ raw: String) -> String {
        var s = raw
            .replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "__", with: "")
            .replacingOccurrences(of: "`", with: "")
        // Strip leading or inline Markdown heading markers (# , ## , ### ...)
        var out = String()
        out.reserveCapacity(s.count)
        let chars = Array(s)
        var i = 0
        while i < chars.count {
            if chars[i] == "#", i == 0 || chars[i - 1].isWhitespace {
                var j = i
                while j < chars.count && chars[j] == "#" { j += 1 }
                if j < chars.count && chars[j].isWhitespace {
                    i = j + 1
                    continue
                }
            }
            out.append(chars[i])
            i += 1
        }
        s = out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return s.isEmpty ? raw : s
    }
}

private struct ResultCategory: View {
    let title: String
    let symbol: String
    var emphasized = false

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: symbol).accessibilityHidden(true)
            Text(title)
        }
        .font(.system(size: 10, weight: .medium))
        .foregroundStyle(emphasized ? .primary : .secondary)
        .padding(.horizontal, 6).padding(.vertical, 2)
        .background(emphasized ? Color.accentColor.opacity(0.13) : Color.primary.opacity(0.055), in: Capsule())
        .fixedSize()
    }
}

struct ResultRowChrome: ViewModifier {
    let selected: Bool
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast

    func body(content: Content) -> some View {
        content
            .background {
                if selected {
                    let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
                    shape
                        .fill(Color.accentColor.opacity(colorScheme == .dark ? 0.17 : 0.13))
                        .overlay(
                            shape.strokeBorder(
                                Color.accentColor.opacity(
                                    contrast == .increased ? 0.55 : (colorScheme == .dark ? 0.30 : 0.18)
                                ),
                                lineWidth: contrast == .increased ? 1.25 : 1
                            )
                        )
                        .padding(.vertical, 1)
                }
            }
            .contentShape(Rectangle())
    }
}

@MainActor
private struct ActionRowClickView: NSViewRepresentable {
    let click: (Int) -> Void

    func makeNSView(context: Context) -> ActionRowClickTarget { ActionRowClickTarget() }
    func updateNSView(_ view: ActionRowClickTarget, context: Context) { view.click = click }
}

// Launch actions are not draggable. Use the native mouseUp click count rather than
// inferring a double click from SwiftUI gesture timing or NSApp.currentEvent.
final class ActionRowClickTarget: NSView {
    var click: ((Int) -> Void)?

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDown(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {
        if bounds.contains(convert(event.locationInWindow, from: nil)) { click?(event.clickCount) }
    }
}

private actor FileIconCache {
    static let shared = FileIconCache()

    private enum Entry {
        case image(CGImage), unavailable
    }

    private let capacity = 128
    private var entries: [String: Entry] = [:]
    private var recent: [String] = []

    func icon(for path: String, directory: Bool) async -> CGImage? {
        if let existing = entries[path] {
            touch(path)
            if case .image(let image) = existing { return image }
            return nil
        }
        guard !Task.isCancelled else { return nil }
        let loaded: CGImage? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let image = withNoDatalessMaterialization { () -> CGImage? in
                    guard SearchHit.existsOnDisk(at: path, kind: directory ? "directory" : "file",
                                                 permitsDatalessLeaf: false) else { return nil }
                    let url = URL(fileURLWithPath: path, isDirectory: directory)
                    guard !LocalFile.isUbiquitousPlaceholder(url) else { return nil }
                    let icon = NSWorkspace.shared.icon(forFile: path)
                    var rect = NSRect(x: 0, y: 0, width: 64, height: 64)
                    return icon.cgImage(forProposedRect: &rect, context: nil, hints: nil)
                }
                continuation.resume(returning: image)
            }
        }
        guard !Task.isCancelled else { return nil }
        entries[path] = loaded.map(Entry.image) ?? .unavailable
        touch(path)
        return loaded
    }

    private func touch(_ path: String) {
        recent.removeAll { $0 == path }
        recent.append(path)
        if recent.count > capacity {
            entries.removeValue(forKey: recent.removeFirst())
        }
    }
}

// Render instant UTType artwork first; resolve native icons asynchronously only for resident files under NoMaterialization.
@MainActor
private struct FileTypeIcon: View {
    let hit: SearchHit
    let directory: Bool
    var size: CGFloat = 28
    @State private var resolved: CGImage?
    private static var icons: [UTType: NSImage] = [:]

    private var artwork: NSImage {
        let ext = (hit.name as NSString).pathExtension
        let type: UTType = directory ? .folder
            : (ext.isEmpty ? .data : UTType(filenameExtension: ext) ?? .data)
        if let cached = Self.icons[type] { return cached }
        let icon = NSWorkspace.shared.icon(for: type)
        if Self.icons.count < 96 { Self.icons[type] = icon }
        return icon
    }

    private var canLoadNativeIcon: Bool { hit.isResident && !hit.isPlaceholder }

    var body: some View {
        Group {
            if let resolved {
                Image(decorative: resolved, scale: 2)
                    .renderingMode(.original).resizable().interpolation(.high).scaledToFit()
            } else {
                Image(nsImage: artwork).resizable().scaledToFit()
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
        .task(id: canLoadNativeIcon ? hit.path : "") {
            guard canLoadNativeIcon else { resolved = nil; return }
            resolved = await FileIconCache.shared.icon(for: hit.path, directory: directory)
        }
    }
}

private struct ActionResultIcon: View {
    let action: LaunchAction
    let image: CGImage?
    let selected: Bool

    var body: some View {
        let isApplication = ApplicationIcons.Key(action) != nil
        Group {
            if let image {
                Image(decorative: image, scale: 1).renderingMode(.original).resizable().interpolation(.high).scaledToFit()
                    .frame(width: 28, height: 28)
            } else {
                Group {
                    if let symbol = NSImage(systemSymbolName: action.symbol, accessibilityDescription: nil)
                        ?? NSImage(systemSymbolName: isApplication ? "app" : "gearshape", accessibilityDescription: nil) {
                        Image(nsImage: symbol)
                            .renderingMode(.template).resizable().scaledToFit()
                            .frame(width: 16, height: 16)
                    } else {
                        Text(isApplication ? "▣" : "⚙").font(.system(size: 14, weight: .medium))
                    }
                }
                .foregroundStyle(selected ? Color.accentColor : .secondary)
                .frame(width: 28, height: 28)
                .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 6))
            }
        }
        .frame(width: 28, height: 28)
        .accessibilityHidden(true)
    }
}

@MainActor
extension Launcher {
    var canStartIndexFromLauncher: Bool {
        fileIndexingEnabled && indexWork == nil && (indexPhase == .needsIndex || indexPhase == .unreadable || scopePending ||
                             (indexPhase == .ready && watchState == .needsSetup))
    }

    var launcherActivityTitle: String? {
        guard fileIndexingEnabled, !canSearch else { return nil }
        return activityTitle
    }

    var activityTitle: String {
        if !fileIndexingEnabled {
            return tr("status.file_indexing_off")
        }
        if isIndexing || watchProgress != nil || watchState == .starting {
            switch activeProgress?.phase {
            case "preparing": return tr("ui.preparing_index_c39057")
            case "finalizing", "done": return tr("ui.saving_index_528d9c")
            case "scanning": return tr("ui.scanning_files_8aca42")
            default: return tr("ui.indexing_in_background_ce1300")
            }
        }
        if contentRunning { return tr("ui.indexing_document_content_8a9d83") }
        if indexWork == .embeddings { return tr("ui.building_semantic_index_c7c5b3") }
        if scopePending || indexPhase == .unreadable { return tr("ui.index_needs_attention_0f5663") }
        switch indexPhase {
        case .checking: return tr("ui.checking_index_a4cbca")
        case .needsIndex: return tr("ui.index_accessible_files_on_this_b49b24")
        case .ready, .unreadable:
            if watchState == .running { return tr("ui.watching_file_changes_4f4362") }
            if watchState == .failed { return tr("ui.file_watching_stopped_8aefdb") }
            if watchState == .needsSetup { return tr("ui.rebuild_to_enable_live_updates_721a5e") }
            return tr("ui.index_ready_5207f2")
        }
    }

    var activityMetrics: String? {
        guard let progress = activeProgress else { return nil }
        let elapsed = durationText(Double(progress.elapsed_ms) / 1_000)
        let entries = progress.entries.formatted()
        let eta = progress.eta.map {
            let duration = durationText($0)
            return tr("launcher.about_duration_left", ["duration": "\(duration)"])
        } ?? tr("ui.eta_unavailable_bac218")
        return tr("launcher.index_progress_stats", ["entries": "\(entries)", "elapsed": "\(elapsed)", "eta": "\(eta)"])
    }

    private func durationText(_ seconds: TimeInterval) -> String {
        Duration.seconds(seconds.rounded()).formatted(.units(allowed: [.hours, .minutes, .seconds],
                                                            width: .abbreviated, maximumUnitCount: 2)
            .locale(resolvedLocale.foundationLocale))
    }
}

struct FileDialogBanner: View {
    static let launcherHeight: CGFloat = 34
    let dialog: FileDialogContext
    let chinese: Bool
    var locale: LumenLocale? = nil
    let dismiss: () -> Void

    private var effectiveLocale: LumenLocale { locale ?? (chinese ? .zhHans : .en) }

    var body: some View {
        let modeLabel = L10n.t(dialog.kind == .save ? "common.save" : "common.open", locale: effectiveLocale)
        let title = L10n.t(
            "launcher.quick_switch_title",
            locale: effectiveLocale,
            ["app": dialog.appName, "mode": modeLabel]
        )
        HStack(spacing: 8) {
            Image(systemName: "folder.badge.gearshape")
                .font(.system(size: 11.5))
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            Text(verbatim: title)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 8)
            Button(action: dismiss) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(chinese ? "关闭快速切换" : "Dismiss Quick Switch")
            .accessibilityIdentifier("file-dialog-banner-close")
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.accentColor.opacity(0.09))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("file-dialog-banner")
    }
}

struct SelectionContextBanner: View {
    static let launcherHeight: CGFloat = 30
    let context: CapturedContext
    let chinese: Bool
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: context.filePaths.isEmpty ? "text.quote" : "doc.on.doc")
                .font(.system(size: 11))
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            Text(verbatim: context.badgeTitle(chinese: chinese))
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .fixedSize()
            if let preview = previewSnippet {
                Text(verbatim: preview)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            Spacer(minLength: 8)
            Text("⌘⇧⌫")
                .font(.system(size: 10, weight: .semibold, design: .monospaced))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 4.5)
                .padding(.vertical, 1.5)
                .background(.primary.opacity(0.065), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 4, style: .continuous)
                        .strokeBorder(.primary.opacity(0.11), lineWidth: 0.75)
                }
                .fixedSize()
                .accessibilityIdentifier("selection-context-banner-shortcut")
            Button(action: dismiss) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(chinese ? "清除附带上下文" : "Clear Attached Context")
            .accessibilityIdentifier("selection-context-banner-close")
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.primary.opacity(0.045))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("selection-context-banner")
    }

    private var previewSnippet: String? {
        if let text = context.textPayload {
            let singleLine = text
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
                .joined(separator: " ")
            return singleLine.isEmpty ? nil : singleLine
        }
        guard !context.filePaths.isEmpty else { return nil }
        return context.filePaths.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ")
    }
}

struct DirectoryScopeHeaderChip: View {
    let breadcrumbs: [String]
    let chinese: Bool
    let clear: () -> Void

    var body: some View {
        let displayed = breadcrumbs.count > 2
            ? ["…"] + Array(breadcrumbs.suffix(2))
            : breadcrumbs
        HStack(spacing: 4) {
            Image(systemName: "folder.fill")
                .font(.system(size: 11))
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            Text(verbatim: displayed.joined(separator: " › "))
                .font(.system(size: 12, weight: .medium))
                .lineLimit(1)
                .truncationMode(.middle)
            Button(action: clear) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(chinese ? "退出目录范围" : "Clear Directory Scope")
            .accessibilityIdentifier("directory-scope-chip-clear")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .frame(maxWidth: 260)
        .background(Color.accentColor.opacity(0.12), in: Capsule())
        .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.24), lineWidth: 0.75))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("directory-scope-chip")
    }
}

struct FolderAliasHeaderPill: View {
    let title: String
    let alias: String

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: "folder.fill")
                .font(.system(size: 10.5))
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            Text(verbatim: title.isEmpty ? alias : title)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3.5)
        .frame(maxWidth: 165)
        .background(Color.primary.opacity(0.06), in: Capsule())
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("folder-alias-pill")
    }
}

struct WindowAccessibilityBanner: View {
    static let launcherHeight: CGFloat = 66
    let model: Launcher
    let clipboard: Bool
    let openSettings: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "accessibility").font(.title2).foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(clipboard
                     ? model.tr("clipboard.accessibility_denied_paste")
                     : WindowActionIssue.permissionRequired.title(model))
                    .font(.callout.weight(.semibold))
                Text(model.tr("ui.enable_lumen_in_privacy_security_ea528c"))
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Button(model.tr("ui.open_accessibility_settings_84bfba"), action: openSettings)
                .accessibilityIdentifier("window-accessibility-settings")
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
        .padding(.horizontal, 12)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("window-accessibility-banner")
    }
}

struct FullDiskAccessBanner: View {
    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")!
    let model: Launcher
    let unreadableCount: Int
    let unverifiedCount: Int
    let openSettings: () -> Void

    private var detailText: String {
        var parts: [String] = []
        if unreadableCount > 0 {
            parts.append(model.tr("launcher.folders_unreadable", ["count": "\(unreadableCount.formatted())"]))
        }
        if unverifiedCount > 0 {
            parts.append(model.tr("launcher.items_unavailable", ["count": "\(unverifiedCount.formatted())"]))
        }
        let summary = parts.joined(separator: model.zh ? "，" : ", ")
        let prefix = summary.isEmpty ? "" : "\(summary)\(model.zh ? "。" : ". ")"
        return prefix + model.tr("launcher.fda_banner_desc")
    }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "lock.shield")
                .font(.title3)
                .foregroundStyle(SettingsTheme.amber)
                .padding(.top, 2)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(model.tr("launcher.fda_banner_title"))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(SettingsTheme.textPrimary)
                Text(detailText)
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(model.tr("launcher.fda_banner_open"), action: openSettings)
                .buttonStyle(LumenSecondaryButtonStyle())
                .fixedSize()
                .accessibilityIdentifier("settings.full-disk-access.open")
        }
        .padding(12)
        .background(SettingsTheme.amber.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(SettingsTheme.amber.opacity(0.28), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("settings.full-disk-access.banner")
    }
}

struct QueryFilterHint: Identifiable, Equatable {
    let code: String
    let desc: String
    let replacement: String
    let primary: Bool
    var id: String { code + "|" + replacement }
}

enum QueryFilterHints {
    static func suggestions(for raw: String) -> [QueryFilterHint]? {
        guard !raw.isEmpty, raw.last?.isWhitespace == false else { return nil }
        let lastSpace = raw.lastIndex(where: \.isWhitespace)
        let prefixBase = lastSpace.map { String(raw[...$0]) } ?? ""
        let token = lastSpace.map { String(raw[raw.index(after: $0)...]) } ?? raw
        let lower = token.lowercased()
        guard !lower.isEmpty else { return nil }

        let sizeLabel = "\(L10n.t("filter.hint_size")) (s:)"
        let modLabel = "\(L10n.t("filter.hint_modified")) (m:)"
        let kindLabel = L10n.t("filter.hint_kind")
        let extLabel = L10n.t("filter.hint_ext")

        switch lower {
        case "s", "si", "siz", "size", "sz":
            return [
                QueryFilterHint(code: "size:", desc: sizeLabel, replacement: "\(prefixBase)size:", primary: true),
                QueryFilterHint(code: "size:>10mb", desc: "", replacement: "\(prefixBase)size:>10mb ", primary: false),
                QueryFilterHint(code: "size:>100mb", desc: "", replacement: "\(prefixBase)size:>100mb ", primary: false),
                QueryFilterHint(code: "size:<1mb", desc: "", replacement: "\(prefixBase)size:<1mb ", primary: false),
            ]
        case "m", "mo", "mod", "modi", "modif", "modifi", "modifie", "modified", "mt", "mti", "mtim", "mtime":
            return [
                QueryFilterHint(code: "modified:", desc: modLabel, replacement: "\(prefixBase)modified:", primary: true),
                QueryFilterHint(code: "modified:today", desc: "", replacement: "\(prefixBase)modified:today ", primary: false),
                QueryFilterHint(code: "modified:week", desc: "", replacement: "\(prefixBase)modified:week ", primary: false),
                QueryFilterHint(code: "modified:7d", desc: "", replacement: "\(prefixBase)modified:7d ", primary: false),
                QueryFilterHint(code: "modified:30d", desc: "", replacement: "\(prefixBase)modified:30d ", primary: false),
            ]
        case "k", "ki", "kin", "kind":
            return [
                QueryFilterHint(code: "kind:", desc: kindLabel, replacement: "\(prefixBase)kind:", primary: true),
                QueryFilterHint(code: "kind:folder", desc: "", replacement: "\(prefixBase)kind:folder ", primary: false),
                QueryFilterHint(code: "kind:doc", desc: "", replacement: "\(prefixBase)kind:doc ", primary: false),
                QueryFilterHint(code: "kind:image", desc: "", replacement: "\(prefixBase)kind:image ", primary: false),
                QueryFilterHint(code: "kind:code", desc: "", replacement: "\(prefixBase)kind:code ", primary: false),
            ]
        case "e", "ex", "ext":
            return [
                QueryFilterHint(code: "ext:", desc: extLabel, replacement: "\(prefixBase)ext:", primary: true),
                QueryFilterHint(code: "ext:pdf", desc: "", replacement: "\(prefixBase)ext:pdf ", primary: false),
                QueryFilterHint(code: "ext:md", desc: "", replacement: "\(prefixBase)ext:md ", primary: false),
                QueryFilterHint(code: "ext:docx", desc: "", replacement: "\(prefixBase)ext:docx ", primary: false),
                QueryFilterHint(code: "ext:xlsx", desc: "", replacement: "\(prefixBase)ext:xlsx ", primary: false),
            ]
        default:
            break
        }

        guard let colon = lower.firstIndex(of: ":"), colon > lower.startIndex else { return nil }
        let key = String(lower[..<colon])
        let val = String(lower[lower.index(after: colon)...])
        let rawPrefix = String(token[...token.index(token.startIndex, offsetBy: lower.distance(from: lower.startIndex, to: colon))])
        let presets: [String]
        switch key {
        case "size", "sz", "s":
            presets = [">10mb", ">100mb", "<1mb", "1mb..50mb"]
        case "modified", "mtime", "date", "mod", "m":
            presets = ["today", "yesterday", "week", "7d", "30d"]
        case "kind":
            presets = ["folder", "doc", "image", "video", "code", "archive"]
        case "ext":
            presets = ["pdf", "md", "docx", "xlsx", "png"]
        default:
            return nil
        }
        let matches = presets.filter { $0.hasPrefix(val) && $0 != val }
        guard !matches.isEmpty else { return nil }
        return matches.enumerated().map { idx, preset in
            QueryFilterHint(
                code: "\(rawPrefix)\(preset)",
                desc: "",
                replacement: "\(prefixBase)\(rawPrefix)\(preset) ",
                primary: idx == 0
            )
        }
    }
}

struct QueryFilterHintBar: View {
    static let launcherHeight: CGFloat = 30
    let hints: [QueryFilterHint]
    let apply: (String) -> Void

    var body: some View {
        HStack(spacing: 6) {
            Text(L10n.t("filter.hint_label"))
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(.secondary)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 5) {
                    ForEach(Array(hints.enumerated()), id: \.element.id) { idx, hint in
                        Button {
                            apply(hint.replacement)
                        } label: {
                            HStack(spacing: 4) {
                                Text(verbatim: hint.code)
                                    .font(.system(size: 11, weight: .medium, design: .monospaced))
                                    .foregroundStyle(Color.accentColor)
                                if !hint.desc.isEmpty {
                                    Text(verbatim: hint.desc)
                                        .font(.system(size: 10.5))
                                        .foregroundStyle(.secondary)
                                }
                                if idx == 0 {
                                    Text(verbatim: "Tab")
                                        .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 4)
                                        .padding(.vertical, 1)
                                        .background(Color.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 4))
                                }
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(
                                Capsule().fill(hint.primary ? Color.accentColor.opacity(0.12) : Color.primary.opacity(0.05))
                            )
                            .overlay(
                                Capsule().strokeBorder(
                                    hint.primary ? Color.accentColor.opacity(0.32) : Color.primary.opacity(0.10),
                                    lineWidth: 0.75
                                )
                            )
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.primary.opacity(0.035))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("query-filter-hint-bar")
    }
}

enum ContextQuickAction: Equatable {
    case translate
    case askAI
    case summarize
    case saveAsSnippet
}

/// Proactive 1-click & shortcut-bound action pills rendered inside the empty-state body
/// whenever `activeContext` (selected text / Finder files / fresh clipboard) is present.
struct ContextQuickActionsBar: View {
    static let launcherHeight: CGFloat = 42
    @Environment(\.colorSchemeContrast) private var contrast
    let context: CapturedContext
    let chinese: Bool
    var shortcutLabels: [String?] = ["⌘1", "⌘2", "⌘3", "⌘4"]
    let onAction: (ContextQuickAction) -> Void

    private func slotLabel(_ idx: Int) -> String? {
        shortcutLabels.indices.contains(idx) ? shortcutLabels[idx] : nil
    }

    private var pills: [(action: ContextQuickAction, title: String, symbol: String, shortcut: String?)] {
        if context.textPayload != nil {
            return [
                (.translate, tr("ui.translate_2be17a"), "translate", slotLabel(0)),
                (.askAI, tr("window.ask_ai_8dbaeb"), "sparkles", slotLabel(1)),
                (.summarize, tr("launcher.summarize"), "text.alignleft", slotLabel(2)),
                (.saveAsSnippet, tr("launcher.save_as_snippet"), "text.badge.plus", slotLabel(3)),
            ]
        }
        return [
            (.askAI, tr("window.ask_ai_8dbaeb"), "sparkles", slotLabel(0)),
            (.summarize, tr("launcher.summarize"), "doc.text.magnifyingglass", slotLabel(1)),
        ]
    }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(pills.enumerated()), id: \.offset) { _, pill in
                    Button {
                        onAction(pill.action)
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: pill.symbol)
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(LumenTheme.amber)
                                .accessibilityHidden(true)
                            Text(verbatim: pill.title)
                                .font(.system(size: 11.5, weight: .medium))
                                .foregroundStyle(LumenTheme.textPrimary)
                            if let shortcut = pill.shortcut, !shortcut.isEmpty {
                                Text(verbatim: shortcut)
                                    .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(LumenTheme.textTertiary)
                                    .padding(.horizontal, 4)
                                    .padding(.vertical, 1)
                                    .background(LumenTheme.wellBackground, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                            }
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(LumenTheme.cardBackground.opacity(0.82), in: Capsule())
                        .overlay(Capsule().strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 0.75))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(pill.shortcut.map { "\(pill.title) (\($0))" } ?? pill.title)
                }
            }
            .padding(.horizontal, 14)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LumenTheme.wellBackground.opacity(0.35))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("context-quick-actions-bar")
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}

/// Multi-select action bar enabling 1-key handoff of N selected files directly into `AgentStore`.
struct MultiSelectActionBar: View {
    static let launcherHeight: CGFloat = 34
    let count: Int
    let chinese: Bool
    var askAIShortcutLabel: String? = "⇧⌘A"
    let onAskAI: () -> Void
    let onClear: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 12))
                .foregroundStyle(LumenTheme.amber)
                .accessibilityHidden(true)
            Text(tr(count == 1 ? "launcher.files_selected_one" : "launcher.files_selected_other", ["count": "\(count)"]))
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Spacer(minLength: 8)
            Button(action: onAskAI) {
                HStack(spacing: 4) {
                    Image(systemName: "sparkles")
                        .font(.system(size: 10.5, weight: .semibold))
                        .accessibilityHidden(true)
                    Text(tr(count == 1 ? "launcher.ask_ai_selected_one" : "launcher.ask_ai_selected_other", ["count": "\(count)"]))
                        .font(.system(size: 11.5, weight: .semibold))
                    if let askAIShortcutLabel, !askAIShortcutLabel.isEmpty {
                        Text(verbatim: askAIShortcutLabel)
                            .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                            .opacity(0.85)
                    }
                }
                .foregroundStyle(Color.white)
                .padding(.horizontal, 10)
                .padding(.vertical, 3.5)
                .background(LumenTheme.primaryCtaFill, in: Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("multi-select-ask-ai")

            Button(action: onClear) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(LumenTheme.textSecondary)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(tr("launcher.clear_selection"))
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LumenTheme.amber.opacity(0.09))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("multi-select-action-bar")
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}
