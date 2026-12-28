import AppKit
import SwiftUI

struct DictionaryDefinition: Equatable {
    let word: String
    let text: String?
    let loading: Bool
}

enum PanelMode: Equatable {
    case scriptOutput(CommandExecution)
    case translation(TranslationCommand)
    case imageSetup
    case clipboard
    case window
    case browserTabs
    case commandCard
    case definition(word: String, text: String?, loading: Bool)
    case search
}

enum PanelOverlay: Equatable {
    case localQuickLook
    case contextMenu(count: Int)
    case inlinePreview(SearchHit)
    case inlinePreviewStandby(title: String)
    case none

    var isInlinePreview: Bool {
        switch self {
        case .inlinePreview, .inlinePreviewStandby: return true
        case .localQuickLook, .contextMenu, .none: return false
        }
    }
}

struct PanelState: Equatable {
    let mode: PanelMode
    let overlay: PanelOverlay

    @MainActor
    static func resolve(
        model: Launcher,
        commands: LauncherCommands,
        translation: TranslationPanelModel,
        contextActions: ContextActions,
        inlinePreview: LauncherInlinePreview,
        hasLocalPreview: Bool = false
    ) -> PanelState {
        let mode: PanelMode
        if let execution = commands.visibleExecution {
            mode = .scriptOutput(execution)
        } else if let command = translation.command {
            mode = .translation(command)
        } else if commands.isImageCommand && !model.isImageSearch {
            mode = .imageSetup
        } else if commands.isClipboardCommand {
            mode = .clipboard
        } else if commands.isWindowCommand {
            mode = .window
        } else if commands.isBrowserTabCommand {
            mode = .browserTabs
        } else if commands.showsCard {
            mode = .commandCard
        } else if let definition = commands.definition {
            mode = .definition(word: definition.word, text: definition.text, loading: definition.loading)
        } else {
            mode = .search
        }

        let overlay: PanelOverlay
        if hasLocalPreview {
            overlay = .localQuickLook
        } else if contextActions.isOpen, mode == .search || mode == .clipboard || mode == .browserTabs {
            overlay = .contextMenu(count: contextActions.items.count)
        } else if mode == .commandCard,
                  let hit = inlinePreview.hit,
                  commands.ragCitations.contains(where: { $0.path == hit.path }) {
            overlay = .inlinePreview(hit)
        } else if mode == .search,
                  let hit = inlinePreview.hit,
                  case .file(let selected) = model.selectedResult,
                  selected == hit,
                  model.containsCurrentFile(hit) {
            overlay = .inlinePreview(hit)
        } else if mode == .search,
                  inlinePreview.isPinned,
                  !model.visibleResults.isEmpty {
            if case .file(let selected) = model.selectedResult,
               model.containsCurrentFile(selected),
               LauncherInlinePreview.kind(selected) != nil,
               selected.isResident || selected.isPlaceholder {
                overlay = .inlinePreview(selected)
            } else {
                let title: String = {
                    switch model.selectedResult {
                    case .file(let hit): return hit.name
                    case .action(let action): return action.title(chinese: model.zh)
                    case .shortcut(let shortcut): return shortcut.title
                    case .snippet(let snippet): return snippet.title
                    case .bookmark(let bookmark): return bookmark.title.isEmpty ? bookmark.domain : bookmark.title
                    case .browserTab(let tab): return tab.displayTitle
                    case .finderFolder(let folder): return folder.name
                    case .calculation(let calc): return calc.display
                    case .dictionary(let dict): return dict.word
                    case .contact(let contact): return contact.fullName
                    case .calendarEvent(let event): return event.title
                    case .reminder(let reminder): return reminder.title
                    case .askAI(let prompt): return prompt
                    case .webFallback(_, let title, let queryText, _): return "\(title): \(queryText)"
                    case .none: return ""
                    }
                }()
                overlay = .inlinePreviewStandby(title: title)
            }
        } else {
            overlay = .none
        }

        return PanelState(mode: mode, overlay: overlay)
    }
}

enum PanelDensity: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case standard
    case compact

    static func parse(_ raw: String?) -> PanelDensity {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "compact", "small", "dense": return .compact
        default: return .standard
        }
    }
}

struct PanelLayoutMetrics: Equatable, Decodable, Sendable {
    let density: PanelDensity
    let custom_width: Int?
    let default_width: Int
    let preview_width: Int
    let clipboard_width: Int
    let clipboard_body_height: Int
    let clipboard_preview_pane_width: Int
    let browser_tabs_width: Int
    let browser_tabs_body_height: Int
    let header_height: Int
    let footer_height: Int
    let row_height: Int
    let preview_row_height: Int
    let clipboard_row_height: Int
    let clipboard_image_row_height: Int
    let section_header_height: Int
    let max_visible_rows: Int
    let empty_height: Int
    let diagnostic_empty_height: Int
    let inline_preview_min_height: Int
    let banner_height: Int

    var defaultWidth: CGFloat { CGFloat(default_width) }
    var previewWidth: CGFloat { CGFloat(preview_width) }
    var clipboardWidth: CGFloat { CGFloat(clipboard_width) }
    var clipboardBodyHeight: CGFloat { CGFloat(clipboard_body_height) }
    var clipboardPreviewPaneWidth: CGFloat { CGFloat(clipboard_preview_pane_width) }
    var browserTabsWidth: CGFloat { CGFloat(browser_tabs_width) }
    var browserTabsBodyHeight: CGFloat { CGFloat(browser_tabs_body_height) }
    var headerHeight: CGFloat { CGFloat(header_height) }
    var footerHeight: CGFloat { CGFloat(footer_height) }
    var rowHeight: CGFloat { CGFloat(row_height) }
    var previewRowHeight: CGFloat { CGFloat(preview_row_height) }
    var clipboardRowHeight: CGFloat { CGFloat(clipboard_row_height) }
    var clipboardImageRowHeight: CGFloat { CGFloat(clipboard_image_row_height) }
    var emptyHeight: CGFloat { CGFloat(empty_height) }
    var inlinePreviewMinHeight: CGFloat { CGFloat(inline_preview_min_height) }

    static func fallback(density: PanelDensity, customWidth: Int?) -> PanelLayoutMetrics {
        let clamped = PanelGeometry.clampCustomWidth(customWidth)
        switch density {
        case .standard:
            let defaultW = clamped ?? 680
            let previewW: Int = clamped != nil ? min(max(defaultW + 280, 820), 1040) : 960
            let clipboardW = max(defaultW, 680)
            let browserTabsW = max(defaultW + 140, 820)
            return PanelLayoutMetrics(
                density: .standard,
                custom_width: clamped,
                default_width: defaultW,
                preview_width: previewW,
                clipboard_width: clipboardW,
                clipboard_body_height: 320,
                clipboard_preview_pane_width: 330,
                browser_tabs_width: browserTabsW,
                browser_tabs_body_height: 336,
                header_height: 56,
                footer_height: 28,
                row_height: 44,
                preview_row_height: 60,
                clipboard_row_height: 36,
                clipboard_image_row_height: 42,
                section_header_height: 26,
                max_visible_rows: 8,
                empty_height: 72,
                diagnostic_empty_height: 76,
                inline_preview_min_height: 420,
                banner_height: 34
            )
        case .compact:
            let defaultW = clamped ?? 560
            let previewW: Int = clamped != nil ? min(max(defaultW + 220, 740), 980) : 780
            let clipboardW = max(defaultW, 580)
            let browserTabsW = max(defaultW + 120, 680)
            return PanelLayoutMetrics(
                density: .compact,
                custom_width: clamped,
                default_width: defaultW,
                preview_width: previewW,
                clipboard_width: clipboardW,
                clipboard_body_height: 260,
                clipboard_preview_pane_width: 260,
                browser_tabs_width: browserTabsW,
                browser_tabs_body_height: 280,
                header_height: 46,
                footer_height: 24,
                row_height: 36,
                preview_row_height: 50,
                clipboard_row_height: 30,
                clipboard_image_row_height: 36,
                section_header_height: 24,
                max_visible_rows: 6,
                empty_height: 64,
                diagnostic_empty_height: 68,
                inline_preview_min_height: 360,
                banner_height: 30
            )
        }
    }
}

enum PanelGeometry {
    static let minCustomWidth = 520
    static let maxCustomWidth = 820
    static let defaultWidth: CGFloat = 680
    static let browserTabsSplitWidth: CGFloat = 820
    static let browserTabsSplitHeight: CGFloat = 336
    static let previewWidth: CGFloat = 960
    static let headerHeight: CGFloat = 56
    static let footerHeight: CGFloat = 28
    static let maximumVisibleRows = 8
    static let standardRowHeight: CGFloat = 44
    static let previewRowHeight: CGFloat = 60
    static let emptyResultsHeight: CGFloat = 72
    static let inlinePreviewMinimumHeight: CGFloat = 420

    private struct MetricsCacheKey: Hashable {
        let density: PanelDensity
        let customWidth: Int?
    }

    private struct FFIReply: Decodable {
        struct ResultBody: Decodable {
            let metrics: PanelLayoutMetrics
        }
        let result: ResultBody?
    }

    private static let cacheLock = NSLock()
    private static var metricsCache: [MetricsCacheKey: PanelLayoutMetrics] = [:]

    static func clampCustomWidth(_ width: Int?) -> Int? {
        guard let width, width > 0 else { return nil }
        return min(max(width, minCustomWidth), maxCustomWidth)
    }

    static func metrics(density: PanelDensity = .standard, customWidth: Int? = nil) -> PanelLayoutMetrics {
        let clamped = clampCustomWidth(customWidth)
        let key = MetricsCacheKey(density: density, customWidth: clamped)
        cacheLock.lock()
        if let cached = metricsCache[key] {
            cacheLock.unlock()
            return cached
        }
        cacheLock.unlock()

        let resolved = resolveMetricsViaFFI(density: density, customWidth: clamped)
            ?? PanelLayoutMetrics.fallback(density: density, customWidth: clamped)

        cacheLock.lock()
        if metricsCache.count > 64 {
            metricsCache.removeAll(keepingCapacity: true)
        }
        metricsCache[key] = resolved
        cacheLock.unlock()
        return resolved
    }

    private static func resolveMetricsViaFFI(density: PanelDensity, customWidth: Int?) -> PanelLayoutMetrics? {
        var req: [String: Any] = [
            "platform": "macos",
            "density": density.rawValue,
        ]
        if let customWidth {
            req["custom_width"] = customWidth
        }
        guard var data = try? JSONSerialization.data(withJSONObject: req) else { return nil }
        data.append(0)
        let replyJSON: String? = data.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: CChar.self).baseAddress,
                  let ptr = lumen_domain_panel_layout_json(base) else { return nil }
            defer { lumen_string_free(ptr) }
            return String(cString: ptr)
        }
        guard let replyData = replyJSON?.data(using: .utf8),
              let envelope = try? JSONDecoder().decode(FFIReply.self, from: replyData) else {
            return nil
        }
        return envelope.result?.metrics
    }

    /// Decision rule for Right-Arrow (`→`) opening the Context Action Menu (#174).
    static func shouldOpenContextMenuOnRightArrow(
        isContextMenuOpen: Bool,
        hasMarkedText: Bool,
        selectedRange: NSRange,
        utf16Length: Int,
        isBrowsing: Bool,
        hasEligibleTarget: Bool
    ) -> Bool {
        guard !isContextMenuOpen, !hasMarkedText, hasEligibleTarget else { return false }
        let caretAtEnd = selectedRange.length == 0 && selectedRange.location == utf16Length
        return caretAtEnd || isBrowsing
    }

    static func rowHeight(for result: LauncherResult, density: PanelDensity = .standard, customWidth: Int? = nil) -> CGFloat {
        let m = metrics(density: density, customWidth: customWidth)
        if case .file(let hit) = result, hit.hasPreview { return m.previewRowHeight }
        return m.rowHeight
    }

    @MainActor
    static func size(
        for state: PanelState,
        rows: [LauncherResult],
        showsResults: Bool,
        needsAccessibility: Bool = false,
        hasFileDialogBanner: Bool = false,
        hasContextBanner: Bool = false,
        hasContextQuickActions: Bool? = nil,
        hasMultiSelectBar: Bool = false,
        hasFilterHintBar: Bool = false,
        hasExpandedCommandCard: Bool = false,
        density: PanelDensity = .standard,
        customWidth: Int? = nil
    ) -> CGSize {
        let m = metrics(density: density, customWidth: customWidth)
        let width: CGFloat
        if state.overlay.isInlinePreview {
            width = m.previewWidth
        } else if state.mode == .clipboard {
            width = m.clipboardWidth
        } else if state.mode == .browserTabs, case .none = state.overlay, !rows.isEmpty {
            width = m.browserTabsWidth
        } else {
            width = m.defaultWidth
        }

        let showsContextQuickActions = hasContextQuickActions
            ?? (hasContextBanner && state.mode == .search && state.overlay == .none)

        let shell = m.headerHeight + m.footerHeight
            + (needsAccessibility ? WindowAccessibilityBanner.launcherHeight : 0)
            + (hasFileDialogBanner ? FileDialogBanner.launcherHeight : 0)
            + (hasContextBanner ? SelectionContextBanner.launcherHeight : 0)
            + (showsContextQuickActions ? ContextQuickActionsBar.launcherHeight : 0)
            + (hasMultiSelectBar ? MultiSelectActionBar.launcherHeight : 0)
            + (hasFilterHintBar ? QueryFilterHintBar.launcherHeight : 0)

        let bodyHeight: CGFloat
        switch state.mode {
        case .scriptOutput(let execution):
            bodyHeight = execution.command.mode == .fullOutput && execution.hasOutput ? 316 : 100
        case .translation:
            bodyHeight = 138
        case .imageSetup:
            bodyHeight = 162
        case .commandCard:
            bodyHeight = state.overlay.isInlinePreview
                ? m.inlinePreviewMinHeight
                : (hasExpandedCommandCard ? 260 : 162)
        case .definition:
            bodyHeight = 220
        case .clipboard:
            if case .contextMenu(let count) = state.overlay {
                bodyHeight = CGFloat(min(count, m.max_visible_rows)) * m.rowHeight
            } else {
                bodyHeight = m.clipboardBodyHeight
            }
        case .window:
            bodyHeight = CGFloat(min(max(rows.count, 1), m.max_visible_rows)) * m.rowHeight
        case .browserTabs:
            if case .contextMenu(let count) = state.overlay {
                bodyHeight = CGFloat(min(count, m.max_visible_rows)) * m.rowHeight
            } else if rows.isEmpty {
                bodyHeight = m.emptyHeight
            } else {
                bodyHeight = m.browserTabsBodyHeight
            }
        case .search:
            if case .contextMenu(let count) = state.overlay {
                bodyHeight = CGFloat(min(count, m.max_visible_rows)) * m.rowHeight
            } else if !showsResults {
                bodyHeight = 0
            } else if rows.isEmpty {
                bodyHeight = m.emptyHeight
            } else {
                let visibleHeight = rows.prefix(m.max_visible_rows).reduce(CGFloat(0)) { total, row in
                    total + rowHeight(for: row, density: density, customWidth: customWidth)
                }
                if state.overlay.isInlinePreview {
                    bodyHeight = max(visibleHeight, m.inlinePreviewMinHeight)
                } else {
                    bodyHeight = visibleHeight
                }
            }
        }
        return CGSize(width: width, height: shell + bodyHeight)
    }
}

enum ClipboardMergeSeparator: String, CaseIterable, Identifiable, Equatable {
    case newline = "\n"
    case blankLine = "\n\n"
    case space = " "
    case comma = ", "

    var id: String { rawValue }
}

@MainActor
final class LauncherCommands: ObservableObject {
    @Published private(set) var resolution: LumenCommandResolution = .search
    @Published private(set) var entries: [LumenCommandCatalog.Entry] = []
    @Published private(set) var selection = 0
    @Published private(set) var clipboardRows: [ClipboardItem] = []
    @Published private(set) var clipboardSelection: Int64?
    @Published var clipboardFilterKind: ClipboardFilterKind = .all
    @Published private(set) var clipboardEffectiveFilter: ClipboardFilterKind = .all
    @Published var clipboardSortOrder: SearchSortOrder = .relevance
    @Published private(set) var clipboardEffectiveSort: SearchSortOrder = .relevance
    @Published private(set) var clipboardEffectiveQueryText = ""
    @Published private(set) var clipboardEligibleForEnriched = false
    @Published private(set) var clipboardMatches: [Int64: ClipboardSearchMatch] = [:]
    private var clipboardLexicalHits: [ClipboardSearchHitDTO] = []
    @Published var clipboardMultiSelect = false
    @Published private(set) var clipboardSelectedIDs: [Int64] = []
    private var clipAnchor: Int64?
    @Published var clipboardMergeSeparator: ClipboardMergeSeparator = .newline
    @Published private(set) var editingClipboardID: Int64?
    @Published var editingClipboardDraft = ""
    @Published private(set) var editingClipboardError: String?
    @Published private(set) var isSavingClipboardEdit = false
    @Published private(set) var isMergingClipboard = false
    @Published private(set) var windowRows: [LaunchAction] = []
    @Published private(set) var windowSelection = 0
    @Published private(set) var browserTabRows: [BrowserTabItem] = []
    @Published private(set) var browserTabSelection = 0
    @Published private(set) var answer: LumenQuickAnswer.State = .idle
    @Published private var partialAnswer = ""
    @Published private(set) var copied = false
    @Published private(set) var webFailed = false
    @Published private(set) var answerPage = 0
    @Published private(set) var ragCitations: [RagCitationPayload] = []
    @Published private(set) var ragSkippedCloud = 0
    @Published private(set) var ragTruncated = false
    @Published private(set) var ragQuery = ""
    @Published private(set) var ragEmptyNotice: String? = nil
    @Published private(set) var agentToolHint: String? = nil
    @Published private(set) var transientSnapshot: AgentTransientSnapshot? = nil
    var onCancelQuickAgent: (() -> Void)?
    @Published private(set) var executableMatches: [ActionMatch] = []
    @Published private(set) var execution: CommandExecution?
    @Published var executionArgument = ""
    @Published private(set) var outputCopied = false
    @Published private(set) var outputPage = 0
    @Published private(set) var definition: DictionaryDefinition?
    @Published private(set) var definitionCopied = false
    @Published private(set) var definitionPage = 0
    private var executionTask: Task<Void, Never>?
    private var feedbackTask: Task<Void, Never>?
    private var definitionTask: Task<Void, Never>?
    @Published private(set) var raw = ""
    private lazy var request: LumenQuickAnswer = {
        let request = LumenQuickAnswer()
        request.onChange = { [weak self] state in
            guard let self else { return }
            self.answer = state
            if !self.partialAnswer.isEmpty { self.partialAnswer = "" }
        }
        return request
    }()

    var isImageCommand: Bool { if case .image = resolution { return true }; return false }
    var isClipboardCommand: Bool { if case .clipboard = resolution { return true }; return false }
    var isWindowCommand: Bool { if case .window = resolution { return true }; return false }
    var isBrowserTabCommand: Bool { if case .browserTabs = resolution { return true }; return false }
    var isEditingClipboard: Bool { editingClipboardID != nil }
    var selectedWindowAction: LaunchAction? { windowRows.indices.contains(windowSelection) ? windowRows[windowSelection] : nil }
    var selectedBrowserTab: BrowserTabItem? { browserTabRows.indices.contains(browserTabSelection) ? browserTabRows[browserTabSelection] : nil }
    var selectedClipboardItem: ClipboardItem? { clipboardRows.first { $0.id == clipboardSelection } }
    var effectiveSelectedClipIDs: Set<Int64> {
        if clipboardMultiSelect { return Set(clipboardSelectedIDs) }
        if !clipboardSelectedIDs.isEmpty { return Set(clipboardSelectedIDs) }
        if let clipboardSelection, clipboardRows.contains(where: { $0.id == clipboardSelection }) {
            return [clipboardSelection]
        }
        return []
    }
    var selectedClips: [ClipboardItem] {
        if clipboardMultiSelect {
            let byID = Dictionary(uniqueKeysWithValues: clipboardRows.map { ($0.id, $0) })
            return clipboardSelectedIDs.compactMap { byID[$0] }
        }
        let ids = effectiveSelectedClipIDs
        return clipboardRows.filter { ids.contains($0.id) }
    }
    var previewableClip: ClipboardItem? {
        let ids = effectiveSelectedClipIDs
        guard ids.count == 1, let id = ids.first,
              let item = clipboardRows.first(where: { $0.id == id }), item.text == nil else { return nil }
        return item
    }
    var selectedClipboardTextIDs: [Int64] {
        selectedClips.filter { $0.text != nil && $0.filePath == nil }.map(\.id)
    }
    var showsCard: Bool {
        switch resolution {
        case .discovery, .question, .web, .missingArgument, .argumentTooLong: return true
        case .search, .translation, .image, .clipboard, .window, .browserTabs: return false
        }
    }
    var selectedEntry: LumenCommandCatalog.Entry? { entries.indices.contains(selection) ? entries[selection] : nil }

    func update(_ next: LumenCommandResolution, raw: String, catalog: LumenCommandCatalog) {
        if next == .discovery {
            let available = catalog.paletteEntries
            if entries != available { entries = available }
        }
        guard next != resolution || self.raw != raw else { return }
        self.raw = raw
        invalidateAnswer()
        if selection != 0 { selection = 0 }
        if webFailed { webFailed = false }
        if resolution != next { resolution = next }
        if !isClipboardCommand { resetClipboardInteractionState() }
        if !isBrowserTabCommand && !browserTabRows.isEmpty {
            browserTabRows = []
            browserTabSelection = 0
        }
    }

    func matchExecutables(_ actions: [LaunchAction], in model: Launcher, resetSelection: Bool = false) {
        let matches = resolution == .search && !actions.isEmpty && !LauncherFileQuery(raw).isFiltered
            ? LaunchCatalog.matches(raw, actions: actions, includeDictionary: false) : []
        if matches != executableMatches { executableMatches = matches }
        model.setExecutableMatches(matches, resetSelection: resetSelection)
    }

    func results(in model: Launcher) -> [LauncherResult] { model.visibleResults }
    func selection(in model: Launcher) -> String? { model.selectedID }
    func selectedResult(in model: Launcher) -> LauncherResult? { model.selectedResult }
    func choose(_ row: LauncherResult, in model: Launcher) { model.selectRowByUser(row.id) }
    func moveResults(_ delta: Int, in model: Launcher) { model.moveSelection(delta) }

    func lookupDefinition(_ word: String,
                          fetcher: @escaping @Sendable (String) -> String? = { LauncherSystemActions.dictionaryDefinition($0) }) {
        definitionTask?.cancel()
        definitionCopied = false
        definitionPage = 0
        definition = DictionaryDefinition(word: word, text: nil, loading: true)
        definitionTask = Task { [weak self] in
            let text: String? = await withCheckedContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    continuation.resume(returning: fetcher(word))
                }
            }
            guard !Task.isCancelled, let self, self.definition?.word == word else { return }
            self.definitionTask = nil
            self.definition = DictionaryDefinition(word: word, text: text, loading: false)
        }
    }

    func closeDefinition() {
        definitionTask?.cancel()
        definitionTask = nil
        if definition != nil { definition = nil }
        if definitionCopied { definitionCopied = false }
        if definitionPage != 0 { definitionPage = 0 }
    }

    func copyDefinition(to pasteboard: NSPasteboard) {
        guard let text = definition?.text, !text.isEmpty else { return }
        definitionCopied = ClipboardManager.writeInternalString(text, to: pasteboard)
    }

    var visibleExecution: CommandExecution? {
        guard let execution else { return nil }
        if case .argument = execution.phase { return execution }
        return execution.command.mode == .silent ? nil : execution
    }

    func prompt(_ command: LauncherExecutable, placeholder: String, required: Bool) {
        guard executionTask == nil else { return }
        feedbackTask?.cancel()
        executionArgument = ""
        outputCopied = false
        outputPage = 0
        execution = .init(command: command, phase: .argument(placeholder, required: required))
    }

    func run(_ command: LauncherExecutable, argument: String?, catalog: LauncherScriptCatalog) {
        guard executionTask == nil, catalog.contains(command) else { return }
        feedbackTask?.cancel()
        executionArgument = ""
        outputCopied = false
        outputPage = 0
        execution = .init(command: command, phase: .running)
        let shortcuts = catalog.shortcutsExecutable
        executionTask = Task { [weak self] in
            let result = await LauncherProcess.execute(command, argument: argument, shortcuts: shortcuts)
            guard let self else { return }
            self.executionTask = nil
            guard !Task.isCancelled else { return }
            self.execution = .init(command: command, phase: .finished(result))
            if command.mode == .silent {
                self.feedbackTask = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(4))
                    if !Task.isCancelled { self?.execution = nil }
                }
            }
        }
    }

    var canStartExecutable: Bool { executionTask == nil }

    @discardableResult func cancelExecution() -> Task<Void, Never>? {
        executionTask?.cancel()
        feedbackTask?.cancel()
        execution = nil
        executionArgument = ""
        return executionTask
    }

    func copyOutput(to pasteboard: NSPasteboard) {
        guard let output = visibleExecution?.output, !output.isEmpty else { return }
        outputCopied = ClipboardManager.writeInternalString(output, to: pasteboard)
    }

    func updateClipboard(_ items: [ClipboardItem], resetSelection: Bool = false) {
        let rows: [ClipboardItem]
        if case .clipboard(let query) = resolution {
            let outcome = ClipboardItem.searchLexical(
                items,
                query: query,
                uiFilter: clipboardFilterKind,
                uiSort: clipboardSortOrder,
                limit: max(items.count, 1)
            )
            rows = outcome.items
            clipboardLexicalHits = outcome.hits
            if clipboardEffectiveFilter != outcome.effectiveQuery.filter {
                clipboardEffectiveFilter = outcome.effectiveQuery.filter
            }
            if clipboardEffectiveSort != outcome.effectiveQuery.sort {
                clipboardEffectiveSort = outcome.effectiveQuery.sort
            }
            if clipboardEffectiveQueryText != outcome.effectiveQuery.text {
                clipboardEffectiveQueryText = outcome.effectiveQuery.text
            }
            if clipboardEligibleForEnriched != outcome.effectiveQuery.eligibleForEnriched {
                clipboardEligibleForEnriched = outcome.effectiveQuery.eligibleForEnriched
            }
            if clipboardMatches != outcome.matchesByID {
                clipboardMatches = outcome.matchesByID
            }
        } else {
            rows = []
            clipboardLexicalHits = []
            if clipboardFilterKind != .all { clipboardFilterKind = .all }
            if clipboardEffectiveFilter != .all { clipboardEffectiveFilter = .all }
            if clipboardSortOrder != .relevance { clipboardSortOrder = .relevance }
            if clipboardEffectiveSort != .relevance { clipboardEffectiveSort = .relevance }
            if !clipboardEffectiveQueryText.isEmpty { clipboardEffectiveQueryText = "" }
            if clipboardEligibleForEnriched { clipboardEligibleForEnriched = false }
            if !clipboardMatches.isEmpty { clipboardMatches = [:] }
        }
        applyClipboardRows(rows, resetSelection: resetSelection)
    }

    func setClipboardFilterKind(_ kind: ClipboardFilterKind, items: [ClipboardItem]) {
        if clipboardFilterKind != kind { clipboardFilterKind = kind }
        updateClipboard(items, resetSelection: true)
    }

    func setClipboardSortOrder(_ sort: SearchSortOrder, items: [ClipboardItem]) {
        if clipboardSortOrder != sort { clipboardSortOrder = sort }
        updateClipboard(items, resetSelection: true)
    }

    func cycleClipboardFilterKind(delta: Int, items: [ClipboardItem]) {
        setClipboardFilterKind(clipboardFilterKind.stepped(delta), items: items)
    }

    /// Fuses async enriched hits (file-body, text semantic, image semantic) onto the current
    /// lexical results via `lumen_domain_clipboard_search_json` (`op: "fuse"`).
    /// Moves selection to row 0 when the user was still on the default top hit (e.g. a demoted
    /// weak `Fuzzy` row), while preserving explicit selection when the user navigated below row 0.
    func applyEnrichedClipboardHits(_ enrichedHits: [ClipboardSearchHitDTO], items: [ClipboardItem]) {
        guard isClipboardCommand, !enrichedHits.isEmpty else { return }
        let wasAtTop = !clipboardMultiSelect
            && clipboardSelectedIDs.isEmpty
            && (clipboardSelection == nil || clipboardSelection == clipboardRows.first?.id)
        let meta: [String: ClipboardFuseMetaDTO]? = clipboardEffectiveSort.isExplicit
            ? Dictionary(uniqueKeysWithValues: items.map { item in
                (String(item.id), ClipboardFuseMetaDTO(captured_at_ms: item.capturedAtMs, byte_size: item.byteSize))
            })
            : nil
        let fusedHits = ClipboardItem.fuseHits(
            lexical: clipboardLexicalHits,
            enriched: enrichedHits,
            sort: clipboardEffectiveSort,
            meta: meta,
            limit: max(items.count, 1)
        )
        let byID = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        var rows: [ClipboardItem] = []
        rows.reserveCapacity(fusedHits.count)
        var nextMatches: [Int64: ClipboardSearchMatch] = [:]
        for hit in fusedHits {
            guard let id = Int64(hit.id), let item = byID[id] else { continue }
            rows.append(item)
            nextMatches[id] = ClipboardSearchMatch(
                matchKind: hit.match_kind,
                score: hit.score,
                excerpt: hit.excerpt
            )
        }
        if clipboardMatches != nextMatches { clipboardMatches = nextMatches }
        applyClipboardRows(rows, resetSelection: wasAtTop)
    }

    private func applyClipboardRows(_ rows: [ClipboardItem], resetSelection: Bool) {
        if clipboardRows != rows { clipboardRows = rows }
        if resetSelection || selectedClipboardItem == nil {
            if clipboardSelection != rows.first?.id { clipboardSelection = rows.first?.id }
            if resetSelection { clipAnchor = clipboardSelection }
        }
        let validIDs = Set(rows.map(\.id))
        var prunedSelected = resetSelection ? [] : clipboardSelectedIDs.filter { validIDs.contains($0) }
        if !clipboardMultiSelect, prunedSelected.count == 1 {
            let only = prunedSelected[0]
            prunedSelected = []
            if clipboardSelection != only { clipboardSelection = only }
            if clipAnchor != only { clipAnchor = only }
        }
        if prunedSelected != clipboardSelectedIDs { clipboardSelectedIDs = prunedSelected }
        if !clipboardMultiSelect, !prunedSelected.isEmpty,
           let current = clipboardSelection, !prunedSelected.contains(current),
           let firstVisible = rows.first(where: { prunedSelected.contains($0.id) })?.id {
            clipboardSelection = firstVisible
        }
        if let anchor = clipAnchor, !validIDs.contains(anchor) { clipAnchor = clipboardSelection }
        if let editID = editingClipboardID,
           !rows.contains(where: { $0.id == editID && $0.text != nil && $0.filePath == nil }) {
            cancelClipboardEdit()
        }
        if rows.isEmpty {
            resetClipboardEditingAndMultiSelect()
        }
    }

    func restoreClipboardSelection(_ ids: Set<Int64>, focus: Int64) {
        let ordered = clipboardRows.map(\.id).filter { ids.contains($0) }
        guard let first = ordered.first else { return }
        clipboardSelectedIDs = ordered.count > 1 ? ordered : []
        clipboardSelection = ordered.contains(focus) ? focus : first
        clipAnchor = clipboardSelection
    }

    func chooseClipboard(_ id: Int64, toggle: Bool = false, extend: Bool = false) {
        guard let end = clipboardRows.firstIndex(where: { $0.id == id }) else { return }
        if editingClipboardID != nil && editingClipboardID != id {
            cancelClipboardEdit()
        }
        if extend {
            let start = clipboardRows.firstIndex { $0.id == (clipAnchor ?? clipboardSelection) } ?? 0
            let rangeIDs = clipboardRows[min(start, end)...max(start, end)].map(\.id)
            if clipboardMultiSelect {
                for rid in rangeIDs where !clipboardSelectedIDs.contains(rid) {
                    clipboardSelectedIDs.append(rid)
                }
            } else {
                clipboardSelectedIDs = rangeIDs.count > 1 ? rangeIDs : []
            }
            clipboardSelection = id
            return
        }
        if toggle {
            if clipboardMultiSelect {
                toggleClipboardSelected(id)
                return
            }
            if clipboardSelectedIDs.isEmpty {
                if let previous = clipboardSelection,
                   clipboardRows.contains(where: { $0.id == previous }) {
                    if previous == id {
                        clipAnchor = id
                        clipboardSelection = id
                        return
                    }
                    clipboardSelectedIDs = [previous, id]
                    clipboardSelection = id
                    clipAnchor = id
                    return
                }
            }
            if let idx = clipboardSelectedIDs.firstIndex(of: id) {
                clipboardSelectedIDs.remove(at: idx)
                if clipboardSelectedIDs.count == 1 {
                    let only = clipboardSelectedIDs[0]
                    clipboardSelectedIDs = []
                    clipboardSelection = only
                    clipAnchor = only
                } else if !clipboardSelectedIDs.isEmpty {
                    if clipboardSelection == id,
                       let remaining = clipboardRows.first(where: { clipboardSelectedIDs.contains($0.id) })?.id {
                        clipboardSelection = remaining
                    }
                    clipAnchor = clipboardSelection
                } else {
                    clipboardSelection = id
                    clipAnchor = id
                }
            } else {
                clipboardSelectedIDs.append(id)
                clipboardSelection = id
                clipAnchor = id
            }
            return
        }
        clipAnchor = id
        if !clipboardMultiSelect && !clipboardSelectedIDs.isEmpty {
            clipboardSelectedIDs = []
        }
        clipboardSelection = id
    }

    func beginClipboardEdit(_ item: ClipboardItem) {
        guard let text = item.text, item.filePath == nil else { return }
        if clipboardMultiSelect { exitClipboardMultiSelect() }
        editingClipboardID = item.id
        editingClipboardDraft = text
        editingClipboardError = nil
    }

    func cancelClipboardEdit() {
        if editingClipboardID != nil { editingClipboardID = nil }
        if !editingClipboardDraft.isEmpty { editingClipboardDraft = "" }
        if editingClipboardError != nil { editingClipboardError = nil }
        if isSavingClipboardEdit { isSavingClipboardEdit = false }
    }

    func setClipboardEditError(_ message: String?) {
        editingClipboardError = message
    }

    func setSavingClipboardEdit(_ saving: Bool) {
        if isSavingClipboardEdit != saving { isSavingClipboardEdit = saving }
    }

    func setMergingClipboard(_ merging: Bool) {
        if isMergingClipboard != merging { isMergingClipboard = merging }
    }

    func toggleClipboardMultiSelect() {
        if clipboardMultiSelect {
            exitClipboardMultiSelect()
        } else {
            cancelClipboardEdit()
            clipboardMultiSelect = true
            if clipboardSelectedIDs.count <= 1 {
                clipboardSelectedIDs = []
            }
        }
    }

    func exitClipboardMultiSelect() {
        if clipboardMultiSelect { clipboardMultiSelect = false }
        if !clipboardSelectedIDs.isEmpty { clipboardSelectedIDs = [] }
        if isMergingClipboard { isMergingClipboard = false }
    }

    func toggleClipboardSelected(_ id: Int64) {
        guard clipboardRows.contains(where: { $0.id == id }) else { return }
        if let idx = clipboardSelectedIDs.firstIndex(of: id) {
            clipboardSelectedIDs.remove(at: idx)
        } else {
            clipboardSelectedIDs.append(id)
        }
        clipboardSelection = id
        clipAnchor = id
    }

    func selectionOrder(for id: Int64) -> Int? {
        clipboardSelectedIDs.firstIndex(of: id).map { $0 + 1 }
    }

    private func resetClipboardEditingAndMultiSelect() {
        cancelClipboardEdit()
        exitClipboardMultiSelect()
    }

    func resetClipboardInteractionState() {
        resetClipboardEditingAndMultiSelect()
        if clipboardFilterKind != .all { clipboardFilterKind = .all }
        if clipboardEffectiveFilter != .all { clipboardEffectiveFilter = .all }
        if clipboardSortOrder != .relevance { clipboardSortOrder = .relevance }
        if clipboardEffectiveSort != .relevance { clipboardEffectiveSort = .relevance }
        if !clipboardEffectiveQueryText.isEmpty { clipboardEffectiveQueryText = "" }
        if clipboardEligibleForEnriched { clipboardEligibleForEnriched = false }
        if !clipboardMatches.isEmpty { clipboardMatches = [:] }
        clipboardLexicalHits = []
    }

    func moveClipboard(_ delta: Int, extend: Bool = false) {
        guard !clipboardRows.isEmpty, delta != 0 else { return }
        guard let index = clipboardRows.firstIndex(where: { $0.id == clipboardSelection }) else {
            chooseClipboard((delta > 0 ? clipboardRows.first : clipboardRows.last)!.id)
            return
        }
        let nextIndex: Int
        if extend {
            nextIndex = min(max(0, index + delta), clipboardRows.count - 1)
        } else if delta == 1 {
            nextIndex = (index + 1) % clipboardRows.count
        } else if delta == -1 {
            nextIndex = (index - 1 + clipboardRows.count) % clipboardRows.count
        } else {
            nextIndex = min(max(0, index + delta), clipboardRows.count - 1)
        }
        chooseClipboard(clipboardRows[nextIndex].id, extend: extend)
    }

    /// `filter` defaults to the text after `win`; pass it only to override the parsed resolution.
    func updateWindowActions(_ filter: String? = nil, isPortrait: Bool, resetSelection: Bool = false) {
        var query = ""
        if let filter { query = filter }
        else if case .window(let payload) = resolution { query = payload }
        let rows = isWindowCommand ? LaunchCatalog.windowActions(isPortrait: isPortrait, query: query) : []
        let selectedID = selectedWindowAction?.id
        if windowRows != rows { windowRows = rows }
        let next = resetSelection ? 0 : (rows.firstIndex { $0.id == selectedID } ?? 0)
        if windowSelection != next { windowSelection = next }
    }

    func moveWindowSelection(_ delta: Int) {
        guard !windowRows.isEmpty, delta != 0 else { return }
        if delta == 1 {
            windowSelection = (windowSelection + 1) % windowRows.count
        } else if delta == -1 {
            windowSelection = (windowSelection - 1 + windowRows.count) % windowRows.count
        } else {
            windowSelection = min(max(0, windowSelection + delta), windowRows.count - 1)
        }
    }

    func chooseWindowAction(_ id: String) {
        if let index = windowRows.firstIndex(where: { $0.id == id }) { windowSelection = index }
    }

    func updateBrowserTabs(from service: BrowserTabService, resetSelection: Bool = false) {
        guard case .browserTabs(let payload) = resolution else {
            if !browserTabRows.isEmpty { browserTabRows = [] }
            if browserTabSelection != 0 { browserTabSelection = 0 }
            return
        }
        let selectedID = selectedBrowserTab?.id
        let rows = service.rankedExplicitTabs(query: payload, maxResults: 40).map(\.tab)
        if browserTabRows != rows { browserTabRows = rows }
        let next = resetSelection ? 0 : (rows.firstIndex { $0.id == selectedID } ?? 0)
        if browserTabSelection != next { browserTabSelection = next }
    }

    func moveBrowserTabSelection(_ delta: Int) {
        guard !browserTabRows.isEmpty, delta != 0 else { return }
        if delta == 1 {
            browserTabSelection = (browserTabSelection + 1) % browserTabRows.count
        } else if delta == -1 {
            browserTabSelection = (browserTabSelection - 1 + browserTabRows.count) % browserTabRows.count
        } else {
            browserTabSelection = min(max(0, browserTabSelection + delta), browserTabRows.count - 1)
        }
    }

    func chooseBrowserTab(_ id: String) {
        if let index = browserTabRows.firstIndex(where: { $0.id == id }) {
            browserTabSelection = index
        }
    }

    func move(_ delta: Int) {
        guard !entries.isEmpty, delta != 0 else { return }
        if delta == 1 {
            selection = (selection + 1) % entries.count
        } else if delta == -1 {
            selection = (selection - 1 + entries.count) % entries.count
        } else {
            selection = min(max(0, selection + delta), entries.count - 1)
        }
    }
    func choose(_ index: Int) { if entries.indices.contains(index) { selection = index } }
    func submit(_ question: String, using ask: @escaping TranslationPanelModel.StreamingAnswer) {
        request.submit(question: question) { [weak self] input in
            try await ask(input) { [weak self] delta in
                guard !Task.isCancelled else { return }
                self?.partialAnswer += delta
            }
        }
    }

    func beginAgentQuickAnswer() {
        partialAnswer = ""
        agentToolHint = nil
        transientSnapshot = nil
        copied = false
        answerPage = 0
        answer = .loading
    }

    func appendAgentDelta(_ delta: String) {
        guard answer == .loading else { return }
        partialAnswer += delta
    }

    func setAgentToolHint(_ hint: String?) {
        guard answer == .loading else { return }
        agentToolHint = hint
    }

    func setAgentCitations(_ citations: [RagCitationPayload]) {
        guard !citations.isEmpty else { return }
        ragCitations = citations
        ragEmptyNotice = nil
    }

    func finishAgentQuickAnswer(_ text: String, transient: AgentTransientSnapshot?, cancelled: Bool) {
        agentToolHint = nil
        if cancelled {
            partialAnswer = ""
            answer = .idle
            return
        }
        let cleaned = text.trimmingCharacters(in: .whitespacesAndNewlines)
        transientSnapshot = transient
        partialAnswer = ""
        answer = cleaned.isEmpty ? .failed : .answer(cleaned)
    }

    func failAgentQuickAnswer() {
        agentToolHint = nil
        partialAnswer = ""
        transientSnapshot = nil
        answer = .failed
    }

    var answerText: String {
        if case .answer(let output) = answer { return output }
        return partialAnswer
    }

    func pageAnswer(_ delta: Int) -> Bool {
        if let execution = visibleExecution, execution.command.mode == .fullOutput, execution.hasOutput {
            outputPage += delta
            return true
        }
        if let text = definition?.text, !text.isEmpty {
            definitionPage += delta
            return true
        }
        guard !answerText.isEmpty else { return false }
        answerPage += delta
        return true
    }

    func setRagContext(_ payload: RagContextPayload?, query: String, emptyNotice: String? = nil) {
        ragQuery = query
        ragCitations = payload?.citations ?? []
        ragSkippedCloud = payload?.skipped_cloud ?? 0
        ragTruncated = payload?.truncated ?? false
        ragEmptyNotice = ragCitations.isEmpty ? emptyNotice : nil
    }

    func invalidateAnswer() {
        if answer != .idle {
            onCancelQuickAgent?()
            request.invalidate()
        }
        if !partialAnswer.isEmpty { partialAnswer = "" }
        if answer != .idle { answer = .idle }
        if agentToolHint != nil { agentToolHint = nil }
        if transientSnapshot != nil { transientSnapshot = nil }
        if copied { copied = false }
        if answerPage != 0 { answerPage = 0 }
        if !ragCitations.isEmpty { ragCitations = [] }
        if ragSkippedCloud != 0 { ragSkippedCloud = 0 }
        if ragTruncated { ragTruncated = false }
        if !ragQuery.isEmpty { ragQuery = "" }
        if ragEmptyNotice != nil { ragEmptyNotice = nil }
    }
    func noteCopied() { copied = true }
    func recordWebFailure() { webFailed = true }
}

struct CommandExecution: Equatable {
    enum Phase: Equatable { case argument(String, required: Bool), running, finished(LauncherProcess.Result) }
    let command: LauncherExecutable
    let phase: Phase

    var output: String {
        if case .finished(let result) = phase { return result.output }
        return ""
    }

    var hasOutput: Bool {
        if case .finished(let result) = phase { return !result.stdout.bytes.isEmpty || !result.stderr.bytes.isEmpty }
        return false
    }

    var running: Bool { if case .running = phase { return true }; return false }

    func status(chinese: Bool) -> String {
        switch phase {
        case .argument: return chinese ? "准备运行" : "Ready to Run"
        case .running: return chinese ? "正在运行…" : "Running…"
        case .finished(let result):
            switch result.status {
            case .exited(0): return chinese ? "已完成" : "Completed"
            case .exited(let code): return chinese ? "退出码：\(code)" : "Exit code: \(code)"
            case .timedOut: return chinese ? "已超时（15 秒）" : "Timed out (15 seconds)"
            case .cancelled: return chinese ? "已取消" : "Cancelled"
            case .unavailable:
                return chinese ? "无法运行。请检查文件或重新载入命令。" : "Could not run. Check the file or reload commands."
            }
        }
    }
}

@MainActor
struct LauncherCommandOutputCard: View {
    @ObservedObject var commands: LauncherCommands
    let execution: CommandExecution
    let chinese: Bool
    var locale: LumenLocale? = nil
    let run: () -> Void
    let copy: () -> Void
    let cancel: () -> Void
    @FocusState private var argumentFocused: Bool

    private var effectiveLocale: LumenLocale { locale ?? (chinese ? .zhHans : .en) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(execution.command.title, systemImage: execution.command.action.symbol)
                    .font(.headline).lineLimit(1)
                Spacer(minLength: 8)
                if execution.running {
                    ProgressView().controlSize(.small)
                    Button(t("取消", "Cancel"), action: cancel)
                } else if execution.hasOutput {
                    Button(commands.outputCopied ? t("已复制", "Copied") : t("复制输出", "Copy Output"), action: copy)
                        .accessibilityIdentifier("command-copy-output")
                }
            }
            if case .argument(let placeholder, let required) = execution.phase {
                HStack {
                    TextField(placeholder, text: $commands.executionArgument)
                        .accessibilityIdentifier("command-argument").focused($argumentFocused)
                        .onAppear { argumentFocused = true }
                        .onSubmit(run)
                    Button(t("运行", "Run"), action: run)
                        .disabled(required && commands.executionArgument.isEmpty)
                        .accessibilityIdentifier("command-run")
                }
                if !required { Text(t("留空则不传入参数。", "Leave empty to run without an argument.")).foregroundStyle(.secondary) }
            } else {
                Text(execution.status(chinese: chinese)).font(.callout).foregroundStyle(.secondary)
                    .lineLimit(1).accessibilityIdentifier("command-output-status")
                if execution.hasOutput {
                    if execution.command.mode == .fullOutput {
                        LauncherScrollableText(text: execution.output, label: t("命令输出", "Command Output"),
                                               identifier: "command-output-scroll", page: commands.outputPage)
                    } else {
                        Text(execution.output.prefix(300).split(whereSeparator: \.isNewline).first.map(String.init) ?? "")
                            .font(.callout.monospaced()).lineLimit(1).truncationMode(.tail)
                    }
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, locale: effectiveLocale) }
}

@MainActor
struct LauncherDefinitionCard: View {
    @ObservedObject var commands: LauncherCommands
    let word: String
    let text: String?
    let loading: Bool
    let chinese: Bool
    var locale: LumenLocale? = nil
    let copy: () -> Void
    let close: () -> Void

    private var effectiveLocale: LumenLocale { locale ?? (chinese ? .zhHans : .en) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(word, systemImage: "book").font(.headline).lineLimit(1)
                Spacer(minLength: 8)
                if loading {
                    ProgressView().controlSize(.small)
                } else if let text, !text.isEmpty {
                    Button(commands.definitionCopied ? t("已复制", "Copied") : t("复制", "Copy"), action: copy)
                        .accessibilityIdentifier("definition-copy")
                }
                Button(t("关闭", "Close"), action: close)
                    .accessibilityIdentifier("definition-close")
            }
            if loading {
                Text(t("正在查询系统词典…", "Looking up in Dictionary…"))
                    .font(.callout).foregroundStyle(.secondary)
                Spacer(minLength: 0)
            } else if let text, !text.isEmpty {
                LauncherScrollableText(text: text, label: t("词典释义", "Dictionary Definition"),
                                       identifier: "definition-scroll", page: commands.definitionPage)
            } else {
                Text(t("系统词典中没有找到释义。", "No definition was found in the system dictionaries."))
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, locale: effectiveLocale) }
}

@MainActor
struct LauncherCommandCard: View {
    @ObservedObject var commands: LauncherCommands
    @ObservedObject var provider: TranslationPanelModel
    let chinese: Bool
    var locale: LumenLocale? = nil
    let activate: () -> Void
    let openSettings: () -> Void
    var contextBadge: String? = nil
    var onOpenCitation: ((RagCitationPayload) -> Void)? = nil
    var onOpenAgentWindow: (() -> Void)? = nil

    private var effectiveLocale: LumenLocale { locale ?? (chinese ? .zhHans : .en) }
    private func tr(_ key: String, _ args: [String: String] = [:]) -> String {
        L10n.t(key, locale: effectiveLocale, args)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if commands.resolution == .discovery { discovery }
            else {
                HStack {
                    Label(title, systemImage: symbol).font(.headline)
                    if isQuestionCard, let contextBadge, !contextBadge.isEmpty {
                        Text(verbatim: contextBadge)
                            .font(.system(size: 10.5, weight: .medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(.primary.opacity(0.06), in: Capsule())
                            .lineLimit(1)
                            .accessibilityIdentifier("qa-context-badge")
                    }
                    Spacer(minLength: 8)
                    if isQuestionCard, let onOpenAgentWindow {
                        Button(tr("agent.open_window_short"), action: onOpenAgentWindow)
                            .accessibilityIdentifier("launcher-open-agent-window")
                    }
                    if commands.answer == .loading {
                        ProgressView().controlSize(.small)
                        Button(t("取消", "Cancel"), action: commands.invalidateAnswer)
                    } else if canActivate {
                        Button(actionTitle, action: activate).accessibilityIdentifier("launcher-command-action")
                    }
                }
                if let hint = commands.agentToolHint, !hint.isEmpty {
                    HStack(spacing: 5) {
                        Image(systemName: "wrench.and.screwdriver")
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                        Text(verbatim: hint)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(.primary.opacity(0.05), in: Capsule())
                }
                if !commands.answerText.isEmpty {
                    LauncherMarkdownScrollView(
                        markdown: commands.answerText,
                        label: t("模型回答", "Model Answer"),
                        identifier: "qa-answer-scroll",
                        page: commands.answerPage
                    )
                    if !commands.ragCitations.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 6) {
                                Text(tr("rag.sources_header", ["count": "\(commands.ragCitations.count)"]))
                                    .font(.system(size: 10.5, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                if commands.ragTruncated {
                                    Text("· " + tr("rag.excerpt_truncated"))
                                        .font(.system(size: 10))
                                        .foregroundStyle(.tertiary)
                                        .lineLimit(1)
                                }
                            }
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(commands.ragCitations) { citation in
                                        Button {
                                            onOpenCitation?(citation)
                                        } label: {
                                            HStack(spacing: 4) {
                                                Text("[\(citation.index)]")
                                                    .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                                                Text(citation.name)
                                                    .font(.system(size: 11, weight: .medium))
                                                    .lineLimit(1)
                                                    .truncationMode(.middle)
                                                if let page = citation.pdf_page {
                                                    Text("· " + tr("rag.page_label", ["page": "\(page)"]))
                                                        .font(.system(size: 10.5))
                                                        .foregroundStyle(.secondary)
                                                }
                                            }
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 3)
                                            .background(Color.accentColor.opacity(0.12), in: Capsule())
                                        }
                                        .buttonStyle(.plain)
                                        .help(tr("rag.citation_open_hint"))
                                        .accessibilityIdentifier("rag-citation-\(citation.index)")
                                    }
                                }
                            }
                        }
                        .padding(.top, 2)
                    } else if let emptyNotice = commands.ragEmptyNotice, !emptyNotice.isEmpty {
                        Text(emptyNotice)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 2)
                            .accessibilityIdentifier("rag-empty-notice")
                    }
                } else {
                    Text(message).font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if case .question = commands.resolution {
                        if provider.answerWithSavedProvider() == nil {
                            Button(t("配置提供商…", "Configure Provider…"), action: openSettings)
                        } else if commands.answer == .failed {
                            Button(t("检查提供商设置…", "Check Provider Settings…"), action: openSettings)
                        }
                    }
                    Spacer(minLength: 0)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, commands.resolution == .discovery ? 6 : 10)
    }

    private var discovery: some View {
        let isZh = effectiveLocale == .zhHans
        return ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(commands.entries.enumerated()), id: \.element.commandID) { index, item in
                        if index == 0 || commands.entries[index - 1].category != item.category {
                            HStack(spacing: 6) {
                                Image(systemName: item.category.symbolName)
                                    .font(.system(size: 10, weight: .semibold))
                                Text(tr(item.category.titleKey))
                                    .font(.system(size: 10.5, weight: .semibold))
                                Rectangle().fill(.primary.opacity(0.08)).frame(height: 0.75)
                            }
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.top, index == 0 ? 2 : 6)
                            .padding(.bottom, 2)
                        }
                        Button {
                            commands.choose(index)
                            activate()
                        } label: {
                            HStack(spacing: 10) {
                                Text(item.keyword)
                                    .font(.system(size: 12.5, weight: .semibold, design: .monospaced))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .frame(width: 96, alignment: .leading)
                                    .help(item.keyword)
                                Text(entryTitle(item))
                                    .font(.system(size: 12.5))
                                    .lineLimit(1)
                                Spacer(minLength: 6)
                                if let hint = item.localizedExample(chinese: isZh) {
                                    Text(hint)
                                        .font(.system(size: 11, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.tail)
                                } else if let host = item.destinationHost {
                                    Text(host)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }
                            .padding(.horizontal, 8)
                            .frame(height: 24)
                            .background(commands.selection == index ? Color.accentColor.opacity(0.17) : .clear,
                                        in: RoundedRectangle(cornerRadius: 6))
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(commands.selection == index ? .isSelected : [])
                        .id(index)
                    }
                }
            }
            .onChange(of: commands.selection) { _, index in scroll.scrollTo(index) }
        }
    }

    func entryTitle(_ item: LumenCommandCatalog.Entry) -> String {
        localizedTitle(item.commandID, fallback: item.title)
    }

    private func localizedTitle(_ id: String, fallback: String) -> String {
        switch id {
        case "discover": return t("命令列表", "Browse Commands")
        case "qa": return tr("agent.command_title")
        case "translate": return t("翻译", "Translate")
        case "google": return t("搜索 Google", fallback)
        case "github": return t("搜索 GitHub", fallback)
        case "wikipedia": return t("搜索维基百科", fallback)
        case "maps": return t("搜索 Google 地图", fallback)
        case "img": return t("按画面搜索图片", "Search Images by Description")
        case "clipboard": return t("剪贴板历史", "Clipboard History")
        case "window": return t("窗口管理与自动分屏", "Window Management & Auto-Tile")
        case "window:ratio21": return t("2:1 比例分屏", "2:1 Split Ratio")
        case "window:swap": return tr("window.cmd.swap_title")
        case "window:rotate": return tr("window.cmd.rotate_title")
        case "tab": return tr("tab.section_title")
        case "filter:size": return t("按文件大小筛选", "Filter by Size")
        case "filter:modified": return t("按修改时间筛选", "Filter by Modified Date")
        case "filter:kind": return t("按文件类型筛选", "Filter by File Kind")
        case "filter:ext": return t("按扩展名筛选", "Filter by Extension")
        default: return fallback
        }
    }

    private var isQuestionCard: Bool {
        if case .question = commands.resolution { return true }
        if case .missingArgument(let id) = commands.resolution, id == "qa" { return true }
        return false
    }

    var title: String {
        switch commands.resolution {
        case .question: return tr("agent.command_title")
        case .missingArgument(let id) where id == "qa": return tr("agent.command_title")
        case .web(let id, let title, _): return localizedTitle(id, fallback: title)
        default: return t("启动器命令", "Launcher Command")
        }
    }

    private var symbol: String {
        if isQuestionCard { return "sparkles" }
        return "globe"
    }

    private var canActivate: Bool {
        switch commands.resolution {
        case .web: return true
        case .question: return provider.answerWithSavedProvider() != nil
        case .missingArgument(let id) where id == "qa": return true
        default: return false
        }
    }

    private var actionTitle: String {
        if case .missingArgument(let id) = commands.resolution, id == "qa" {
            return tr("agent.open_window_action")
        }
        if case .answer = commands.answer { return t("复制", "Copy") }
        if case .web = commands.resolution { return t("在浏览器中打开", "Open in Browser") }
        if commands.answer == .failed { return t("重试", "Retry") }
        return t("发送", "Send")
    }

    private var message: String {
        switch commands.resolution {
        case .question:
            if commands.answer == .failed {
                return t("请求失败。检查模型和服务设置后可重试。", "Request failed. Check the model and provider settings, then retry.")
            }
            guard let active = provider.provider, provider.answerWithSavedProvider() != nil,
                  let endpoint = try? TranslationEndpoint(active.endpoint, allowLanHttp: provider.allowLanHttp) else {
                return t("请先选择提供商和模型。", "Choose a provider and model first.")
            }
            let host = endpoint.url.host() ?? ""
            let local = ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host)
            let isLan = !local && endpoint.url.scheme?.lowercased() == "http"
                && TextEmbeddingBackendConfig.isAllowedLocalHTTPHost(host, allowLanHttp: provider.allowLanHttp)
            let destination = local
                ? t("本机 · \(active.name)", "On this Mac · \(active.name)")
                : isLan
                    ? t("局域网 · \(active.name) (\(host))", "LAN · \(active.name) (\(host))")
                    : "\(active.name) · \(host)"
            if commands.answer == .loading { return t("正在等待 \(destination)…", "Waiting for \(destination)…") }
            if let contextBadge, !contextBadge.isEmpty {
                return tr("rag.scoped_ready_hint", ["destination": destination])
            }
            return tr("agent.quick_ready_hint", ["destination": destination])
        case .web(_, _, let url):
            if commands.webFailed { return t("未能打开浏览器。请检查默认浏览器后重试。", "Could not open the browser. Check your default browser and retry.") }
            return t("按回车将搜索词发送至 \(url.host() ?? "")。", "Press Return to send the search terms to \(url.host() ?? "").")
        case .missingArgument(let id):
            if id == "img" { return t("输入「img 红色帆船」按画面搜索。", "Try “img red sailboat” to search by image content.") }
            if id == "qa", let contextBadge, !contextBadge.isEmpty {
                return tr("rag.scoped_prompt_hint")
            }
            if id == "qa" {
                return tr("agent.empty_prompt_hint")
            }
            return t("在命令后输入内容。", "Enter text after the command.")
        case .argumentTooLong(_, let max):
            return t("内容超出 \(max) 字节。", "The input exceeds \(max) bytes.")
        default: return ""
        }
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, locale: effectiveLocale) }
}

// A native non-editable text view preserves wrapping and text selection for plain output & definitions.
@MainActor
struct LauncherScrollableText: NSViewRepresentable {
    let text: String
    let label: String
    let identifier: String
    var page = 0

    final class Coordinator {
        var page = 0
        var lastText: String?
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.identifier = NSUserInterfaceItemIdentifier(identifier)
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        let display = NSTextView(frame: .zero)
        display.isEditable = false
        display.isRichText = false
        display.isAutomaticLinkDetectionEnabled = false
        display.isVerticallyResizable = true
        display.autoresizingMask = [.width]
        display.textContainer?.widthTracksTextView = true
        display.textContainer?.lineFragmentPadding = 0
        display.drawsBackground = false
        display.font = .systemFont(ofSize: 13)
        display.textColor = .labelColor
        scroll.documentView = display
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let display = scroll.documentView as? NSTextView else { return }
        display.setAccessibilityLabel(label)
        if context.coordinator.lastText != text {
            let savedOrigin = scroll.contentView.bounds.origin
            context.coordinator.lastText = text
            if display.string != text {
                display.string = text
            }
            if savedOrigin.y > 0 {
                if let manager = display.layoutManager, let container = display.textContainer {
                    manager.ensureLayout(for: container)
                }
                let maxY = max(0, display.frame.height - scroll.contentView.bounds.height)
                scroll.contentView.scroll(to: NSPoint(x: 0, y: min(savedOrigin.y, maxY)))
                scroll.reflectScrolledClipView(scroll.contentView)
            }
        }
        let delta = page - context.coordinator.page
        context.coordinator.page = page
        guard delta != 0 else { return }
        if let manager = display.layoutManager, let container = display.textContainer {
            manager.ensureLayout(for: container)
        }
        let view = scroll.contentView.bounds
        let maximum = max(0, display.frame.height - view.height)
        let y = min(maximum, max(0, view.minY + CGFloat(delta) * max(18, view.height - 18)))
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(scroll.contentView)
    }
}

@MainActor
final class LauncherScriptCatalog: ObservableObject {
    let shortcutsExecutable: URL
    @Published private(set) var scriptsEnabled: Bool
    @Published private(set) var folder: String?
    @Published private(set) var shortcutsEnabled: Bool
    @Published private(set) var scripts: [LauncherExecutable] = []
    @Published private(set) var shortcuts: [LauncherExecutable] = []
    @Published private(set) var scriptLoading = false
    @Published private(set) var shortcutLoading = false
    @Published private(set) var scriptFailed = false
    @Published private(set) var shortcutFailed = false
    private let defaults: UserDefaults?
    private var scriptLoad: Task<Void, Never>?
    private var shortcutLoad: Task<Void, Never>?

    init(defaults: UserDefaults?, shortcutsExecutable: URL = URL(fileURLWithPath: "/usr/bin/shortcuts")) {
        self.defaults = defaults
        self.shortcutsExecutable = shortcutsExecutable
        let savedFolder = defaults?.string(forKey: "localScriptsFolder")
        folder = savedFolder
        scriptsEnabled = savedFolder != nil && defaults?.bool(forKey: "localScriptsEnabled") == true
        shortcutsEnabled = defaults?.bool(forKey: "appleShortcutsEnabled") == true
    }

    func selectFolder(_ url: URL) {
        guard let path = LauncherScriptFiles.path(url) else { scriptFailed = true; return }
        if folder != path { scripts = [] }
        folder = path
        defaults?.set(path, forKey: "localScriptsFolder")
        reloadScripts()
    }

    func createAndEnable() {
        scriptLoad?.cancel()
        scriptLoading = true
        scriptFailed = false
        scriptLoad = Task { [weak self] in
            let folder = await LauncherProcess.offMain { $0.isCancelled ? nil : LauncherScriptFiles.createSuggestedFolder() }
            guard !Task.isCancelled, let self else { return }
            self.scriptLoading = false
            self.scriptLoad = nil
            guard let folder else { self.scriptFailed = true; return }
            self.selectFolder(folder)
            self.setScriptsEnabled(true)
        }
    }

    func setScriptsEnabled(_ enabled: Bool) {
        guard !enabled || folder != nil else { return }
        scriptsEnabled = enabled
        defaults?.set(enabled, forKey: "localScriptsEnabled")
        reloadScripts()
    }

    func reloadScripts() {
        scriptLoad?.cancel()
        scriptLoad = nil
        scriptFailed = false
        guard scriptsEnabled, let folder else { scripts = []; scriptLoading = false; return }
        scriptLoading = true
        scriptLoad = Task { [weak self] in
            let commands = await LauncherProcess.offMain { work in LauncherScriptFiles.scan(folder) { work.isCancelled } }
            guard !Task.isCancelled, let self else { return }
            self.scripts = commands ?? []
            self.scriptFailed = commands == nil
            self.scriptLoading = false
            self.scriptLoad = nil
        }
    }

    func setShortcutsEnabled(_ enabled: Bool) {
        shortcutsEnabled = enabled
        defaults?.set(enabled, forKey: "appleShortcutsEnabled")
        refreshShortcuts()
    }

    func refreshShortcuts() {
        shortcutLoad?.cancel()
        shortcutLoad = nil
        shortcutFailed = false
        guard shortcutsEnabled else { shortcuts = []; shortcutLoading = false; return }
        shortcutLoading = true
        let executable = shortcutsExecutable.path
        shortcutLoad = Task { [weak self] in
            let result = await LauncherProcess.offMain { work in
                LauncherProcess.run(executable, arguments: ["list"], deadline: ContinuousClock.now + .seconds(5)) { work.isCancelled }
            }
            guard !Task.isCancelled, let self else { return }
            let names = Self.shortcutNames(result)
            if let names {
                self.shortcuts = names.map { LauncherExecutable(source: .shortcut($0), title: $0, mode: .fullOutput) }
            }
            self.shortcutFailed = names == nil
            self.shortcutLoading = false
            self.shortcutLoad = nil
        }
    }

    static func shortcutNames(_ result: LauncherProcess.Result) -> [String]? {
        guard result.succeeded, !result.stdout.truncated,
              let listing = String(data: result.stdout.bytes, encoding: .utf8) else { return nil }
        var seen = Set<String>()
        return listing.split { $0 == "\n" || $0 == "\r" || $0 == "\r\n" }.map(String.init).filter {
            !$0.utf8.contains(0) && !$0.allSatisfy(\.isWhitespace) && seen.insert($0).inserted
        }
    }

    func contains(_ command: LauncherExecutable) -> Bool {
        switch command.source {
        case .script: return scriptsEnabled && scripts.contains(command)
        case .shortcut: return shortcutsEnabled && shortcuts.contains(command)
        }
    }

    @discardableResult func close() -> Task<Void, Never>? {
        scriptLoad?.cancel()
        shortcutLoad?.cancel()
        return shortcutLoad
    }
}
