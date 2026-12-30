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
    var onSelectClipboardFilter: ((ClipboardFilterKind) -> Void)? = nil
    var onSelectClipboardSort: ((SearchSortOrder) -> Void)? = nil
    var onSelectFileSort: ((SearchSortOrder) -> Void)? = nil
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
    var fillFileDialog: (FileDialogContext, SearchHit) -> Void = { _, _ in }
    let contextItemsForResult: (LauncherResult) -> [ContextActions.Item]
    let dismissFileDialog: () -> Void
    let dismissContext: () -> Void
    let replaceTranslationSelection: () -> Void
    var openCitation: (RagCitationPayload) -> Void = { _ in }
    var applyFilterHint: (String) -> Void = { _ in }
    var openAgentWindow: () -> Void = {}
    var runContextQuickAction: (ContextQuickAction) -> Void = { _ in }
    var toggleFileSelection: (String) -> Void = { _ in }
    var selectFileRowWithModifiers: ((SearchHit, NSEvent.ModifierFlags) -> Void)? = nil
    var onBrowserTabAction: ((BrowserTabQuickAction, BrowserTabItem) -> Void)? = nil
    var askAIWithSelectedFiles: () -> Void = {}
    var clearSelectedFiles: () -> Void = {}
    var onExtractClipboardOCR: ((ClipboardItem) async -> ClipboardImageOCR.Outcome)? = nil
    var onDragDropSucceeded: () -> Void = {}

    static let headerHeight: CGFloat = PanelGeometry.headerHeight
    static let footerHeight: CGFloat = PanelGeometry.footerHeight
    static let maximumVisibleRows = PanelGeometry.maximumVisibleRows

    private var layoutMetrics: PanelLayoutMetrics { model.panelLayoutMetrics }
    private func rowHeight(_ hit: SearchHit) -> CGFloat {
        hit.hasPreview ? layoutMetrics.previewRowHeight : layoutMetrics.rowHeight
    }
    private var inlinePreviewColumnWidth: CGFloat {
        if model.panelDensity == .standard && model.panelCustomWidth == nil {
            return 550
        }
        return min(550, max(360, floor(layoutMetrics.previewWidth * 0.56)))
    }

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
                let launcherModel = self.model
                MultiSelectActionBar(
                    count: model.selectedFilePaths.count,
                    chinese: model.zh,
                    askAIShortcutLabel: model.keybindings.label(for: .askAiSelected),
                    onAskAI: askAIWithSelectedFiles,
                    onClear: clearSelectedFiles
                )
                .frame(height: MultiSelectActionBar.launcherHeight)
                .fileDragSource(
                    isEnabled: true,
                    resolveURLs: { [weak launcherModel] in
                        guard let model = launcherModel else { return [] }
                        let selectedPaths = model.selectedFilePaths
                        guard let firstPath = selectedPaths.first else { return [] }
                        var knownHitsByPath: [String: SearchHit] = [:]
                        for row in model.visibleResults {
                            if case .file(let candidate) = row {
                                knownHitsByPath[candidate.path] = candidate
                            }
                        }
                        for candidate in model.hits where knownHitsByPath[candidate.path] == nil {
                            knownHitsByPath[candidate.path] = candidate
                        }
                        let resolved = FileDragSession.resolveDragURLs(
                            primaryPath: firstPath,
                            selectedPaths: selectedPaths
                        ) { path in
                            if let known = knownHitsByPath[path] {
                                return LocalFile.dragURL(for: known)
                            }
                            return FileDragSession.residentDragURL(forPath: path)
                        }
                        FileDragSession.logger.notice(
                            "resolveURLs bar selectedCount=\(selectedPaths.count, privacy: .public) resolvedCount=\(resolved.count, privacy: .public)"
                        )
                        return resolved
                    },
                    onDropSucceeded: onDragDropSucceeded
                )
            }
            let activeFilterHints: [QueryFilterHint] = {
                guard case .none = state.overlay else { return [] }
                if state.mode == .search {
                    return QueryFilterHints.suggestions(for: model.query) ?? []
                }
                if state.mode == .clipboard && !commands.isEditingClipboard {
                    return ClipboardItem.suggestFilterHints(
                        for: commands.raw,
                        recentApps: clipboard.recentSourceAppNames,
                        chinese: model.zh
                    )
                }
                return []
            }()
            if !activeFilterHints.isEmpty {
                QueryFilterHintBar(hints: activeFilterHints, apply: applyFilterHint)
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
                    Label(model.t("图像搜索", "Image Search"), systemImage: "photo")
                        .font(.headline)
                    Text(imageSearch.loading
                         ? model.t("正在读取图像设置…", "Checking image settings…")
                         : model.t("在「索引与隐私」选择本地目录和图像模型，再建立图像索引。",
                                   "Choose a local folder and image model in Index & Privacy, then build the image index."))
                        .foregroundStyle(.secondary)
                    Button(model.t("打开图像设置…", "Open Image Settings…"), action: showSettings)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
            case (.clipboard, .contextMenu):
                contextRows
            case (.clipboard, _):
                ClipboardHistoryView(commands: commands, clipboard: clipboard, chinese: model.zh,
                                     density: model.panelDensity,
                                     select: selectClipboard, onRowClick: onClipboardRowClick,
                                     onSelectFilter: onSelectClipboardFilter,
                                     onSelectSort: onSelectClipboardSort,
                                     copy: activateCommand, openSettings: showSettings,
                                     onOpenPreview: previewClipboard, onOpenSnippets: openSnippets,
                                     onExtractImageOCR: onExtractClipboardOCR,
                                     onDragDropSucceeded: onDragDropSucceeded)
            case (.window, _):
                windowRowsView
            case (.browserTabs, .contextMenu):
                contextRows
            case (.browserTabs, _):
                browserTabsRowsView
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
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .multilineTextAlignment(.leading)
                                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 12)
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
                        Text(model.t("删除选中的 \(count) 条记录？", "Delete \(count) selected clip(s)?")).font(.headline)
                        Toggle(model.t("下次不再提示", "Don’t ask again"), isOn: $clipboard.skipNextConfirmation)
                            .toggleStyle(.checkbox)
                        HStack {
                            Spacer()
                            Button(model.t("取消", "Cancel")) { clipboard.finishDeletion(confirm: false) }
                            Button(model.t("删除", "Delete")) { clipboard.finishDeletion(confirm: true) }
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
                    keyHint(model.keybindings.label(for: .toggleInlinePreview) ?? "", model.t("收起", "Hide"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(model.t("关闭预览", "Close Preview"))
            }
            if case .inlinePreview = state.overlay {
                MacInlinePreviewView(
                    state: inlinePreview.state,
                    image: inlinePreview.image,
                    language: model.zh ? .simplifiedChinese : .english,
                    onWebContainerReady: { [weak inlinePreview] container in
                        inlinePreview?.activeWebContainer = container
                    }
                )
            } else if case .browserTab(let tab) = model.selectedResult {
                BrowserTabPreviewPane(
                    model: model,
                    service: model.browserTabService,
                    tab: tab,
                    onAction: { action in onBrowserTabAction?(action, tab) }
                )
            } else {
                Spacer(minLength: 0)
                Text(model.t("此条目不支持内嵌预览", "Inline preview is not available for this item."))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .center)
                Spacer(minLength: 0)
            }
        }
        .padding(12)
        .frame(width: inlinePreviewColumnWidth)
    }

    private func footer(for state: PanelState) -> some View {
        let isTranslation: Bool
        if case .translation = state.mode { isTranslation = true }
        else { isTranslation = false }
        return HStack(spacing: 12) {
            switch state.mode {
            case .scriptOutput(let execution):
                keyHint("esc", execution.running ? model.t("取消", "Cancel") : model.t("关闭结果", "Close Result"))
                if execution.command.mode == .fullOutput && execution.hasOutput {
                    keyHint("PgUp/PgDn", model.t("翻页", "Scroll"))
                }
                Spacer(minLength: 8)
            case .translation:
                if translation.activity == .translating {
                    keyHint("esc", model.t("取消", "Cancel"))
                } else if !translation.output.isEmpty {
                    keyHint("↵", model.t("复制", "Copy"))
                    if model.activeContext?.canReplaceInPlace == true,
                       let altLabel = model.keybindings.label(for: .alternateAction) {
                        keyHint(altLabel, model.t("替换原文本", "Replace Selection"))
                    }
                    if translation.copied { Text(model.t("已复制", "Copied")).accessibilityIdentifier("translation-copied") }
                } else if translation.canTranslate {
                    keyHint("↵", model.t("翻译", "Translate"))
                }
                Spacer(minLength: 8)
            case .definition(_, let text, let loading):
                keyHint("esc", model.t("关闭", "Close"))
                if !loading, let text, !text.isEmpty {
                    keyHint("↵", model.t("复制", "Copy"))
                    keyHint("PgUp/PgDn", model.t("翻页", "Scroll"))
                    if commands.definitionCopied { Text(model.t("已复制", "Copied")) }
                }
                Spacer(minLength: 8)
            case .imageSetup, .clipboard, .window, .browserTabs, .commandCard:
                commandFooter(overlay: state.overlay)
            case .search:
                searchFooter(overlay: state.overlay)
            }
            Button(action: showSettings) {
                Image(systemName: "gearshape").font(.system(size: 12))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(model.t("设置", "Settings"))
            .help(isTranslation ? model.t("翻译设置", "Translation Settings")
                  : model.t("设置与索引详情", "Settings and index details"))
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 15)
        .frame(height: layoutMetrics.footerHeight)
        .background(.primary.opacity(0.035))
        .overlay(alignment: .top) { Divider() }
    }

    @ViewBuilder private func commandFooter(overlay: PanelOverlay) -> some View {
        switch commands.resolution {
        case .discovery:
            keyHint("↑↓", model.t("选择", "Select"))
            keyHint("↵", model.t("填入命令", "Fill Command"))
        case .clipboard:
            if case .contextMenu = overlay {
                keyHint("↑↓", model.t("选择操作", "Select Action"))
                keyHint("↵", model.t("执行", "Run"))
            } else {
                HStack(spacing: 8) {
                    keyHint("⌃/⌘", model.t("点选多项", "Multi-click"))
                    keyHint("⇧", model.t("连选", "Range"))
                    keyHint("↵", model.t("粘贴 / 复制", "Paste / Copy"))
                    keyHint("⌃/⌘↵", model.t("粘贴并返回", "Paste & return"))
                    if commands.previewableClip != nil {
                        keyHint("␣", model.t("预览", "Preview"))
                    }
                }
                .lineLimit(1)
                .minimumScaleFactor(0.85)
                Button(action: deleteClipboard) {
                    keyHint("⌫", model.t("删除", "Delete"))
                }
                .buttonStyle(.borderless)
                .disabled(commands.effectiveSelectedClipIDs.isEmpty)
                Button(action: toggleContextActions) {
                    keyHint(model.keybindings.label(for: .toggleContextMenu) ?? "", model.t("操作", "Actions"))
                }
                    .buttonStyle(.borderless)
            }
        case .window:
            keyHint("↑↓", model.t("选择", "Select"))
            keyHint("↵", model.t("应用布局", "Apply"))
        case .browserTabs:
            if case .contextMenu = overlay {
                keyHint("↑↓", model.t("选择操作", "Select Action"))
                keyHint("↵", model.t("执行", "Run"))
            } else if !commands.browserTabRows.isEmpty {
                keyHint("↑↓", model.t("选择", "Select"))
                keyHint("↵", model.tr("tab.action.activate"))
                Button(action: toggleContextActions) {
                    keyHint(model.keybindings.label(for: .toggleContextMenu) ?? "", model.t("操作", "Actions"))
                }
                .buttonStyle(.borderless)
            }
        case .question:
            switch commands.answer {
            case .loading: keyHint("esc", model.t("取消", "Cancel"))
            case .answer:
                keyHint("↵", model.t("复制", "Copy"))
                keyHint("PgUp/PgDn", model.t("翻页", "Scroll"))
                if commands.copied { Text(model.t("已复制", "Copied")) }
            case .failed: keyHint("↵", model.t("重试", "Retry"))
            case .idle: EmptyView()
            }
        default: EmptyView()
        }
        Spacer(minLength: 8)
        Button(model.t("搜索文件", "Search Files"), action: searchCommandAsFiles)
            .buttonStyle(.borderless)
    }

    @ViewBuilder private func searchFooter(overlay: PanelOverlay) -> some View {
        if model.isImageSearch {
            Label(model.t("图像内容", "Image Content"), systemImage: "photo")
        }
        if showsResults {
            if let dialog = model.activeFileDialog {
                switch model.selectedResult {
                case .file(let file):
                    let isDir = file.kind == "directory"
                    let enterLabel = (isDir || dialog.kind == .save)
                        ? model.t("跳转此目录", "Jump to Folder")
                        : model.t("在弹窗中选中", "Select in Dialog")
                    keyHint("↵", enterLabel)
                    if isDir && !file.name.lowercased().hasSuffix(".app") {
                        keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                    }
                case .finderFolder:
                    keyHint("↵", model.t("跳转此目录", "Jump to Folder"))
                    keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                case .shortcut(let shortcut):
                    if case .folder = shortcut.target {
                        keyHint("↵", model.t("跳转此目录", "Jump to Folder"))
                        keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                    } else {
                        keyHint("↵", fileActionTitle(.open))
                    }
                case .snippet:
                    keyHint("↵", model.t("粘贴", "Paste"))
                case .calculation:
                    keyHint("↵", model.t("复制", "Copy"))
                case .dictionary:
                    keyHint("↵", model.t("查看释义", "Define"))
                case .bookmark:
                    keyHint("↵", model.t("打开链接", "Open"))
                case .browserTab:
                    keyHint("↵", model.tr("tab.action.activate"))
                case .calendarEvent(let event):
                    keyHint("↵", event.meetingURL != nil ? model.t("入会", "Join") : model.t("打开", "Open"))
                case .reminder:
                    keyHint("↵", model.t("完成", "Complete"))
                case .askAI:
                    keyHint("↵", model.t("问本机 AI", "Ask Local AI"))
                case .webFallback:
                    keyHint("↵", model.t("在浏览器中搜索", "Search Web"))
                case .contact, .action:
                    keyHint("↵", fileActionTitle(.open))
                case .none:
                    EmptyView()
                }
            } else {
                switch model.selectedResult {
                case .file(let file):
                    keyHint("↵", fileActionTitle(model.primaryFileAction(for: file)))
                    if file.kind == "directory", !file.name.lowercased().hasSuffix(".app") {
                        keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                    } else if file.kind == "file" {
                        if let previewLabel = model.keybindings.label(for: .toggleInlinePreview) {
                            keyHint(previewLabel, model.t("预览", "Preview"))
                        }
                        keyHint("⇧↓", model.t("多选", "Multi-Select"))
                    }
                case .finderFolder:
                    keyHint("↵", fileActionTitle(.open))
                    keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                case .shortcut(let shortcut):
                    keyHint("↵", fileActionTitle(.open))
                    if case .folder = shortcut.target {
                        keyHint("⇥", model.t("目录内搜索", "Search Inside"))
                    }
                case .snippet:
                    keyHint("↵", model.t("粘贴", "Paste"))
                case .calculation:
                    keyHint("↵", model.t("复制", "Copy"))
                case .dictionary:
                    keyHint("↵", model.t("查看释义", "Define"))
                case .bookmark:
                    keyHint("↵", model.t("打开链接", "Open"))
                case .browserTab:
                    keyHint("↵", model.tr("tab.action.activate"))
                case .calendarEvent(let event):
                    keyHint("↵", event.meetingURL != nil ? model.t("入会", "Join") : model.t("打开", "Open"))
                case .reminder:
                    keyHint("↵", model.t("完成", "Complete"))
                case .askAI:
                    keyHint("↵", model.t("问本机 AI", "Ask Local AI"))
                case .webFallback:
                    keyHint("↵", model.t("在浏览器中搜索", "Search Web"))
                case .contact, .action:
                    keyHint("↵", fileActionTitle(.open))
                case .none:
                    EmptyView()
                }
            }
        }
        if !model.fileIndexingEnabled {
            Label(
                model.tr("status.file_indexing_off", fallbackChinese: "文件索引已关闭", fallbackEnglish: "File indexing off"),
                systemImage: "internaldrive"
            )
            .lineLimit(1)
            .accessibilityIdentifier("file-indexing-off-status")
        } else if !model.canSearch {
            Label(model.t("索引启动盘上的可访问文件", "Index accessible files on this Mac"), systemImage: "internaldrive")
                .lineLimit(1)
        }
        if let issue = windowManagement.issue, issue != .permissionRequired {
            Text(issue.title(model)).lineLimit(1).help(issue.title(model))
        } else if let notice = model.searchNotice, !model.visibleResults.isEmpty {
            Text(model.title(for: notice)).lineLimit(1).help(model.title(for: notice))
                .accessibilityIdentifier("launcher-notice")
        }
        Spacer(minLength: 8)
        if !model.isImageSearch && (showsResults || model.effectiveFileSortOrder != .relevance || model.activeScopedDirectory != nil) {
            fileSortMenuPill
        }
        Button(action: { applyFilterHint("?") }) {
            keyHint("?", showsResults ? model.t("命令", "Help") : model.t("命令与筛选", "Commands & Filters"))
        }
        .buttonStyle(.borderless)
        .help(model.t("输入 ? 查看全部命令与筛选语法（s: 大小/排序、m:/time: 时间/排序、kind: 类型、ext: 扩展名）",
                      "Type ? to browse commands & filters (s: size/sort, m:/time: time/sort, kind:, ext:)"))
        .accessibilityIdentifier("query-filter-hints")
        if !model.canSearch && model.fileIndexingEnabled {
            Button(model.t("在后台建立索引", "Build in Background"), action: beginIndex)
                .buttonStyle(.borderless).fontWeight(.semibold)
                .accessibilityIdentifier("build-index")
        } else {
            keyHint("esc", escapeHintLabel(overlay: overlay))
        }
        if model.selectedResult != nil {
            Button(action: toggleContextActions) {
                keyHint(model.keybindings.label(for: .toggleContextMenu) ?? "", model.t("操作", "Actions"))
            }
            .buttonStyle(.borderless)
        }
    }

    private var fileSortMenuPill: some View {
        let activeSort = model.effectiveFileSortOrder
        return Menu {
            ForEach(SearchSortOrder.allCases, id: \.self) { order in
                Button {
                    if let onSelectFileSort {
                        onSelectFileSort(order)
                    } else {
                        model.setFileSortOrder(order)
                    }
                } label: {
                    if activeSort == order {
                        Label(fileSortMenuTitle(for: order), systemImage: "checkmark")
                    } else {
                        Text(fileSortMenuTitle(for: order))
                    }
                }
            }
        } label: {
            HStack(spacing: 3) {
                Image(systemName: "arrow.up.arrow.down")
                    .font(.system(size: 9.5, weight: .semibold))
                Text(fileSortPillTitle(for: activeSort))
                    .font(.system(size: 10.5, weight: activeSort.isExplicit ? .semibold : .medium))
                    .lineLimit(1)
            }
            .foregroundStyle(activeSort.isExplicit ? LumenTheme.amber : LumenTheme.textSecondary)
            .padding(.horizontal, 6.5)
            .padding(.vertical, 2)
            .background(
                activeSort.isExplicit ? LumenTheme.amber.opacity(0.15) : Color.primary.opacity(0.05),
                in: Capsule()
            )
            .overlay(
                Capsule()
                    .strokeBorder(
                        activeSort.isExplicit ? LumenTheme.amber.opacity(0.42) : Color.primary.opacity(0.10),
                        lineWidth: 0.75
                    )
            )
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(model.tr("sort.label", fallbackChinese: "排序", fallbackEnglish: "Sort"))
        .accessibilityIdentifier("file-sort-menu")
    }

    private func fileSortPillTitle(for order: SearchSortOrder) -> String {
        switch order {
        case .relevance: return model.tr("sort.label", fallbackChinese: "排序", fallbackEnglish: "Sort")
        case .timeDesc: return model.tr("sort.pill.time_desc", fallbackChinese: "时间 ↓", fallbackEnglish: "Time ↓")
        case .timeAsc: return model.tr("sort.pill.time_asc", fallbackChinese: "时间 ↑", fallbackEnglish: "Time ↑")
        case .sizeDesc: return model.tr("sort.pill.size_desc", fallbackChinese: "大小 ↓", fallbackEnglish: "Size ↓")
        case .sizeAsc: return model.tr("sort.pill.size_asc", fallbackChinese: "大小 ↑", fallbackEnglish: "Size ↑")
        }
    }

    private func fileSortMenuTitle(for order: SearchSortOrder) -> String {
        switch order {
        case .relevance: return model.tr("sort.relevance", fallbackChinese: "相关度", fallbackEnglish: "Relevance")
        case .timeDesc: return model.tr("sort.time_desc", fallbackChinese: "修改时间：最新", fallbackEnglish: "Modified: Newest")
        case .timeAsc: return model.tr("sort.time_asc", fallbackChinese: "修改时间：最早", fallbackEnglish: "Modified: Oldest")
        case .sizeDesc: return model.tr("sort.size_desc", fallbackChinese: "文件大小：从大到小", fallbackEnglish: "Size: Largest")
        case .sizeAsc: return model.tr("sort.size_asc", fallbackChinese: "文件大小：从小到大", fallbackEnglish: "Size: Smallest")
        }
    }

    private func escapeHintLabel(overlay: PanelOverlay) -> String {
        if overlay.isInlinePreview { return model.t("关闭预览", "Close Preview") }
        if case .contextMenu = overlay { return model.t("关闭操作", "Close Actions") }
        if model.activeScopedDirectory != nil && model.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return model.t("退出目录", "Exit Folder")
        }
        if model.hasQuery { return model.t("清除", "Clear") }
        return model.t("关闭", "Close")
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
        let showScrollIndicators = model.visibleResults.count > layoutMetrics.max_visible_rows
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(model.visibleResults) { result in
                        let selected = selection == result.id
                        switch result {
                        case .file(let hit):
                            resultRow(hit, parentLabel: disambiguatedParents[hit.path], highlight: highlight, selected: selected, installedAITools: installedAITools)
                                .id(result.id)
                                .onAppear {
                                    if model.isImageSearch {
                                        model.loadMoreImageResultsIfNeeded(nearHitID: hit.path)
                                    }
                                }
                        case .action(let action): actionRow(action, highlight: highlight, selected: selected).id(result.id)
                        case .shortcut(let shortcut):
                            utilityRow(result, title: shortcut.title, detail: shortcut.detail, symbol: shortcut.symbol,
                                       highlight: highlight, selected: selected,
                                       badge: (model.t("快捷链接", "Quicklink"), "bolt", false)).id(result.id)
                        case .calculation(let calculation):
                            utilityRow(result, title: calculation.display,
                                       detail: calculation.detail ?? model.t("回车复制", "Return to Copy"),
                                       symbol: "plus.forwardslash.minus", highlight: nil, selected: selected,
                                       badge: calculation.detail != nil ? (model.t("汇率", "FX"), "banknote", false) : nil)
                            .id(result.id)
                        case .dictionary(let dict):
                            utilityRow(result, title: dict.word, detail: dict.summary, symbol: "book.closed",
                                       highlight: highlight, highlightDetail: false, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.t("词典", "Dict"), "book.closed", false)).id(result.id)
                        case .bookmark(let bookmark):
                            utilityRow(result, title: bookmark.title.isEmpty ? bookmark.domain : bookmark.title,
                                       detail: bookmark.domain.isEmpty ? bookmark.browser : "\(bookmark.domain) · \(bookmark.browser)",
                                       symbol: "safari", highlight: highlight, selected: selected,
                                       badge: (model.t("书签", "Bookmark"), "bookmark", false)).id(result.id)
                        case .browserTab(let tab):
                            utilityRow(result, title: tab.displayTitle,
                                       detail: tab.domain.isEmpty ? tab.browser : "\(tab.domain) · \(tab.browser)",
                                       symbol: tab.active ? "globe.badge.chevron.backward" : "globe",
                                       highlight: highlight, selected: selected,
                                       badge: (model.t("标签页", "Tab"), "macwindow.on.rectangle", tab.active)).id(result.id)
                        case .contact(let contact):
                            utilityRow(result, title: contact.fullName, detail: contact.subtitle,
                                       symbol: "person.crop.circle", highlight: highlight, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.t("通讯录", "Contact"), "person.crop.circle", false)).id(result.id)
                        case .calendarEvent(let event):
                            utilityRow(result, title: event.title, detail: "\(event.dateSummary) · \(event.calendarTitle)",
                                       symbol: "calendar", highlight: highlight, selected: selected,
                                       detailTruncation: .tail,
                                       badge: event.meetingURL != nil
                                           ? (model.t("入会", "Join"), "video", true)
                                           : (model.t("日程", "Event"), "calendar", false)).id(result.id)
                        case .reminder(let reminder):
                            utilityRow(result, title: reminder.title, detail: "\(reminder.dueSummary) · \(reminder.listTitle)",
                                       symbol: reminder.isCompleted ? "checkmark.circle.fill" : "checklist",
                                       highlight: highlight, selected: selected, detailTruncation: .tail,
                                       badge: (model.t("提醒", "Reminder"), "checklist", false)).id(result.id)
                        case .snippet(let snippet):
                            snippetRow(snippet, highlight: highlight, selected: selected).id(result.id)
                        case .finderFolder(let folder):
                            utilityRow(result, title: folder.name,
                                       detail: (folder.path as NSString).abbreviatingWithTildeInPath,
                                       symbol: "folder.fill", highlight: highlight, selected: selected,
                                       badge: (model.t("访达窗口", "Finder"), "macwindow", true)).id(result.id)
                        case .askAI(let prompt):
                            utilityRow(result, title: prompt,
                                       detail: model.t("↵ 问本机 AI（智能问答）", "↵ Ask Local AI"),
                                       symbol: "sparkles", highlight: nil, highlightDetail: false, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.t("AI 问答", "Ask AI"), "sparkles", true)).id(result.id)
                        case .webFallback(_, let title, let queryText, let url):
                            utilityRow(result, title: "\(title): \(queryText)",
                                       detail: url.host ?? url.absoluteString,
                                       symbol: "globe", highlight: nil, highlightDetail: false, selected: selected,
                                       detailTruncation: .tail,
                                       badge: (model.t("网页", "Web"), "globe", false)).id(result.id)
                        }
                    }
                    if model.isImageSearch && model.imageSearchLoadingMore {
                        HStack(spacing: 8) {
                            ProgressView()
                                .controlSize(.small)
                            Text(model.t("正在加载更多图像…", "Loading more images…"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .center)
                        .frame(height: 32)
                        .accessibilityElement(children: .combine)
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
                if model.isImageSearch {
                    model.loadMoreImageResultsIfNeeded(nearHitID: value)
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
        let showScrollIndicators = commands.windowRows.count > layoutMetrics.max_visible_rows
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

    @ViewBuilder
    private var browserTabsRowsView: some View {
        BrowserTabsResultsListView(
            model: model,
            commands: commands,
            service: model.browserTabService,
            showSettings: showSettings,
            onBrowserTabAction: { action, tab in
                onBrowserTabAction?(action, tab)
            }
        ) { tab, highlight, isSelected in
            browserTabRow(tab, highlight: highlight, selected: isSelected)
        }
    }

    private func browserTabRow(_ tab: BrowserTabItem, highlight: LauncherHighlight, selected: Bool) -> some View {
        let matchedBrowser = SupportedMacBrowser.fromDisplayName(tab.browser)
        return HStack(spacing: 10) {
            ZStack(alignment: .bottomTrailing) {
                if let matchedBrowser {
                    Image(nsImage: model.browserTabService.appIcon(for: matchedBrowser))
                        .resizable()
                        .interpolation(.high)
                        .frame(width: 24, height: 24)
                } else {
                    Image(systemName: "globe")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                        .frame(width: 24, height: 24)
                }
                if tab.active {
                    Circle()
                        .fill(Color.green)
                        .frame(width: 7, height: 7)
                        .overlay(Circle().stroke(Color(nsColor: .windowBackgroundColor), lineWidth: 1.2))
                        .offset(x: 1, y: 1)
                }
            }
            .frame(width: 26, height: 26)
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(highlight.text(tab.displayTitle, size: 13, colorScheme: colorScheme, mode: .name, selected: selected))
                    .font(.system(size: 13, weight: .medium))
                    .lineLimit(1)
                Text(highlight.text(
                    tab.domain.isEmpty ? tab.browser : "\(tab.domain) · \(tab.browser)",
                    size: 11,
                    colorScheme: colorScheme,
                    selected: selected
                ))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if tab.active {
                Text(model.t("当前", "Active"))
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Color.green)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Color.green.opacity(0.12), in: Capsule())
                    .fixedSize()
            }
        }
        .padding(.horizontal, 8)
        .frame(height: layoutMetrics.rowHeight)
        .modifier(ResultRowChrome(selected: selected))
        .overlay { ActionRowClickView { selectRow(.browserTab(tab), $0 == 2) }.accessibilityHidden(true) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction { open(.browserTab(tab)) }
    }

    private var contextRows: some View {
        let showScrollIndicators = contextActions.items.count > layoutMetrics.max_visible_rows
        return ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(Array(contextActions.items.enumerated()), id: \.element.id) { index, item in
                    Button {
                        contextActions.run(index)
                    } label: {
                        Label(item.title, systemImage: item.symbol)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10)
                            .frame(height: layoutMetrics.rowHeight)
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
            return model.t("常用短语", "Snippet")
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
                        .accessibilityLabel(model.t("首页置顶", "Pinned to Home"))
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
        .frame(height: layoutMetrics.rowHeight)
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
        .accessibilityAction(named: Text(model.t("粘贴", "Paste"))) { open(.snippet(snippet)) }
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
        .frame(height: layoutMetrics.rowHeight)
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
        .accessibilityAction(named: Text(model.t("执行", "Run"))) { open(result) }
    }

    private var emptyResultsLabel: String {
        if let notice = model.searchNotice {
            if model.isImageSearch {
                return model.t("图像搜索失败。请检查本机图像模型。", "Image search failed. Check the local image model.")
            }
            return model.title(for: notice)
        }
        if !model.canSearch && model.fileIndexingEnabled {
            if model.isIndexing || model.watchState == .starting {
                return model.t("正在建立本地文件索引，完成后即可搜索文件…", "Building local file index — file results will appear shortly…")
            }
            switch model.indexPhase {
            case .checking:
                return model.t("正在检查本地索引…", "Checking local index…")
            case .needsIndex:
                return model.t("尚未建立文件索引，点击底部「在后台建立索引」后即可搜索本机文件。", "File index not built yet — click “Build in Background” below to index this Mac.")
            case .unreadable:
                return model.t("本地索引暂不可读，请在设置中更新或重建索引。", "Local index is temporarily unreadable — update or rebuild it in Settings.")
            case .ready:
                break
            }
        }
        if model.searching {
            return model.t("正在搜索…", "Searching…")
        }
        if model.semanticBusy {
            return model.t("未找到字面匹配，正在查找相关原文…", "No literal matches — checking related excerpts…")
        }
        return model.isImageSearch ? model.t("没有足够接近的图像", "No close image matches")
            : model.t("没有匹配结果", "No matches")
    }

    private func actionRow(_ action: LaunchAction, highlight: LauncherHighlight, selected: Bool) -> some View {
        let category: ResultCategory
        let detail: String?
        switch action.destination {
        case .application(let url, _):
            category = ResultCategory(title: model.t("应用", "App"), symbol: "app")
            detail = (url.path as NSString).abbreviatingWithTildeInPath
        case .settings:
            category = ResultCategory(title: model.t("系统设置", "System Settings"), symbol: "gearshape")
            detail = nil
        case .system(let operation):
            category = ResultCategory(title: model.t("系统操作", "System Action"), symbol: "bolt")
            if case .define(let word) = operation { detail = word }
            else { detail = nil }
        case .window:
            category = ResultCategory(title: model.t("窗口管理", "Window Management"), symbol: "macwindow")
            detail = nil
        case .executable(let command):
            switch command.source {
            case .script(_, _, let name, _):
                category = ResultCategory(title: model.t("本地脚本", "Local Script"), symbol: "terminal")
                detail = command.description.isEmpty ? (command.alias.isEmpty ? name : command.alias) : command.description
            case .shortcut:
                category = ResultCategory(title: model.t("快捷指令", "Apple Shortcut"), symbol: "square.stack")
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
        .frame(height: layoutMetrics.rowHeight)
        .modifier(ResultRowChrome(selected: selected))
        .overlay { ActionRowClickView { selectRow(.action(action), $0 == 2) }.accessibilityHidden(true) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(model.t("打开", "Open"))) { open(.action(action)) }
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
        let canDrag = hit.isResident && !hit.isPlaceholder
        let launcherModel = self.model
        return fileRow(hit, parentLabel: parentLabel, highlight: highlight, selected: selected, installedAITools: installedAITools)
            .fileDragSource(
                isEnabled: canDrag,
                resolveURLs: { [weak launcherModel] in
                    guard let model = launcherModel,
                          hit.isResident,
                          !hit.isPlaceholder,
                          model.containsCurrentFile(hit),
                          let primaryURL = LocalFile.dragURL(for: hit) else {
                        return []
                    }
                    let selectedPaths = model.selectedFilePaths
                    let hitInSelection = selectedPaths.contains(hit.path)
                    guard selectedPaths.count > 1, hitInSelection else {
                        FileDragSession.logger.notice(
                            "resolveURLs single selectedCount=\(selectedPaths.count, privacy: .public) hitInSelection=\(hitInSelection, privacy: .public)"
                        )
                        return [primaryURL]
                    }
                    var knownHitsByPath: [String: SearchHit] = [hit.path: hit]
                    for row in model.visibleResults {
                        if case .file(let candidate) = row {
                            knownHitsByPath[candidate.path] = candidate
                        }
                    }
                    for candidate in model.hits where knownHitsByPath[candidate.path] == nil {
                        knownHitsByPath[candidate.path] = candidate
                    }
                    let resolved = FileDragSession.resolveDragURLs(
                        primaryPath: hit.path,
                        selectedPaths: selectedPaths
                    ) { path in
                        if path == hit.path { return primaryURL }
                        if let known = knownHitsByPath[path] {
                            return LocalFile.dragURL(for: known)
                        }
                        return FileDragSession.residentDragURL(forPath: path)
                    }
                    FileDragSession.logger.notice(
                        "resolveURLs multi selectedCount=\(selectedPaths.count, privacy: .public) resolvedCount=\(resolved.count, privacy: .public)"
                    )
                    return resolved
                },
                onDropSucceeded: onDragDropSucceeded
            )
    }

    private func fileRow(_ hit: SearchHit, parentLabel: String? = nil, highlight: LauncherHighlight, selected: Bool, installedAITools: [LauncherAITool] = []) -> some View {
        let folder = hit.kind == "directory"
        let isMultiSelected = model.isFileSelected(hit.path)
        return HStack(spacing: 10) {
            if isMultiSelected || !model.selectedFilePaths.isEmpty {
                Button {
                    let flags = (NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags)
                    if flags.contains(.shift), let selectFileRowWithModifiers {
                        selectFileRowWithModifiers(hit, [.shift])
                    } else {
                        toggleFileSelection(hit.path)
                    }
                } label: {
                    Image(systemName: isMultiSelected ? "checkmark.circle.fill" : "circle")
                        .font(.system(size: 14))
                        .foregroundStyle(isMultiSelected ? LumenTheme.amber : LumenTheme.textTertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isMultiSelected
                                    ? model.t("取消勾选 \(hit.name)", "Deselect \(hit.name)")
                                    : model.t("勾选 \(hit.name) 用于 AI 问答", "Select \(hit.name) for AI"))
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
                            Text(model.t("第 \(page) 页", "Page \(page)")).fontWeight(.medium).fixedSize()
                        }
                        Text(highlight.text(cleanSnippet, size: 11, colorScheme: colorScheme, selected: selected)).lineLimit(1)
                    }.font(.system(size: 11)).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let sortBadge = Self.fileSortMetadataText(for: hit, sort: model.effectiveFileSortOrder, chinese: model.zh) {
                Text(verbatim: sortBadge)
                    .font(.system(size: 11, weight: .regular).monospacedDigit())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .fixedSize()
                    .accessibilityIdentifier("file-sort-meta")
            }
            if hit.isPlaceholder {
                Label(model.t("仅在线", "Online only"), systemImage: "icloud")
                    .font(.caption).foregroundStyle(.secondary).fixedSize()
            }
        }
        .padding(.horizontal, 8)
        .frame(height: rowHeight(hit))
        .modifier(ResultRowChrome(selected: selected))
        .onTapGesture {
            let flags = (NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags)
                .intersection([.command, .shift])
            if !flags.isEmpty, let selectFileRowWithModifiers {
                selectFileRowWithModifiers(hit, flags)
            } else {
                selectRow(.file(hit), false)
            }
        }
        .simultaneousGesture(TapGesture(count: 2).onEnded {
            let flags = (NSApp.currentEvent?.modifierFlags ?? NSEvent.modifierFlags)
                .intersection([.command, .shift])
            guard flags.isEmpty else { return }
            selectRow(.file(hit), true)
        })
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: Text(fileActionTitle(.open))) { fileAction(.open, hit) }
        .accessibilityAction(named: Text(fileActionTitle(.reveal))) { fileAction(.reveal, hit) }
        .accessibilityActions {
            if hit.kind == "file" && !hit.name.lowercased().hasSuffix(".app") {
                Button(model.t("内嵌预览", "Inline Preview")) { fileAction(.preview, hit) }
            }
            Button(model.t("复制名称", "Copy Name")) { fileAction(.copyName, hit) }
            Button(model.t("复制路径", "Copy Path")) { fileAction(.copyPath, hit) }
        }
        .contextMenu {
            let targetDialog = model.activeFileDialog ?? model.fallbackFileDialog
            let isDialogPrimary = (model.activeFileDialog != nil)
            if let dialog = targetDialog {
                let dialogTitle = model.dialogContextActionTitle(for: dialog, isDirectory: hit.kind == "directory")
                Button(isDialogPrimary ? "\(dialogTitle) · ↵" : dialogTitle) {
                    fillFileDialog(dialog, hit)
                }
                Divider()
            }
            let primary = model.primaryFileAction(for: hit)
            let secondary = model.secondaryFileAction(for: hit)
            Button(isDialogPrimary ? fileActionTitle(primary) : "\(fileActionTitle(primary)) · ↵") { fileAction(primary, hit) }
            Button("\(fileActionTitle(secondary)) · ⌘↵") { fileAction(secondary, hit) }
            Button(model.t("内嵌预览 · ⌘Y", "Inline Preview · ⌘Y")) { fileAction(.preview, hit) }
                .disabled(hit.kind != "file" || hit.name.lowercased().hasSuffix(".app"))
            if hit.kind == "file" {
                Button(fileActionTitle(.searchInFolder)) { fileAction(.searchInFolder, hit) }
            }
            Divider()
            Button(isMultiSelected
                   ? model.t("取消勾选（多选）", "Deselect File")
                   : model.t("勾选多选 · ⌘点击 / ⇧↓", "Select · ⌘Click / ⇧↓")) {
                toggleFileSelection(hit.path)
            }
            Button(model.t("复制名称 · ⇧⌘C", "Copy Name · ⇧⌘C")) { fileAction(.copyName, hit) }
            Button(model.t("复制路径 · ⌥⌘C", "Copy Path · ⌥⌘C")) { fileAction(.copyPath, hit) }
            Button(fileActionTitle(.copyFile)) { fileAction(.copyFile, hit) }
            Button(fileActionTitle(.openInTerminal)) { fileAction(.openInTerminal, hit) }
            Menu(model.t("在 AI 工具中打开", "Open in AI Tool")) {
                let aiTools = installedAITools
                if aiTools.isEmpty {
                    Text(model.t("未检测到已安装的 AI 工具", "No AI tools detected"))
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
        case .open: return model.t("打开", "Open")
        case .reveal: return model.t("在 Finder 中显示", "Show in Finder")
        case .preview: return model.t("内嵌预览", "Inline Preview")
        case .copyName: return model.t("复制名称", "Copy Name")
        case .copyPath: return model.t("复制路径", "Copy Path")
        case .copyFile: return model.t("复制文件", "Copy File")
        case .openInTerminal: return model.t("在终端中打开", "Open in Terminal")
        case .openInAITool(let tool): return tool.displayName
        case .openWith: return model.t("打开方式…", "Open With…")
        case .searchInFolder: return model.t("在所在文件夹中搜索", "Search in Parent Folder")
        }
    }

    private func fileCategory(_ hit: SearchHit, folder: Bool) -> ResultCategory? {
        if hit.isSemanticCandidate {
            return ResultCategory(title: model.relatedExcerptsLabel, symbol: "text.quote", emphasized: true)
        }
        if hit.isImageMatch { return ResultCategory(title: model.t("图像内容", "Image Content"), symbol: "photo") }
        return nil
    }

    /// Formats inline row metadata purely from indexed `SearchHit.mtime` / `size_bytes` (zero disk I/O).
    static func fileSortMetadataText(
        for hit: SearchHit,
        sort: SearchSortOrder,
        now: Date = .now,
        calendar: Calendar = .current,
        chinese: Bool
    ) -> String? {
        switch sort {
        case .relevance:
            return nil
        case .timeDesc, .timeAsc:
            guard let mtime = hit.mtime, mtime > 0 else { return nil }
            return formattedSortMtime(mtime, now: now, calendar: calendar, chinese: chinese)
        case .sizeDesc, .sizeAsc:
            guard hit.kind != "directory", let sizeBytes = hit.size_bytes else { return nil }
            return formattedSortSize(sizeBytes)
        }
    }

    static func formattedSortMtime(
        _ mtime: Int64,
        now: Date = .now,
        calendar: Calendar = .current,
        chinese: Bool
    ) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(mtime))
        let comps = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        let nowComps = calendar.dateComponents([.year, .month, .day], from: now)
        if calendar.isDate(date, inSameDayAs: now) {
            return String(format: "%02d:%02d", comps.hour ?? 0, comps.minute ?? 0)
        }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now),
           calendar.isDate(date, inSameDayAs: yesterday) {
            return L10n.pick("昨天", "Yesterday", chinese: chinese)
        }
        if comps.year == nowComps.year {
            return String(format: "%02d-%02d", comps.month ?? 1, comps.day ?? 1)
        }
        return String(format: "%04d-%02d-%02d", comps.year ?? 1970, comps.month ?? 1, comps.day ?? 1)
    }

    static func formattedSortSize(_ bytes: UInt64) -> String {
        if bytes < 1024 {
            return "\(bytes) B"
        }
        let kb = Double(bytes) / 1024.0
        if kb < 1024.0 {
            return kb >= 100.0 ? String(format: "%.0f KB", kb) : String(format: "%.1f KB", kb)
        }
        let mb = kb / 1024.0
        if mb < 1024.0 {
            return mb >= 100.0 ? String(format: "%.0f MB", mb) : String(format: "%.1f MB", mb)
        }
        let gb = mb / 1024.0
        if gb < 1024.0 {
            return gb >= 10.0 ? String(format: "%.1f GB", gb) : String(format: "%.2f GB", gb)
        }
        let tb = gb / 1024.0
        return String(format: "%.2f TB", tb)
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

actor FileIconCache {
    static let shared = FileIconCache()

    private enum Entry {
        case image(CGImage), unavailable
    }

    private let capacity = 128
    private var entries: [String: Entry] = [:]
    private var recent: [String] = []

    // O(1) lock-protected file & UTType icon caches readable synchronously on @MainActor without XPC.
    // Cold misses are always resolved off-main via `icon(for:directory:)` / `typeIcon(for:)` so
    // SwiftUI `View.body` and mouseDown drag start never block on `ISIconManager` synchronous XPC.
    private static let cacheLock = NSLock()
    private static var typeEntries: [String: CGImage] = [:]
    private static var pathEntries: [String: CGImage] = [:]
    private static var pathOrder: [String] = []

    static func contentType(forFileName name: String, directory: Bool) -> UTType {
        if directory { return .folder }
        let ext = (name as NSString).pathExtension.lowercased()
        guard !ext.isEmpty else { return .data }
        return UTType(filenameExtension: ext) ?? .data
    }

    static func fallbackSymbolName(for type: UTType, directory: Bool) -> String {
        if directory || type.conforms(to: .folder) { return "folder.fill" }
        if type.conforms(to: .image) { return "photo" }
        if type.conforms(to: .pdf) || type.conforms(to: .text) || type.conforms(to: .sourceCode) {
            return "doc.text"
        }
        return "doc"
    }

    static func fallbackSymbolImage(forFileName name: String, directory: Bool, size: CGFloat = 32) -> NSImage {
        let type = contentType(forFileName: name, directory: directory)
        let symbol = fallbackSymbolName(for: type, directory: directory)
        if let image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil) {
            image.size = NSSize(width: size, height: size)
            return image
        }
        return NSImage(size: NSSize(width: size, height: size))
    }

    static func cachedFileIcon(for path: String) -> CGImage? {
        cacheLock.withLock { pathEntries[path] }
    }

    static func cachedTypeIcon(for type: UTType) -> CGImage? {
        cacheLock.withLock { typeEntries[type.identifier] }
    }

    static func cachedIconImage(for path: String, directory: Bool) -> NSImage? {
        if let cg = cachedFileIcon(for: path) {
            return NSImage(cgImage: cg, size: NSSize(width: 32, height: 32))
        }
        let type = contentType(forFileName: (path as NSString).lastPathComponent, directory: directory)
        if let cg = cachedTypeIcon(for: type) {
            return NSImage(cgImage: cg, size: NSSize(width: 32, height: 32))
        }
        return nil
    }

    private static func storeTypeIcon(_ image: CGImage, forKey key: String) {
        cacheLock.withLock {
            if typeEntries.count < 96 {
                typeEntries[key] = image
            }
        }
    }

    private static func storeFileIcon(_ image: CGImage, forPath path: String) {
        cacheLock.withLock {
            pathEntries[path] = image
            pathOrder.removeAll { $0 == path }
            pathOrder.append(path)
            if pathOrder.count > 128 {
                pathEntries.removeValue(forKey: pathOrder.removeFirst())
            }
        }
    }

    func typeIcon(for type: UTType) async -> CGImage? {
        let key = type.identifier
        if let existing = Self.cachedTypeIcon(for: type) {
            return existing
        }
        guard !Task.isCancelled else { return nil }
        let loaded: CGImage? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let icon = NSWorkspace.shared.icon(for: type)
                var rect = NSRect(x: 0, y: 0, width: 64, height: 64)
                let cg = icon.cgImage(forProposedRect: &rect, context: nil, hints: nil)
                continuation.resume(returning: cg)
            }
        }
        guard !Task.isCancelled, let loaded else { return nil }
        Self.storeTypeIcon(loaded, forKey: key)
        return loaded
    }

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
        if let loaded {
            Self.storeFileIcon(loaded, forPath: path)
        }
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

// Render cached UTType artwork or instant SF Symbol fallback on @MainActor (zero synchronous XPC);
// resolve native file/UTType icons off-main under NoMaterialization so placeholders never hydrate.
@MainActor
struct FileTypeIcon: View {
    let hit: SearchHit
    let directory: Bool
    var size: CGFloat = 28
    @State private var resolved: CGImage?

    private var contentType: UTType {
        FileIconCache.contentType(forFileName: hit.name, directory: directory)
    }

    private var canLoadNativeIcon: Bool { hit.isResident && !hit.isPlaceholder }

    private var taskKey: String {
        canLoadNativeIcon ? "f:\(hit.path)" : "t:\(contentType.identifier)"
    }

    var body: some View {
        let type = contentType
        Group {
            if let image = resolved ?? FileIconCache.cachedTypeIcon(for: type) {
                Image(decorative: image, scale: 2)
                    .renderingMode(.original).resizable().interpolation(.high).scaledToFit()
            } else {
                Image(systemName: FileIconCache.fallbackSymbolName(for: type, directory: directory))
                    .symbolRenderingMode(.hierarchical)
                    .resizable()
                    .scaledToFit()
                    .padding(size * 0.14)
                    .foregroundStyle(directory ? Color.accentColor : Color.secondary)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
        .task(id: taskKey) {
            let type = contentType
            if canLoadNativeIcon, let native = await FileIconCache.shared.icon(for: hit.path, directory: directory) {
                resolved = native
            } else {
                resolved = await FileIconCache.shared.typeIcon(for: type)
            }
        }
    }
}

/// Off-main content-type icon view (zero filesystem access and zero synchronous @MainActor XPC).
@MainActor
struct AsyncContentTypeIconView: View {
    let path: String
    var size: CGFloat = 20
    @State private var resolved: CGImage?

    private var contentType: UTType {
        FileIconCache.contentType(forFileName: (path as NSString).lastPathComponent, directory: false)
    }

    var body: some View {
        let type = contentType
        Group {
            if let image = resolved ?? FileIconCache.cachedTypeIcon(for: type) {
                Image(decorative: image, scale: 2)
                    .renderingMode(.original)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
            } else {
                Image(systemName: FileIconCache.fallbackSymbolName(for: type, directory: false))
                    .symbolRenderingMode(.hierarchical)
                    .resizable()
                    .scaledToFit()
                    .padding(size * 0.12)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: size, height: size)
        .task(id: type.identifier) {
            resolved = await FileIconCache.shared.typeIcon(for: type)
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
            return tr("status.file_indexing_off", fallbackChinese: "文件索引已关闭", fallbackEnglish: "File indexing off")
        }
        if isIndexing || watchProgress != nil || watchState == .starting {
            switch activeProgress?.phase {
            case "preparing": return t("正在准备索引…", "Preparing index…")
            case "finalizing", "done": return t("正在保存索引…", "Saving index…")
            case "scanning": return t("正在扫描文件…", "Scanning files…")
            default: return t("正在后台更新索引…", "Indexing in background…")
            }
        }
        if contentRunning { return t("正在索引文档内容…", "Indexing document content…") }
        if indexWork == .embeddings { return t("正在生成语义索引…", "Building semantic index…") }
        if scopePending || indexPhase == .unreadable { return t("索引需要更新", "Index needs attention") }
        switch indexPhase {
        case .checking: return t("正在检查索引…", "Checking index…")
        case .needsIndex: return t("索引启动盘上的可访问文件", "Index accessible files on this Mac")
        case .ready, .unreadable:
            if watchState == .running { return t("正在监听文件变化", "Watching file changes") }
            if watchState == .failed { return t("文件监听已停止", "File watching stopped") }
            if watchState == .needsSetup { return t("重建后可开启实时更新", "Rebuild to enable live updates") }
            return t("索引就绪", "Index ready")
        }
    }

    var activityMetrics: String? {
        guard let progress = activeProgress else { return nil }
        let elapsed = durationText(Double(progress.elapsed_ms) / 1_000)
        let entries = progress.entries.formatted()
        let eta = progress.eta.map {
            let duration = durationText($0)
            return t("约余 \(duration)", "About \(duration) left")
        } ?? t("剩余时间待估", "ETA unavailable")
        return t("\(entries) 项 · 已用 \(elapsed) · \(eta)", "\(entries) entries · \(elapsed) elapsed · \(eta)")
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
        let modeLabel = L10n.pick(dialog.kind == .save ? "保存" : "打开", dialog.kind == .save ? "Save" : "Open", locale: effectiveLocale)
        let title = L10n.pick(
            "文件弹窗快速切换 · \(dialog.appName)「\(modeLabel)」",
            "Quick Switch · \(dialog.appName) “\(modeLabel)”",
            locale: effectiveLocale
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
            if dialog.kind == .open {
                Text(verbatim: L10n.t("quick_switch.open_hint_macos", locale: effectiveLocale))
                    .font(.system(size: 10.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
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
                     ? model.t("已复制，可按 Esc 后用 ⌘V 粘贴。自动粘贴需要辅助功能权限。",
                               "Copied. Press Esc, then ⌘V. Auto-paste needs Accessibility access.")
                     : WindowActionIssue.permissionRequired.title(model))
                    .font(.callout.weight(.semibold))
                Text(model.t("请在「隐私与安全性」→「辅助功能」中启用 Lumen（更新或重签后如已开启，请先选中点「-」移除再重新添加）。",
                             "Enable Lumen in Privacy & Security → Accessibility (if already enabled after an update, remove with '-' and re-add)."))
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Button(model.t("打开辅助功能设置…", "Open Accessibility Settings…"), action: openSettings)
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
            parts.append(model.t("\(unreadableCount.formatted()) 个目录无法读取",
                                 "\(unreadableCount.formatted()) folders could not be read"))
        }
        if unverifiedCount > 0 {
            parts.append(model.t("\(unverifiedCount.formatted()) 个项目暂不可访问",
                                 "\(unverifiedCount.formatted()) items currently unavailable"))
        }
        let summary = parts.joined(separator: model.zh ? "，" : ", ")
        let prefix = summary.isEmpty ? "" : "\(summary)\(model.zh ? "。" : ". ")"
        return prefix + model.t(
            "如需检索微信/QQ 容器等受系统保护的位置，请在「系统设置 → 隐私与安全性 → 完全磁盘访问权限」中启用 Lumen（更新后如已开启，请先选中点「-」移除再重新添加，并按提示重新打开 Lumen）。",
            "To index protected locations such as sandboxed app containers, enable Lumen in System Settings → Privacy & Security → Full Disk Access (after an update, remove with '-' and re-add if already enabled, then reopen Lumen)."
        )
    }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "lock.shield")
                .font(.title3)
                .foregroundStyle(SettingsTheme.amber)
                .padding(.top, 2)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(model.t("部分受保护目录需要「完全磁盘访问权限」",
                             "Some protected folders need Full Disk Access"))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(SettingsTheme.textPrimary)
                Text(detailText)
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(model.t("打开完全磁盘访问权限…", "Open Full Disk Access…"), action: openSettings)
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
        let timeLabel = L10n.t("filter.hint_time")
        let kindLabel = L10n.t("filter.hint_kind")
        let extLabel = L10n.t("filter.hint_ext")

        switch lower {
        case "s", "si", "siz", "size", "sz":
            return [
                QueryFilterHint(code: "size:", desc: sizeLabel, replacement: "\(prefixBase)size:", primary: true),
                QueryFilterHint(code: "size:>10mb", desc: "", replacement: "\(prefixBase)size:>10mb ", primary: false),
                QueryFilterHint(code: "size:>100mb", desc: "", replacement: "\(prefixBase)size:>100mb ", primary: false),
                QueryFilterHint(code: "size:<1mb", desc: "", replacement: "\(prefixBase)size:<1mb ", primary: false),
                QueryFilterHint(code: "size:desc", desc: L10n.t("sort.pill.size_desc"), replacement: "\(prefixBase)size:desc ", primary: false),
                QueryFilterHint(code: "size:asc", desc: L10n.t("sort.pill.size_asc"), replacement: "\(prefixBase)size:asc ", primary: false),
            ]
        case "m", "mo", "mod", "modi", "modif", "modifi", "modifie", "modified", "mt", "mti", "mtim", "mtime":
            return [
                QueryFilterHint(code: "modified:", desc: modLabel, replacement: "\(prefixBase)modified:", primary: true),
                QueryFilterHint(code: "modified:today", desc: "", replacement: "\(prefixBase)modified:today ", primary: false),
                QueryFilterHint(code: "modified:week", desc: "", replacement: "\(prefixBase)modified:week ", primary: false),
                QueryFilterHint(code: "modified:7d", desc: "", replacement: "\(prefixBase)modified:7d ", primary: false),
                QueryFilterHint(code: "modified:30d", desc: "", replacement: "\(prefixBase)modified:30d ", primary: false),
                QueryFilterHint(code: "modified:desc", desc: L10n.t("sort.pill.time_desc"), replacement: "\(prefixBase)modified:desc ", primary: false),
                QueryFilterHint(code: "modified:asc", desc: L10n.t("sort.pill.time_asc"), replacement: "\(prefixBase)modified:asc ", primary: false),
            ]
        case "ti", "tim", "time":
            return [
                QueryFilterHint(code: "time:", desc: timeLabel, replacement: "\(prefixBase)time:", primary: true),
                QueryFilterHint(code: "time:today", desc: "", replacement: "\(prefixBase)time:today ", primary: false),
                QueryFilterHint(code: "time:7d", desc: "", replacement: "\(prefixBase)time:7d ", primary: false),
                QueryFilterHint(code: "time:30d", desc: "", replacement: "\(prefixBase)time:30d ", primary: false),
                QueryFilterHint(code: "time:desc", desc: L10n.t("sort.pill.time_desc"), replacement: "\(prefixBase)time:desc ", primary: false),
                QueryFilterHint(code: "time:asc", desc: L10n.t("sort.pill.time_asc"), replacement: "\(prefixBase)time:asc ", primary: false),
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
        case "big", "largest":
            return [
                QueryFilterHint(code: "size:big", desc: L10n.t("sort.pill.size_desc"), replacement: "\(prefixBase)size:big ", primary: true),
            ]
        case "small", "smallest":
            return [
                QueryFilterHint(code: "size:small", desc: L10n.t("sort.pill.size_asc"), replacement: "\(prefixBase)size:small ", primary: true),
            ]
        case "new", "newest":
            return [
                QueryFilterHint(code: "time:new", desc: L10n.t("sort.pill.time_desc"), replacement: "\(prefixBase)time:new ", primary: true),
            ]
        case "old", "oldest":
            return [
                QueryFilterHint(code: "time:old", desc: L10n.t("sort.pill.time_asc"), replacement: "\(prefixBase)time:old ", primary: true),
            ]
        default:
            break
        }

        let normalizedLower = lower.replacingOccurrences(of: "：", with: ":")
        guard let colon = normalizedLower.firstIndex(of: ":"), colon > normalizedLower.startIndex else { return nil }
        let key = String(normalizedLower[..<colon])
        let val = String(normalizedLower[normalizedLower.index(after: colon)...])
        let rawPrefix = "\(key):"
        if key == "sort" {
            let sortPresets: [(String, String)] = [
                ("time", L10n.t("sort.pill.time_desc")),
                ("time-asc", L10n.t("sort.pill.time_asc")),
                ("size", L10n.t("sort.pill.size_desc")),
                ("size-asc", L10n.t("sort.pill.size_asc")),
            ]
            let matches = sortPresets.filter { $0.0.hasPrefix(val) && $0.0 != val }
            guard !matches.isEmpty else { return nil }
            return matches.enumerated().map { idx, pair in
                QueryFilterHint(
                    code: "\(rawPrefix)\(pair.0)",
                    desc: pair.1,
                    replacement: "\(prefixBase)\(rawPrefix)\(pair.0) ",
                    primary: idx == 0
                )
            }
        }
        let presets: [(String, String)]
        switch key {
        case "size", "sz", "s":
            if ["desc", "asc", "big", "small", "large", "largest", "smallest", "max", "min"].contains(val) {
                return nil
            }
            var list: [(String, String)] = [
                (">10mb", ""),
                (">100mb", ""),
                ("<1mb", ""),
                ("1mb..50mb", ""),
                ("desc", L10n.t("sort.pill.size_desc")),
                ("asc", L10n.t("sort.pill.size_asc")),
            ]
            if !val.isEmpty {
                list += [
                    ("big", L10n.t("sort.pill.size_desc")),
                    ("small", L10n.t("sort.pill.size_asc")),
                    ("large", L10n.t("sort.pill.size_desc")),
                    ("largest", L10n.t("sort.pill.size_desc")),
                    ("smallest", L10n.t("sort.pill.size_asc")),
                    ("max", L10n.t("sort.pill.size_desc")),
                    ("min", L10n.t("sort.pill.size_asc")),
                ]
            }
            presets = list
        case "modified", "mtime", "time", "date", "mod", "m":
            if ["today", "yesterday", "week", "month", "7d", "30d", "desc", "asc", "new", "old", "newest", "oldest", "latest", "recent"].contains(val) {
                return nil
            }
            var list: [(String, String)] = [
                ("today", ""),
                ("yesterday", ""),
                ("week", ""),
                ("7d", ""),
                ("30d", ""),
                ("desc", L10n.t("sort.pill.time_desc")),
                ("asc", L10n.t("sort.pill.time_asc")),
            ]
            if !val.isEmpty {
                list += [
                    ("new", L10n.t("sort.pill.time_desc")),
                    ("old", L10n.t("sort.pill.time_asc")),
                    ("newest", L10n.t("sort.pill.time_desc")),
                    ("oldest", L10n.t("sort.pill.time_asc")),
                    ("latest", L10n.t("sort.pill.time_desc")),
                    ("recent", L10n.t("sort.pill.time_desc")),
                ]
            }
            presets = list
        case "kind":
            presets = [
                ("folder", ""),
                ("doc", ""),
                ("image", ""),
                ("video", ""),
                ("code", ""),
                ("archive", ""),
            ]
        case "ext":
            presets = [
                ("pdf", ""),
                ("md", ""),
                ("docx", ""),
                ("xlsx", ""),
                ("png", ""),
            ]
        default:
            return nil
        }
        let matches = presets.filter { $0.0.hasPrefix(val) && $0.0 != val }
        guard !matches.isEmpty else { return nil }
        return matches.enumerated().map { idx, pair in
            QueryFilterHint(
                code: "\(rawPrefix)\(pair.0)",
                desc: pair.1,
                replacement: "\(prefixBase)\(rawPrefix)\(pair.0) ",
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
                (.translate, t("翻译", "Translate"), "translate", slotLabel(0)),
                (.askAI, t("问 AI", "Ask AI"), "sparkles", slotLabel(1)),
                (.summarize, t("总结要点", "Summarize"), "text.alignleft", slotLabel(2)),
                (.saveAsSnippet, t("存为短语", "Save as Snippet"), "text.badge.plus", slotLabel(3)),
            ]
        }
        return [
            (.askAI, t("用这些文件问 AI", "Ask AI"), "sparkles", slotLabel(0)),
            (.summarize, t("总结这些文件", "Summarize"), "doc.text.magnifyingglass", slotLabel(1)),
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

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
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
            Text(t("已选择 \(count) 个文件", "\(count) \(count == 1 ? "file" : "files") selected"))
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(t("⌘/⇧+点击 · ⇧↑↓ · 可拖拽", "⌘/⇧+Click · ⇧↑↓ · Drag out"))
                .font(.system(size: 10.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button(action: onAskAI) {
                HStack(spacing: 4) {
                    Image(systemName: "sparkles")
                        .font(.system(size: 10.5, weight: .semibold))
                        .accessibilityHidden(true)
                    Text(t("用已选 \(count) 个文件问 AI", "Ask AI with \(count) selected \(count == 1 ? "file" : "files")"))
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
            .accessibilityLabel(t("清除多选", "Clear selection"))
        }
        .padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LumenTheme.amber.opacity(0.09))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("multi-select-action-bar")
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}

// MARK: - Reactive Browser Tabs Split View, Default Preview & TCC Consent Prompt (#167)

enum BrowserTabQuickAction {
    case activate
    case copyURL
    case copyMarkdown
    case close
}

@MainActor
private struct BrowserTabsResultsListView<RowContent: View>: View {
    @ObservedObject var model: Launcher
    @ObservedObject var commands: LauncherCommands
    @ObservedObject var service: BrowserTabService
    let showSettings: () -> Void
    let onBrowserTabAction: (BrowserTabQuickAction, BrowserTabItem) -> Void
    @ViewBuilder let rowContent: (BrowserTabItem, LauncherHighlight, Bool) -> RowContent

    private var filterQuery: String {
        if case .browserTabs(let payload) = commands.resolution { return payload }
        return ""
    }

    private var consentBrowserNames: String {
        service.browsersRequiringConsent
            .map(\.rawValue)
            .joined(separator: model.zh ? "、" : ", ")
    }

    var body: some View {
        let highlight = LauncherHighlight(filterQuery)
        let selection = commands.browserTabSelection
        if commands.browserTabRows.isEmpty {
            emptyOrAuthorizationView
        } else {
            let showScrollIndicators = commands.browserTabRows.count > model.panelLayoutMetrics.max_visible_rows
            HStack(spacing: 0) {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(Array(commands.browserTabRows.enumerated()), id: \.element.id) { index, tab in
                                rowContent(tab, highlight, selection == index)
                                    .id(tab.id)
                            }

                            if !service.browsersRequiringConsent.isEmpty {
                                HStack(spacing: 8) {
                                    Image(systemName: "lock.shield")
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(LumenTheme.amber)
                                        .accessibilityHidden(true)
                                    Text(model.t(
                                        "未授权：\(consentBrowserNames)",
                                        "Needs access: \(consentBrowserNames)"
                                    ))
                                    .font(.system(size: 11))
                                    .foregroundStyle(LumenTheme.textSecondary)
                                    .lineLimit(1)
                                    Spacer(minLength: 4)
                                    Button(model.t("一键授权…", "Grant…")) {
                                        Task {
                                            await service.requestAuthorizationForPendingBrowsers()
                                        }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .tint(LumenTheme.amber)
                                    .controlSize(.mini)
                                    .disabled(service.isAuthorizing)
                                    .accessibilityIdentifier("browser-tabs-inline-grant-access")

                                    Button(model.t("设置…", "Settings…"), action: showSettings)
                                        .buttonStyle(.bordered)
                                        .controlSize(.mini)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                            }
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                    }
                    .scrollIndicators(showScrollIndicators ? .automatic : .hidden)
                    .onChange(of: selection) { _, index in
                        if commands.browserTabRows.indices.contains(index) {
                            proxy.scrollTo(commands.browserTabRows[index].id)
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)

                Divider()

                if let activeTab = commands.selectedBrowserTab ?? commands.browserTabRows.first {
                    BrowserTabPreviewPane(
                        model: model,
                        service: service,
                        tab: activeTab,
                        onAction: { action in onBrowserTabAction(action, activeTab) }
                    )
                    .frame(width: 360)
                    .frame(maxHeight: .infinity)
                }
            }
            .accessibilityIdentifier("browser-tabs-split-view")
        }
    }

    private var emptyOrAuthorizationView: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                if service.isAuthorizing {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(model.t("请在弹出的系统对话框中点击「好 / 允许」以授权读取标签页…",
                                     "Click Allow in the macOS system dialog to grant browser tab access…"))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                } else if service.isRefreshing {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(model.tr("tab.section_title"))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                } else if !service.browsersRequiringConsent.isEmpty {
                    Text(model.t(
                        "需要授权读取 \(consentBrowserNames) 标签页",
                        "Grant access to read \(consentBrowserNames) tabs"
                    ))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .lineLimit(1)

                    Text(model.t(
                        "免装插件，仅按需在内存读取普通窗口（自动跳过无痕窗口）",
                        "Zero browser extensions — reads normal windows in memory, skipping private tabs"
                    ))
                    .font(.system(size: 11.5))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineLimit(1)
                } else if service.permissionDenied || !service.browsersDenied.isEmpty {
                    Text(model.tr("tab.permission_hint"))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                } else {
                    Text(model.tr("tab.empty"))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
            }

            Spacer(minLength: 8)

            if !service.isAuthorizing && !service.isRefreshing {
                if !service.browsersRequiringConsent.isEmpty {
                    HStack(spacing: 8) {
                        Button(model.t("一键授权…", "Grant Access…")) {
                            Task {
                                await service.requestAuthorizationForPendingBrowsers()
                            }
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(LumenTheme.amber)
                        .controlSize(.small)
                        .accessibilityIdentifier("browser-tabs-grant-access")

                        Button(model.t("设置…", "Settings…"), action: showSettings)
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .accessibilityIdentifier("browser-tabs-open-settings")
                    }
                } else if service.permissionDenied || !service.browsersDenied.isEmpty {
                    HStack(spacing: 8) {
                        Button(model.t("打开自动化设置…", "Automation Settings…")) {
                            _ = LaunchDispatcher.openSettings(BrowserTabService.automationPrivacyURL)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .accessibilityIdentifier("browser-tabs-open-automation-settings")

                        Button(model.t("设置…", "Settings…"), action: showSettings)
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .accessibilityIdentifier("browser-tabs-open-settings")
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }
}

@MainActor
private struct BrowserTabPreviewPane: View {
    @ObservedObject var model: Launcher
    @ObservedObject var service: BrowserTabService
    let tab: BrowserTabItem
    let onAction: (BrowserTabQuickAction) -> Void

    private var matchedBrowser: SupportedMacBrowser? {
        SupportedMacBrowser.fromDisplayName(tab.browser)
    }

    private var isSecureURL: Bool {
        tab.url.lowercased().hasPrefix("https://")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                if let matchedBrowser {
                    Image(nsImage: service.appIcon(for: matchedBrowser))
                        .resizable()
                        .interpolation(.high)
                        .frame(width: 28, height: 28)
                } else {
                    Image(systemName: "globe")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(Color.accentColor)
                        .frame(width: 28, height: 28)
                }

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(tab.browser)
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                        if tab.active {
                            Text(model.t("当前活跃", "Active Tab"))
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Color.green)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1.5)
                                .background(Color.green.opacity(0.14), in: Capsule())
                        }
                    }
                    Text(model.t(
                        "窗口 \(tab.window_index) · 标签页 \(tab.tab_index)",
                        "Window \(tab.window_index) · Tab \(tab.tab_index)"
                    ))
                    .font(.system(size: 11))
                    .foregroundStyle(LumenTheme.textSecondary)
                }
                Spacer(minLength: 4)
            }

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    Text(verbatim: tab.displayTitle)
                        .font(.system(size: 14.5, weight: .semibold))
                        .foregroundStyle(LumenTheme.textPrimary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)

                    if !tab.url.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 5) {
                                Image(systemName: isSecureURL ? "lock.fill" : "globe")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(isSecureURL ? Color.green : LumenTheme.textSecondary)
                                Text(verbatim: tab.domain.isEmpty ? tab.browser : tab.domain)
                                    .font(.system(size: 11.5, weight: .semibold))
                                    .foregroundStyle(LumenTheme.textPrimary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            Text(verbatim: tab.url)
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(LumenTheme.textSecondary)
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .fill(Color.primary.opacity(0.045))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75)
                                )
                        )
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: .infinity)

            Divider()

            VStack(spacing: 7) {
                Button {
                    onAction(.activate)
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up.right.square")
                            .font(.system(size: 12, weight: .semibold))
                        Text(model.t("跳转到此标签页", "Switch to This Tab"))
                            .font(.system(size: 12.5, weight: .semibold))
                        Spacer(minLength: 4)
                        Text("↵")
                            .font(.system(size: 11, weight: .semibold, design: .monospaced))
                            .opacity(0.85)
                    }
                    .foregroundStyle(Color.white)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .frame(maxWidth: .infinity)
                    .background(LumenTheme.primaryCtaFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("browser-tab-preview-activate")

                HStack(spacing: 6) {
                    if !tab.url.isEmpty {
                        Button(model.t("复制链接", "Copy URL")) {
                            onAction(.copyURL)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .accessibilityIdentifier("browser-tab-preview-copy-url")

                        Button("Markdown") {
                            onAction(.copyMarkdown)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .accessibilityIdentifier("browser-tab-preview-copy-md")
                    }
                    Spacer(minLength: 4)
                    Button(model.t("关闭标签页", "Close")) {
                        onAction(.close)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("browser-tab-preview-close")
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityIdentifier("browser-tab-preview-pane")
    }
}
