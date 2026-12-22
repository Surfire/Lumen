import AppKit
import ApplicationServices
import ServiceManagement
import SwiftUI

enum SettingsPage: String, CaseIterable, Identifiable {
    case general, index, translation, quicklinks, snippets, scripts, advanced

    var id: Self { self }

    @MainActor func title(_ model: Launcher) -> String {
        switch self {
        case .general: return model.tr("settings.general_9239ee")
        case .index: return model.tr("settings.index_c2df9b")
        case .translation: return model.tr("settings.ai_models_b1c495")
        case .quicklinks: return model.tr("settings.quicklinks_40020b")
        case .snippets: return model.tr("settings.snippets_ae05fb")
        case .scripts: return model.tr("settings.scripts_381e32")
        case .advanced: return model.tr("settings.status_about_098fcd")
        }
    }

    @MainActor func subtitle(_ model: Launcher) -> String {
        switch self {
        case .general: return model.tr("settings.mac.general_subtitle")
        case .index: return model.tr("settings.folders_filters_volumes_c30fd6")
        case .translation: return model.tr("settings.embeddings_images_ai_f8fb0a")
        case .quicklinks: return model.tr("settings.aliases_web_shortcuts_e81caa")
        case .snippets: return model.tr("settings.saved_phrases_templates_7ac199")
        case .scripts: return model.tr("settings.local_scripts_shortcuts_067d1a")
        case .advanced: return model.tr("settings.mac.status_subtitle")
        }
    }

    var symbol: String {
        switch self {
        case .general: return "gearshape"
        case .index: return "folder.badge.gearshape"
        case .translation: return "sparkles"
        case .quicklinks: return "link"
        case .snippets: return "text.badge.plus"
        case .scripts: return "terminal"
        case .advanced: return "waveform.path.ecg"
        }
    }
}

enum ScopeFolders {
    case include, exclude, content

    var paths: WritableKeyPath<IndexScope, [String]> {
        switch self {
        case .include: return \.allow
        case .exclude: return \.deny
        case .content: return \.contentFolders
        }
    }

    @MainActor func title(_ model: Launcher) -> String {
        switch self {
        case .include: return model.tr("settings.include_only_6c653b")
        case .exclude: return model.tr("settings.exclude_f4c16b")
        case .content: return model.tr("settings.content_folders_e56abc")
        }
    }
}

@MainActor
final class SettingsSession: ObservableObject {
    let model: Launcher
    let indexStatus: IndexStatusState
    private let pageChanged: (SettingsPage?, SettingsPage?) -> Void
    @Published var page: SettingsPage? = .general {
        didSet { if page != oldValue { pageChanged(oldValue, page) } }
    }
    @Published var pendingSnippetContent: String?
    @Published private(set) var draft: IndexScope?
    @Published private(set) var launchAtLogin = false
    @Published private(set) var loginItemNeedsApproval = false
    @Published private(set) var loginItemFailed = false
    @Published private(set) var contentPreview: ContentScopePreview?
    @Published private(set) var previewLoading = false
    let canManageLoginItem: Bool
    private var previewProcess: Process?
    private var previewGeneration = 0

    init(model: Launcher, indexStatus: IndexStatusState? = nil, manageLoginItem: Bool,
         pageChanged: @escaping (SettingsPage?, SettingsPage?) -> Void) {
        self.model = model
        self.indexStatus = indexStatus ?? model.indexStatus
        self.pageChanged = pageChanged
        canManageLoginItem = manageLoginItem && Bundle.main.bundleURL.pathExtension == "app"
    }

    func refreshLoginItem() {
        guard canManageLoginItem else { return }
        let status = SMAppService.mainApp.status
        loginItemNeedsApproval = status == .requiresApproval
        launchAtLogin = status == .enabled || loginItemNeedsApproval
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        guard canManageLoginItem else { return }
        do {
            if enabled { try SMAppService.mainApp.register() }
            else { try SMAppService.mainApp.unregister() }
            loginItemFailed = false
        } catch { loginItemFailed = true }
        refreshLoginItem()
    }

    private var baseline: IndexScope {
        var scope = (!indexStatus.scopePending ? indexStatus.savedScope : nil) ?? indexStatus.scope
        // The engine materializes derived roots in the saved scope.
        if scope.roots == scope.allow || (scope.roots == ["/"] && scope.allow.isEmpty) { scope.roots = [] }
        return scope
    }

    var scope: IndexScope { draft ?? baseline }
    var hasChanges: Bool { draft.map { $0 != baseline } ?? false }

    var canEditScope: Bool {
        model.fileIndexingEnabled && indexStatus.indexPhase != .checking && (indexStatus.savedScope != nil || model.needsScopeSetup)
    }
    var canApply: Bool { canEditScope && model.canApplyScope && (hasChanges || model.needsScopeSetup) }

    var canRebuild: Bool {
        model.canApplyScope && indexStatus.savedScope != nil && indexStatus.indexPhase == .ready && !indexStatus.scopePending
    }

    func setDocuments(_ enabled: Bool) {
        var next = scope
        next.documents = enabled
        draft = next
    }

    func add(_ urls: [URL], to group: ScopeFolders) {
        var next = scope
        var seen = Set(next[keyPath: group.paths])
        let paths = urls.filter(\.isFileURL).map(IndexScope.folderPath)
        next[keyPath: group.paths].append(contentsOf: paths.filter { seen.insert($0).inserted })
        if next != scope { draft = next }
        if group == .content { refreshContentPreview() }
    }

    func remove(_ path: String, from group: ScopeFolders) {
        var next = scope
        next[keyPath: group.paths].removeAll { $0 == path }
        if next != scope { draft = next }
        if group == .content { refreshContentPreview() }
    }

    func discard() {
        draft = nil
        refreshContentPreview()
    }

    var contentFilter: ContentFilter { scope.content_filter ?? ContentFilter() }

    func updateContentFilter(_ change: (inout ContentFilter) -> Void) {
        var filter = contentFilter
        change(&filter)
        var next = scope
        // Leave an untouched default unset so a saved scope without a filter shows no pending change.
        next.content_filter = filter == ContentFilter() && baseline.content_filter == nil ? nil : filter
        guard next != scope else { return }
        draft = next
        refreshContentPreview()
    }

    var filenameFilter: FilenameFilter { scope.filename_filter ?? FilenameFilter() }

    func updateFilenameFilter(_ change: (inout FilenameFilter) -> Void) {
        var filter = filenameFilter
        change(&filter)
        var next = scope
        // Keep an explicit empty filter when clearing a previously saved rule so `--filename-filter-json {}` is sent.
        next.filename_filter = filter.isEmpty && baseline.filename_filter == nil ? nil : filter
        guard next != scope else { return }
        draft = next
    }

    func excludeNoise(_ folder: ContentScopePreview.Subfolder) {
        updateContentFilter { filter in
            if !filter.deny_folders.contains(folder.path) { filter.deny_folders.append(folder.path) }
        }
    }

    /// Settings-only, read-only engine query; never runs on the launcher hot path.
    func refreshContentPreview() {
        previewGeneration &+= 1
        let generation = previewGeneration
        if previewProcess?.isRunning == true { previewProcess?.terminate() }
        previewProcess = nil
        let roots = scope.contentFolders
        guard !roots.isEmpty else {
            contentPreview = nil
            previewLoading = false
            return
        }
        previewLoading = true
        previewProcess = model.previewContentScope(roots: roots, filter: scope.content_filter) { [weak self] preview in
            guard let self, self.previewGeneration == generation else { return }
            self.previewProcess = nil
            self.previewLoading = false
            self.contentPreview = preview
        }
    }

    func apply() {
        guard canApply else { return }
        let requested = scope
        draft = nil
        model.applyScope(requested)
    }
}

struct LauncherSettings: View {
    @ObservedObject var model: Launcher
    @ObservedObject var indexStatus: IndexStatusState
    @ObservedObject var session: SettingsSession
    let translation: TranslationPanelModel
    let volumes: ExternalVolumeCatalog
    @ObservedObject var images: LauncherImageSearch
    let clipboard: ClipboardManager
    @ObservedObject var windowManagement: WindowManagement
    @ObservedObject var scriptCatalog: LauncherScriptCatalog
    @ObservedObject var gemmaAssets: GemmaAssetManager = .shared
    let updates: UpdateSettings?
    let chooseScriptsFolder: () -> Void
    let chooseImageFolder: () -> Void
    let chooseImageProjector: () -> Void
    let chooseQuicklinkFolder: (@escaping (URL) -> Void) -> Void
    let recordShortcut: (NSEvent) -> Void
    var selectDoubleTapShortcut: (DoubleTapModifier?) -> Void = { _ in }
    let disableShortcut: () -> Void
    var recordClipboardShortcut: (NSEvent) -> Void = { _ in }
    var clearClipboardShortcut: () -> Void = {}
    var onShortcutRecordingChanged: (Bool) -> Void = { _ in }
    let chooseDirectories: (ScopeFolders) -> Void
    let chooseDiagnosticFile: () -> Void
    var exportDiagnostics: () -> String? = { nil }
    @State private var confirmRebuild = false
    @State private var diagnosticsExportMessage: String?
    @State private var diagnosticsExportIsError = false
    @State private var advancedMaintenanceExpanded = false
    @State private var panelKeybindingsExpanded = false
    @State private var permissionsExpanded = false
    @State private var localEmbeddingAdvancedExpanded = false
    @State private var searchQuery = ""
    @State private var selectedSearchIndex = 0
    @State private var pendingScrollAnchorID: String?
    @State private var scrollRequestToken = 0
    @State private var highlightedAnchorID: String?
    @State private var highlightClearWorkItem: DispatchWorkItem?
    @FocusState private var sidebarFocus: SettingsPage?
    @FocusState private var searchFieldFocused: Bool

    private var page: SettingsPage { session.page ?? .general }
    private var trimmedSearchQuery: String { searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var searchResults: [SettingsCatalogEntry] {
        guard !trimmedSearchQuery.isEmpty else { return [] }
        return SettingsCatalogStore.shared.search(trimmedSearchQuery)
    }

    static func aboutDisplayTitle() -> String { "Lumen" }

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            LumenSettingsHairline()
                .frame(width: 1)
                .frame(maxHeight: .infinity)
            VStack(spacing: 0) {
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: SettingsTheme.spacingLG) {
                            pageHeader
                            switch page {
                            case .general: general
                            case .index: indexAndPrivacy
                            case .quicklinks:
                                QuicklinksView(model: model, library: model.shortcuts, chooseFolder: chooseQuicklinkFolder)
                                    .settingsSearchAnchor("settings-sec-quicklinks", highlighted: highlightedAnchorID)
                            case .snippets:
                                SnippetSettingsView(
                                    model: model,
                                    library: model.snippets,
                                    clipboardPreviewText: { clipboard.currentPasteboardPreviewText() },
                                    prefillContent: $session.pendingSnippetContent
                                )
                                .settingsSearchAnchor("settings-sec-snippets", highlighted: highlightedAnchorID)
                            case .translation: aiAndModels
                            case .scripts: scriptsAndShortcuts
                            case .advanced: statusAndAbout
                            }
                        }
                        .frame(maxWidth: 640, alignment: .leading)
                        .padding(.horizontal, 28)
                        .padding(.vertical, 24)
                        .frame(maxWidth: .infinity)
                    }
                    .onAppear {
                        executePendingScroll(proxy: proxy)
                    }
                    .onChange(of: scrollRequestToken) { _, _ in
                        executePendingScroll(proxy: proxy)
                    }
                }
                .id(page)
                if page == .index { applyBar }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(SettingsTheme.canvasBackground)
        }
        .background {
            Button("") { searchFieldFocused = true }
                .keyboardShortcut("f", modifiers: .command)
                .frame(width: 0, height: 0)
                .opacity(0.001)
                .accessibilityHidden(true)
        }
        .environment(\.lumenSettingsZh, model.zh)
        .frame(minWidth: 740, minHeight: 560)
        .toggleStyle(.switch)
        .labeledContentStyle(SettingsValueStyle())
    }

    // MARK: - Sidebar (198pt Warm Editorial)

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Lumen")
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(LumenTheme.textPrimary)
                Text(model.tr("settings.preferences_9dfd34"))
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(LumenTheme.textTertiary)
            }
            .padding(.horizontal, 16)
            .padding(.top, 34)
            .padding(.bottom, 10)

            sidebarSearchField
                .padding(.horizontal, 10)
                .padding(.bottom, 10)

            ScrollView {
                if trimmedSearchQuery.isEmpty {
                    VStack(spacing: 3) {
                        ForEach(SettingsPage.allCases) { item in
                            navPill(item)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.bottom, 12)
                    .onMoveCommand(perform: navigateSidebar)
                } else {
                    sidebarSearchResultsView
                        .padding(.horizontal, 10)
                        .padding(.bottom, 12)
                }
            }

            Spacer(minLength: 0)

            LumenSettingsHairline()
                .padding(.horizontal, 14)

            HStack(spacing: 7) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 18, height: 18)
                    .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .accessibilityHidden(true)
                Text("v\(version)")
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model.tr("settings.settings_pages_fe1f23"))
        .frame(width: 198)
        .background(SettingsTheme.sidebarBackground)
    }

    private func navPill(_ item: SettingsPage) -> some View {
        let selected = item == page
        let showUpdateDot = item == .advanced && updates?.release != nil
        return Button {
            session.page = item
        } label: {
            HStack(spacing: 9) {
                Image(systemName: item.symbol)
                    .font(.system(size: 13.5, weight: selected ? .semibold : .medium))
                    .foregroundStyle(selected ? LumenTheme.amber : LumenTheme.textSecondary)
                    .frame(width: 18, alignment: .center)
                    .accessibilityHidden(true)
                Text(item.title(model))
                    .font(.system(size: 13, weight: selected ? .semibold : .medium))
                    .foregroundStyle(selected ? LumenTheme.navActiveTitle : LumenTheme.textPrimary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 2)
                if showUpdateDot {
                    Circle()
                        .fill(LumenTheme.amber)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, 12)
            .padding(.trailing, 10)
            .padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                    .fill(selected ? LumenTheme.navActiveBackground : Color.clear)
            )
            .overlay(alignment: .leading) {
                if selected {
                    RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                        .fill(LumenTheme.navActiveIndicator)
                        .frame(width: 3, height: 18)
                        .padding(.leading, 3)
                        .accessibilityHidden(true)
                }
            }
            .lumenFocusRing(isFocused: sidebarFocus == item, cornerRadius: LumenTheme.cornerMD)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focused($sidebarFocus, equals: item)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("settings.page.\(item.rawValue)")
    }

    private func navigateSidebar(_ direction: MoveCommandDirection) {
        guard let current = sidebarFocus, let index = SettingsPage.allCases.firstIndex(of: current) else { return }
        let next: Int
        switch direction {
        case .up: next = index - 1
        case .down: next = index + 1
        default: return
        }
        guard SettingsPage.allCases.indices.contains(next) else { return }
        let destination = SettingsPage.allCases[next]
        sidebarFocus = destination
        session.page = destination
    }

    private var sidebarSearchField: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(searchFieldFocused ? LumenTheme.amber : LumenTheme.textTertiary)
                .accessibilityHidden(true)
            TextField(
                "",
                text: $searchQuery,
                prompt: Text(model.tr("settings.mac.search_placeholder"))
                    .foregroundStyle(LumenTheme.textTertiary)
            )
            .textFieldStyle(.plain)
            .font(.system(size: 12))
            .foregroundStyle(LumenTheme.textPrimary)
            .focused($searchFieldFocused)
            .accessibilityIdentifier("settings.search.input")
            .onChange(of: searchQuery) { _, _ in
                selectedSearchIndex = 0
            }
            .onKeyPress(.downArrow) {
                let count = searchResults.count
                guard count > 0 else { return .ignored }
                selectedSearchIndex = (selectedSearchIndex + 1) % count
                return .handled
            }
            .onKeyPress(.upArrow) {
                let count = searchResults.count
                guard count > 0 else { return .ignored }
                selectedSearchIndex = (selectedSearchIndex - 1 + count) % count
                return .handled
            }
            .onKeyPress(.return) {
                let matches = searchResults
                guard !matches.isEmpty else { return .ignored }
                let idx = min(max(0, selectedSearchIndex), matches.count - 1)
                jumpToSetting(matches[idx])
                return .handled
            }
            .onKeyPress(.escape) {
                guard !searchQuery.isEmpty else { return .ignored }
                searchQuery = ""
                selectedSearchIndex = 0
                searchFieldFocused = false
                return .handled
            }

            if !searchQuery.isEmpty {
                Button {
                    searchQuery = ""
                    selectedSearchIndex = 0
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 11.5))
                        .foregroundStyle(LumenTheme.textTertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(model.tr("settings.mac.clear_search"))
                .accessibilityIdentifier("settings.search.clear")
            } else {
                Text("⌘F")
                    .font(.system(size: 9.5, weight: .medium))
                    .foregroundStyle(LumenTheme.textTertiary.opacity(0.75))
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5.5)
        .background(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .fill(LumenTheme.inputBackground)
        )
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .strokeBorder(LumenTheme.inputBorder(contrast: .standard), lineWidth: 0.75)
                .allowsHitTesting(false)
        )
        .lumenFocusRing(isFocused: searchFieldFocused, cornerRadius: LumenTheme.cornerMD)
    }

    @ViewBuilder
    private var sidebarSearchResultsView: some View {
        let matches = searchResults
        if matches.isEmpty {
            VStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 18))
                    .foregroundStyle(LumenTheme.textTertiary)
                    .padding(.top, 16)
                Text(model.tr("settings.mac.no_matching_settings"))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(LumenTheme.textSecondary)
                Text(model.tr("settings.mac.search_empty_hint"))
                    .font(.system(size: 10.5))
                    .foregroundStyle(LumenTheme.textTertiary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 6)
        } else {
            VStack(alignment: .leading, spacing: 4) {
                Text(model.tr("settings.mac.matching_settings_count", ["count": "\(matches.count)"]))
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(LumenTheme.textTertiary)
                    .padding(.horizontal, 6)
                    .padding(.bottom, 2)

                ForEach(Array(matches.enumerated()), id: \.element.id) { idx, entry in
                    let isSelected = idx == min(max(0, selectedSearchIndex), matches.count - 1)
                    Button {
                        selectedSearchIndex = idx
                        jumpToSetting(entry)
                    } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 5) {
                                Text(entry.title(zh: model.zh))
                                    .font(.system(size: 12, weight: .semibold))
                                    .foregroundStyle(isSelected ? LumenTheme.navActiveTitle : LumenTheme.textPrimary)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                Spacer(minLength: 2)
                                Text(entry.tab.badgeTitle(zh: model.zh))
                                    .font(.system(size: 9.5, weight: .medium))
                                    .foregroundStyle(LumenTheme.amber)
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1.5)
                                    .background(Capsule().fill(LumenTheme.amber.opacity(0.12)))
                                    .fixedSize()
                            }
                            Text(entry.summary(zh: model.zh))
                                .font(.system(size: 10.5))
                                .foregroundStyle(LumenTheme.textSecondary)
                                .lineLimit(2)
                                .multilineTextAlignment(.leading)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.leading, 10)
                        .padding(.trailing, 8)
                        .padding(.vertical, 7)
                        .background(
                            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                                .fill(isSelected ? LumenTheme.navActiveBackground : Color.clear)
                        )
                        .overlay(alignment: .leading) {
                            if isSelected {
                                RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                                    .fill(LumenTheme.navActiveIndicator)
                                    .frame(width: 3, height: 22)
                                    .padding(.leading, 3)
                                    .accessibilityHidden(true)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("settings.search.result.\(entry.id)")
                }
            }
        }
    }

    private func jumpToSetting(_ entry: SettingsCatalogEntry) {
        if let expand = entry.expand_target {
            switch expand {
            case .panelKeybindings: panelKeybindingsExpanded = true
            case .systemPermissions: permissionsExpanded = true
            case .advancedMaintenance: advancedMaintenanceExpanded = true
            case .localEmbeddingEngine: localEmbeddingAdvancedExpanded = true
            }
        }
        pendingScrollAnchorID = entry.anchor_id
        session.page = entry.tab.page
        scrollRequestToken &+= 1
        triggerHighlightFlash(anchorID: entry.anchor_id)
    }

    private func executePendingScroll(proxy: ScrollViewProxy) {
        guard let anchorID = pendingScrollAnchorID else { return }
        pendingScrollAnchorID = nil
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) {
            if LumenMotion.prefersReducedMotion {
                proxy.scrollTo(anchorID, anchor: .center)
            } else {
                withAnimation(.easeOut(duration: 0.24)) {
                    proxy.scrollTo(anchorID, anchor: .center)
                }
            }
        }
    }

    private func triggerHighlightFlash(anchorID: String) {
        highlightClearWorkItem?.cancel()
        highlightedAnchorID = anchorID
        let clear = DispatchWorkItem {
            highlightedAnchorID = nil
        }
        highlightClearWorkItem = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.6, execute: clear)
    }

    @ViewBuilder private var pageHeader: some View {
        switch page {
        case .general:
            LumenSettingsHeader(
                kicker: "GENERAL",
                title: model.tr("settings.general_9239ee"),
                description: model.tr("settings.global_shortcut_appearance_language_default_297990")
            )
        case .index:
            LumenSettingsHeader(
                kicker: "INDEX",
                title: model.tr("settings.index_scope_a120f7"),
                description: model.tr("settings.manage_content_semantic_folders_filename_9c1be1")
            )
        case .translation:
            LumenSettingsHeader(
                kicker: "AI & MODELS",
                title: model.tr("settings.ai_models_b1c495"),
                description: model.tr("settings.configure_text_embedding_engines_visual_d7ffee")
            )
        case .quicklinks:
            LumenSettingsHeader(
                kicker: "QUICKLINKS",
                title: model.tr("settings.quicklinks_40020b"),
                description: model.tr("settings.custom_search_aliases_pinned_apps_7a90d1")
            )
        case .snippets:
            EmptyView()
        case .scripts:
            LumenSettingsHeader(
                kicker: "SCRIPTS & SHORTCUTS",
                title: model.tr("settings.scripts_shortcuts_5372dd"),
                description: model.tr("settings.enable_local_executable_scripts_and_9b4dbb")
            )
        case .advanced:
            LumenSettingsHeader(
                kicker: "STATUS & ABOUT",
                title: model.tr("settings.status_about_098fcd"),
                description: model.tr("settings.mac.watch_status_desc")
            )
        }
    }

    // MARK: - General

    @ViewBuilder private var general: some View {
        let prioritizePermissions = windowManagement.issue == .permissionRequired
        if prioritizePermissions {
            SystemPermissionsSettingsCard(
                model: model,
                windowManagement: windowManagement,
                indexStatus: indexStatus,
                detailsExpanded: $permissionsExpanded
            )
            .settingsSearchAnchor("settings-sec-permissions", highlighted: highlightedAnchorID)
        }

        LumenSettingsCard(title: model.tr("settings.startup_shortcut_1038ff"), icon: "command", helpID: "help.shortcuts") {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 12) {
                    startupWell
                        .frame(width: 192)
                        .frame(maxHeight: .infinity, alignment: .topLeading)
                    shortcutWell
                        .frame(minWidth: 280, maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                }

                VStack(alignment: .leading, spacing: 10) {
                    startupWell
                    shortcutWell
                }
            }

            if let issue = model.hotKeyIssue {
                Label(issue.title(model), systemImage: "exclamationmark.circle")
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.amber)
            }
            if model.hotKey?.cyclesMacWindows == true {
                note(model.tr("settings.macos_also_uses_to_cycle_4519cf"))
            }
            note(model.tr("settings.open_search_is_always_available_d91250"))
            LumenSettingsHairline()
            PanelKeybindingsSettingsSection(
                model: model,
                store: model.keybindings,
                expanded: $panelKeybindingsExpanded,
                onRecordingChanged: onShortcutRecordingChanged
            )
            .settingsSearchAnchor("settings-sec-keybindings", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)
        }
        .settingsSearchAnchor("settings-sec-startup", highlighted: highlightedAnchorID)

        LumenSettingsCard(title: model.tr("settings.appearance_behavior_f723b6"), icon: "slider.horizontal.3") {
            HStack(alignment: .top, spacing: 12) {
                LumenSettingsWell(padding: 12) {
                    VStack(alignment: .leading, spacing: 8) {
                        wellKicker(model.tr("settings.appearance_41def7"))
                        Picker(model.tr("settings.appearance_41def7"),
                               selection: Binding(get: { model.appearanceMode }, set: { model.setAppearanceMode($0) })) {
                            Text(model.tr("settings.system_bc0792")).tag(AppearanceMode.system)
                            Text(model.tr("settings.light_a36ef8")).tag(AppearanceMode.light)
                            Text(model.tr("settings.dark_ae1ef0")).tag(AppearanceMode.dark)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .accessibilityIdentifier("settings.appearance")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)

                LumenSettingsWell(padding: 12) {
                    VStack(alignment: .leading, spacing: 8) {
                        wellKicker(model.tr("settings.language.title"))
                        Picker(model.tr("settings.language.title"),
                               selection: Binding(
                                   get: { LumenLocale.normalizeSetting(model.language) },
                                   set: { model.set(\.language, to: $0) }
                               )) {
                            Text(model.tr("settings.language.system")).tag("system")
                            ForEach(LumenLocale.allCases) { loc in
                                Text(loc.nativeName).tag(loc.rawValue)
                            }
                        }
                        .labelsHidden()
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("settings.language")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)
            }
            .settingsSearchAnchor("settings-sec-appearance", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 5) {
                        wellKicker(model.tr("settings.default_file_action_f7b27b"))
                        SettingsHelpButton(helpID: "help.file_default_action")
                    }
                    Picker(model.tr("settings.default_file_action_f7b27b"),
                           selection: Binding(get: { model.fileDefaultAction }, set: { model.setFileDefaultAction($0) })) {
                        Text(model.tr("settings.open_file_a1c25e")).tag(FileDefaultAction.open)
                        Text(model.tr("settings.show_in_finder_f1ec2b")).tag(FileDefaultAction.revealInFinder)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .accessibilityIdentifier("settings.file-default-action")
                    let altKey = model.keybindings.label(for: .alternateAction) ?? model.tr("keybindings.alternate_shortcut_noun")
                    Text(model.tr("settings.mac.default_action_desc", ["altKey": "\(altKey)"]))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Divider().overlay(SettingsTheme.hairline)
                    HStack(alignment: .center, spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.tr("search.recent_toggle_title"))
                                .font(.system(size: 12.5, weight: .medium))
                                .foregroundStyle(SettingsTheme.textPrimary)
                            Text(model.tr("search.recent_toggle_desc"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Toggle(model.tr("search.recent_toggle_title"), isOn: Binding(
                            get: { model.showRecentFiles },
                            set: { model.set(\.showRecentFiles, to: $0) }
                        ))
                        .labelsHidden()
                        .accessibilityIdentifier("settings.show-recent-files")
                    }
                }
            }
            .settingsSearchAnchor("settings-sec-file-action", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)
        }

        LumenSettingsCard(title: model.tr("clipboard.clipboard_history_7e969d"), icon: "clipboard", helpID: "help.clipboard_privacy") {
            ClipboardSettingsView(
                model: model,
                clipboard: clipboard,
                chinese: model.zh,
                recordShortcut: recordClipboardShortcut,
                clearShortcut: clearClipboardShortcut,
                onShortcutRecordingChanged: onShortcutRecordingChanged
            )
        }
        .settingsSearchAnchor("settings-sec-clipboard", highlighted: highlightedAnchorID)
        .onAppear { clipboard.loadHistory() }

        if !prioritizePermissions {
            SystemPermissionsSettingsCard(
                model: model,
                windowManagement: windowManagement,
                indexStatus: indexStatus,
                detailsExpanded: $permissionsExpanded
            )
            .settingsSearchAnchor("settings-sec-permissions", highlighted: highlightedAnchorID)
        }

        SearchSourcesSettingsCard(
            model: model,
            bookmarkLibrary: model.bookmarkLibrary,
            currencyStore: model.currencyStore,
            personalDataStore: model.personalDataStore
        )
        .settingsSearchAnchor("settings-sec-sources", highlighted: highlightedAnchorID)

        MigrationSettingsCard(model: model)
            .settingsSearchAnchor("settings-sec-migration", highlighted: highlightedAnchorID)
    }

    private var startupWell: some View {
        LumenSettingsWell(padding: 10) {
            VStack(alignment: .leading, spacing: 8) {
                wellKicker(model.tr("settings.mac.startup"))
                HStack(spacing: 8) {
                    Text(model.tr("settings.launch_at_login_fd1a3b"))
                        .font(.system(size: 12.5))
                        .foregroundStyle(SettingsTheme.textPrimary)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    Toggle(model.tr("settings.launch_at_login_fd1a3b"), isOn: Binding(
                        get: { session.launchAtLogin }, set: { session.setLaunchAtLogin($0) }
                    ))
                    .labelsHidden()
                    .disabled(!session.canManageLoginItem)
                    .accessibilityIdentifier("settings.launch-at-login")
                    .onAppear { session.refreshLoginItem() }
                }
                if session.loginItemNeedsApproval {
                    Button(model.tr("settings.open_login_items_settings_67e6ed")) {
                        SMAppService.openSystemSettingsLoginItems()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                }
                if session.loginItemFailed {
                    note(model.tr("settings.could_not_change_this_login_32ece9"))
                }
            }
        }
    }

    private var shortcutWell: some View {
        LumenSettingsWell(padding: 10) {
            VStack(alignment: .leading, spacing: 8) {
                wellKicker(model.tr("settings.mac.global_shortcut"))
                HStack(spacing: 6) {
                    if let hotKey = model.hotKey {
                        ShortcutKeycaps(label: hotKey.label)
                            .fixedSize()
                            .accessibilityIdentifier("settings.shortcut.value")
                    } else {
                        Text(model.tr("settings.off_e3de5a"))
                            .font(.system(size: 12.5))
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .accessibilityIdentifier("settings.shortcut.value")
                    }
                    Spacer(minLength: 4)
                    ShortcutControl(model: model, record: recordShortcut, onRecordingChanged: onShortcutRecordingChanged).fixedSize()
                    Button(model.tr("settings.disable_9a7d4e"), action: disableShortcut)
                        .buttonStyle(LumenSecondaryButtonStyle())
                        .fixedSize()
                        .disabled(model.hotKey == nil && model.hotKeyIssue == nil)
                }

                Divider().overlay(SettingsTheme.hairline)

                VStack(alignment: .leading, spacing: 6) {
                    Text(model.tr("settings.hotkey.double_tap_label"))
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(SettingsTheme.textTertiary)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 5) {
                            doubleTapStandardChip
                            ForEach(DoubleTapModifier.allCases) { mod in
                                doubleTapModifierChip(mod)
                            }
                        }
                        VStack(alignment: .leading, spacing: 5) {
                            HStack(spacing: 5) {
                                doubleTapStandardChip
                                doubleTapModifierChip(.control)
                                doubleTapModifierChip(.option)
                            }
                            HStack(spacing: 5) {
                                doubleTapModifierChip(.shift)
                                doubleTapModifierChip(.command)
                            }
                        }
                    }
                }

                if model.hotKey?.doubleTap != nil, !(windowManagement.isTrusted ?? AXIsProcessTrusted()) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.shield")
                            .font(.system(size: 12))
                            .foregroundStyle(SettingsTheme.amber)
                            .padding(.top, 1)
                            .accessibilityHidden(true)
                        Text(model.tr("settings.hotkey.double_tap_accessibility_hint"))
                            .font(.system(size: 11.5))
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 6)
                        Button(model.tr("settings.mac.accessibility_ellipsis")) {
                            windowManagement.openAccessibilitySettings()
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                        .fixedSize()
                        .accessibilityIdentifier("settings.shortcut.double-tap.accessibility")
                    }
                    .padding(.top, 2)
                }
            }
        }
    }

    private var doubleTapStandardChip: some View {
        doubleTapOptionChip(
            title: model.tr("settings.hotkey.double_tap_none"),
            selected: model.hotKey?.doubleTap == nil,
            identifier: "settings.shortcut.double-tap.none"
        ) {
            selectDoubleTapShortcut(nil)
        }
    }

    private func doubleTapModifierChip(_ mod: DoubleTapModifier) -> some View {
        doubleTapOptionChip(
            title: model.tr(mod.titleKey),
            selected: model.hotKey?.doubleTap == mod,
            identifier: "settings.shortcut.double-tap.\(mod.rawValue)"
        ) {
            selectDoubleTapShortcut(mod)
        }
    }

    private func doubleTapOptionChip(
        title: String,
        selected: Bool,
        identifier: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 11, weight: selected ? .semibold : .medium))
                .foregroundStyle(selected ? SettingsTheme.amber : SettingsTheme.textSecondary)
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(
                    Capsule().fill(selected ? SettingsTheme.amber.opacity(0.14) : SettingsTheme.cardBackground)
                )
                .overlay(
                    Capsule().strokeBorder(selected ? SettingsTheme.amber.opacity(0.35) : SettingsTheme.wellBorder, lineWidth: 0.75)
                        .allowsHitTesting(false)
                )
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }

    // MARK: - Index & Scope

    @ViewBuilder private var fullDiskAccessGuidance: some View {
        let unreadable = indexStatus.indexReport?.entries_unreadable ?? 0
        let unverified = indexStatus.indexReport?.unverified ?? 0
        if unreadable > 0 || unverified > 0 {
            FullDiskAccessBanner(
                model: model,
                unreadableCount: unreadable,
                unverifiedCount: unverified,
                openSettings: { NSWorkspace.shared.open(FullDiskAccessBanner.settingsURL) }
            )
        }
    }

    @ViewBuilder private var indexAndPrivacy: some View {
        LumenSettingsCard(
            title: model.tr("settings.file_indexing.title"),
            icon: "internaldrive"
        ) {
            Toggle(isOn: Binding(
                get: { model.fileIndexingEnabled },
                set: { model.setFileIndexingEnabled($0) }
            )) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.tr("settings.file_indexing.title"))
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(SettingsTheme.textPrimary)
                    Text(model.tr("settings.file_indexing.desc"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .toggleStyle(.switch)
            .accessibilityIdentifier("settings.file_indexing.toggle")

            if !model.fileIndexingEnabled {
                LumenSettingsWell(padding: 10) {
                    Label(
                        model.tr("settings.file_indexing.off_banner"),
                        systemImage: "info.circle"
                    )
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("settings.file_indexing.off_banner")
            }
        }
        .settingsSearchAnchor("settings-sec-file-indexing", highlighted: highlightedAnchorID)

        if model.fileIndexingEnabled {
            fullDiskAccessGuidance
        }

        LumenSettingsCard(
            title: model.tr("settings.content_semantic_folders_ac8dc4"),
            icon: "doc.text.magnifyingglass",
            helpID: "help.content_index",
            trailing: { activeEngineBadgeLink }
        ) {
            VStack(alignment: .leading, spacing: 12) {
                folderRows(.content, empty: model.tr("settings.choose_folders_to_index_for_dcd562"))
                contentScopeSummary
                LumenSettingsWell(padding: 10) {
                    Toggle(model.tr("settings.include_source_code_0c7f17"), isOn: Binding(
                        get: { session.contentFilter.enable_code },
                        set: { value in session.updateContentFilter { $0.enable_code = value } }
                    ))
                    .accessibilityIdentifier("settings.content.code")
                }
                note(model.tr("settings.dev_artifacts_such_as_node_9feca3"))
                DisclosureGroup(model.tr("settings.advanced_filter_rules_b16930")) {
                    advancedContentFilters
                }
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(SettingsTheme.textSecondary)
                .accessibilityIdentifier("settings.content.advanced")
            }
            .disabled(!session.canEditScope)

            LumenSettingsHairline()
            contentProgress
        }
        .settingsSearchAnchor("settings-sec-content-index", highlighted: highlightedAnchorID)
        .disabled(!model.fileIndexingEnabled)
        .opacity(model.fileIndexingEnabled ? 1 : 0.55)
        .onAppear { if model.fileIndexingEnabled { session.refreshContentPreview() } }

        LumenSettingsCard(title: model.tr("settings.filename_search_scope_ab48c4"), icon: "folder.badge.gearshape") {
            note(model.tr("settings.lumen_scans_locations_macos_allows_831723"))
            if !session.scope.roots.isEmpty {
                LumenSettingsWell(padding: 10) {
                    Text(model.tr("settings.existing_scan_roots_e9ae36"))
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(SettingsTheme.textPrimary)
                    ForEach(Array(Set(session.scope.roots)).sorted(), id: \.self) { path in
                        pathLabel(path)
                    }
                    note(model.tr("settings.the_rules_below_apply_within_c43724"))
                }
            }
            folderRows(.include, empty: model.tr("settings.leave_empty_to_include_accessible_9f6f27"),
                       constrainedEmpty: model.tr("settings.all_accessible_locations_within_the_816d91"))
            LumenSettingsHairline()
            folderRows(.exclude, empty: model.tr("settings.no_folders_excluded_manually_b18187"))
            LumenSettingsHairline()
            DisclosureGroup {
                advancedFilenameExclusions
            } label: {
                HStack(spacing: 6) {
                    Text(model.tr("settings.mac.advanced_exclusion_rules"))
                    if session.filenameFilter.ruleCount > 0 {
                        LumenStatusPill(
                            text: model.tr("settings.mac.filter_rules_active", ["count": "\(session.filenameFilter.ruleCount)"]),
                            color: SettingsTheme.amber
                        )
                    }
                }
            }
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(SettingsTheme.textSecondary)
            .accessibilityIdentifier("settings.filename.advanced")
        }
        .settingsSearchAnchor("settings-sec-filename-scope", highlighted: highlightedAnchorID)
        .disabled(!session.canEditScope)
        .opacity(model.fileIndexingEnabled ? 1 : 0.55)

        LumenSettingsCard(title: model.tr("settings.external_network_volumes_ff9155"), icon: "externaldrive.connected.to.line.below", helpID: "help.external_volumes") {
            LauncherExternalVolumes(launcher: model, catalog: volumes, changed: model.externalVolumesChanged)
                .accessibilityIdentifier("settings.external-volumes")
        }
        .settingsSearchAnchor("settings-sec-volumes", highlighted: highlightedAnchorID)
        .disabled(!model.fileIndexingEnabled)
        .opacity(model.fileIndexingEnabled ? 1 : 0.55)

        if model.fileIndexingEnabled, let notice = indexStatus.indexNotice {
            NoticeView(model: model, notice: notice)
        }
    }

    private var activeEngineBadgeLink: some View {
        let cfg = model.textEmbeddingBackend
        let label: String
        let color: Color
        if cfg.mode == .localOpenAI {
            let shortModel = cfg.trimmedModel.isEmpty ? model.tr("settings.unconfigured_260740") : cfg.trimmedModel
            label = model.tr("settings.mac.local_model_badge", ["model": "\(shortModel)"])
            color = model.localModelState == .ready ? SettingsTheme.green : SettingsTheme.amber
        } else {
            switch model.localModelState {
            case .ready:
                label = "Gemma 2 · \(model.tr("settings.ready_20c7c5"))"
                color = SettingsTheme.green
            case .available:
                label = "Gemma 2 · \(model.tr("gemma.installed_badge"))"
                color = SettingsTheme.green
            case .checking:
                label = "Gemma 2 · \(model.tr("settings.checking_97876b"))"
                color = SettingsTheme.amber
            case .unchecked, .unavailable:
                label = "Gemma 2 · \(model.tr("settings.configure_792c81"))"
                color = SettingsTheme.textTertiary
            }
        }
        return Button {
            session.page = .translation
        } label: {
            HStack(spacing: 5) {
                LumenStatusPill(text: label, color: color)
                Image(systemName: "chevron.right")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(SettingsTheme.textTertiary)
                    .accessibilityHidden(true)
            }
        }
        .buttonStyle(.plain)
        .help(model.tr("settings.open_ai_models_to_configure_99355d"))
    }

    @ViewBuilder private var contentScopeSummary: some View {
        if let preview = session.contentPreview {
            let counts = preview.by_category
            note(model.tr("settings.mac.scope_preview_summary", ["total": "\(preview.total_files.formatted())", "pdf": "\(counts.pdf.formatted())", "docx": "\(counts.docx.formatted())", "text": "\(counts.text.formatted())", "images": "\(counts.images.formatted())", "code": "\(counts.code.formatted())"]))
                .accessibilityIdentifier("settings.content.preview")
            let noise = preview.top_subfolders.filter { $0.suggested_noise && !session.contentFilter.deny_folders.contains($0.path) }
            if !noise.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Text(model.tr("settings.exclude_noisy_subfolders_205a91"))
                            .font(.system(size: 11.5))
                            .foregroundStyle(SettingsTheme.textTertiary)
                        ForEach(noise) { folder in
                            Button {
                                session.excludeNoise(folder)
                            } label: {
                                if let reason = Self.noiseReasonLabel(folder.noise_reason, zh: model.zh) {
                                    Label("\(folder.name) · \(reason) · \(folder.count.formatted())", systemImage: "minus.circle")
                                } else {
                                    Label("\(folder.name) · \(folder.count.formatted())", systemImage: "minus.circle")
                                }
                            }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .help(folder.path)
                        }
                    }
                }
            }
        } else if session.previewLoading {
            ProgressView().controlSize(.small)
        }
    }

    static func noiseReasonLabel(_ reason: String?, zh: Bool) -> String? {
        switch reason {
        case "ai_runtime": return zh ? "AI 运行时" : "AI Runtime"
        case "image_dump": return zh ? "高图占比" : "Image Dump"
        case "sequential_frames": return zh ? "序列帧" : "Frame Dump"
        case "high_volume": return zh ? "高频" : "High Volume"
        case "noise_dir": return zh ? "噪声" : "Noise"
        default: return nil
        }
    }

    @ViewBuilder private var advancedContentFilters: some View {
        LumenSettingsWell(padding: 12) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 14) {
                    filterToggle("PDF", \.enable_pdf)
                    filterToggle("Office", \.enable_docx)
                        .help("DOCX / XLSX / PPTX / DOC / XLS / PPT / RTF")
                    filterToggle(model.tr("clipboard.text_c3328c"), \.enable_text)
                    filterToggle(model.tr("settings.images_09e871"), \.enable_images)
                }
                .toggleStyle(.checkbox)
                CommaListField(title: model.tr("settings.also_include_extensions_80d7e2"), prompt: "swift, json",
                               values: session.contentFilter.allow_extensions) { values in
                    session.updateContentFilter { $0.allow_extensions = values.map(Self.extensionToken) }
                }
                CommaListField(title: model.tr("settings.exclude_extensions_9c504b"), prompt: "log, csv",
                               values: session.contentFilter.deny_extensions) { values in
                    session.updateContentFilter { $0.deny_extensions = values.map(Self.extensionToken) }
                }
                CommaListField(title: model.tr("settings.exclude_folders_6969a9"), prompt: "/Users/me/Archive",
                               values: session.contentFilter.deny_folders) { values in
                    session.updateContentFilter { $0.deny_folders = values }
                }
            }
        }
        .padding(.top, 6)
        .font(.system(size: 12.5))
    }

    @ViewBuilder private var advancedFilenameExclusions: some View {
        LumenSettingsWell(padding: 12) {
            VStack(alignment: .leading, spacing: 10) {
                CommaListField(
                    title: model.tr("settings.mac.exclude_extensions_label"),
                    prompt: "meta, byte, tmp",
                    values: session.filenameFilter.deny_extensions
                ) { values in
                    session.updateFilenameFilter { $0.deny_extensions = values.map(Self.extensionToken).filter { !$0.isEmpty } }
                }
                CommaListField(
                    title: model.tr("settings.mac.exclude_folders_label"),
                    prompt: "generated-cache, Temp",
                    values: session.filenameFilter.deny_folders
                ) { values in
                    session.updateFilenameFilter {
                        $0.deny_folders = values.map { Self.folderNameToken($0) }.filter { !$0.isEmpty }
                    }
                }
                note(model.tr("index.advanced_filename_exclusions_desc"))
            }
        }
        .padding(.top, 6)
        .font(.system(size: 12.5))
    }

    private static func extensionToken(_ value: String) -> String {
        var token = value.lowercased()
        while token.hasPrefix(".") || token.hasPrefix("*") { token.removeFirst() }
        return token
    }

    private static func folderNameToken(_ value: String) -> String {
        var token = value.trimmingCharacters(in: .whitespacesAndNewlines)
        while token.hasSuffix("/") || token.hasSuffix("\\") { token.removeLast() }
        return token.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func filterToggle(_ title: String, _ key: WritableKeyPath<ContentFilter, Bool>) -> some View {
        Toggle(title, isOn: Binding(
            get: { session.contentFilter[keyPath: key] },
            set: { value in session.updateContentFilter { $0[keyPath: key] = value } }
        ))
    }

    private var contentActive: Bool {
        indexStatus.contentRunning
            || (indexStatus.contentCoverage?.pending ?? 0) > 0 && !indexStatus.contentPaused && !indexStatus.contentFailed
    }

    private var embeddingActive: Bool {
        [.verifying, .running, .pausing].contains(indexStatus.embeddingState)
    }

    private var contentResumable: Bool {
        (indexStatus.contentCoverage?.pending ?? 0) > 0 && (indexStatus.contentPaused || indexStatus.contentFailed)
    }

    private var embeddingResumable: Bool {
        indexStatus.gemmaCoverage?.pending == true && indexStatus.gemmaCoverage?.limited == false && model.canBuildEmbeddings
    }

    private var imagePending: Bool {
        indexStatus.imageCoverage?.pending == true && indexStatus.imageCoverage?.limited == false
    }

    private var imageResumable: Bool {
        images.projector != nil && session.contentFilter.enable_images && !(indexStatus.savedScope?.contentFolders ?? []).isEmpty
            && !images.loading && model.canSearch && !indexStatus.scopePending && indexStatus.indexWork == nil
    }

    /// One unified progress block and one Pause/Resume for content extraction, text embeddings, and image embeddings.
    @ViewBuilder private var contentProgress: some View {
        LumenSettingsWell(padding: 12) {
            VStack(alignment: .leading, spacing: 8) {
                if let coverage = indexStatus.contentCoverage, coverage.total > 0 {
                    let textPaused = indexStatus.contentPaused && coverage.pending > 0
                    let textLabel = textPaused
                        ? (indexStatus.contentRunning
                            ? model.tr("settings.mac.text_pausing_progress", ["checked": "\(coverage.checked)", "total": "\(coverage.total)"])
                            : model.tr("settings.mac.text_paused_progress", ["checked": "\(coverage.checked)", "total": "\(coverage.total)"]))
                        : model.tr("settings.mac.text_checked_progress", ["checked": "\(coverage.checked)", "total": "\(coverage.total)"])
                    ProgressView(value: Double(coverage.checked), total: Double(coverage.total)) {
                        Text(textLabel)
                            .font(.system(size: 12.5))
                            .foregroundStyle(textPaused ? SettingsTheme.textSecondary : SettingsTheme.textPrimary)
                    }
                    .tint(textPaused ? SettingsTheme.textTertiary : SettingsTheme.amber)
                }
                semanticIndexStatus
                    .font(.system(size: 12.5))
                if images.projector != nil || (indexStatus.imageCoverage?.vectors ?? 0) > 0 || images.building {
                    LauncherImageSettings(launcher: model, images: images)
                        .font(.system(size: 12.5))
                }
                if indexStatus.powerDeferred && (embeddingResumable || imagePending) {
                    if indexStatus.isPausedForBatteryOnly {
                        HStack(alignment: .center, spacing: 10) {
                            note(model.tr("settings.battery.paused_notice"))
                            Spacer(minLength: 8)
                            Button(model.tr("settings.battery.continue_button")) {
                                model.setAllowHeavyWorkOnBattery(true)
                            }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .accessibilityIdentifier("settings.battery.continue")
                        }
                    } else {
                        note(model.tr("settings.mac.low_power_paused"))
                    }
                } else if !indexStatus.powerDeferred && indexStatus.allowHeavyWorkOnBattery
                            && (embeddingActive || images.building || embeddingResumable || imagePending) {
                    note(model.tr("settings.battery.continuing_notice"))
                }
                if let notice = indexStatus.embeddingNotice {
                    NoticeView(model: model, notice: notice)
                }
                HStack(spacing: 10) {
                    if contentActive || embeddingActive || images.building {
                        Button(model.tr("settings.pause_indexing_071cac")) {
                            model.setContentPaused(true)
                            model.pauseEmbeddings(userInitiated: true)
                            if images.building {
                                images.stop()
                                model.setEmbeddingIndexingPaused(true)
                            }
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                        .disabled(indexStatus.embeddingState == .pausing)
                        .accessibilityIdentifier("settings.content.pause")
                    } else if contentResumable || embeddingResumable || (imageResumable && imagePending) {
                        Button(model.tr("settings.resume_indexing_83138d")) {
                            model.setEmbeddingIndexingPaused(false)
                            if contentResumable { model.setContentPaused(false) }
                            if embeddingResumable {
                                model.buildEmbeddings()
                            } else if model.embeddingState != .running && imageResumable && imagePending {
                                images.clearFailure()
                                images.build(existingVectors: indexStatus.imageCoverage?.vectors)
                            }
                        }
                        .buttonStyle(LumenPrimaryButtonStyle())
                        .accessibilityIdentifier("settings.content.resume")
                    } else if imageResumable {
                        Button(model.tr("settings.build_or_refresh_image_index_1b0e18")) {
                            images.build(existingVectors: indexStatus.imageCoverage?.vectors)
                        }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .accessibilityIdentifier("settings.content.images")
                    }
                    if indexStatus.embeddingState == .pausing {
                        note(model.tr("settings.indexing_will_pause_after_the_90bba9"))
                    }
                }
            }
        }
    }

    private func folderRows(_ group: ScopeFolders, empty: String, constrainedEmpty: String? = nil) -> some View {
        let title = group.title(model)
        let paths = Array(Set(session.scope[keyPath: group.paths])).sorted()
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title)
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(SettingsTheme.textPrimary)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button {
                    chooseDirectories(group)
                } label: {
                    Label(model.tr("settings.add_folder_44376f"), systemImage: "plus")
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .accessibilityLabel(model.tr("settings.mac.add_folder_to", ["title": "\(title)"]))
                .accessibilityIdentifier(group == .content ? "settings.content.add" : "settings.scope.add")
            }

            LumenSettingsWell(padding: 10) {
                if paths.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "folder")
                            .foregroundStyle(SettingsTheme.textTertiary)
                            .accessibilityHidden(true)
                        Text(!session.scope.roots.isEmpty ? constrainedEmpty ?? empty : empty)
                            .font(.system(size: 12))
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.vertical, 2)
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(paths.enumerated()), id: \.element) { index, path in
                            if index > 0 { LumenSettingsHairline() }
                            HStack(spacing: 8) {
                                pathLabel(path)
                                Button {
                                    session.remove(path, from: group)
                                } label: {
                                    Image(systemName: "minus.circle")
                                        .foregroundStyle(SettingsTheme.textTertiary)
                                }
                                .buttonStyle(.borderless)
                                .help(model.tr("settings.remove_folder_bd32bc"))
                                .accessibilityLabel(model.tr("settings.mac.remove_folder_path", ["path": "\(path)"]))
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }
            }
        }
    }

    private func pathLabel(_ path: String) -> some View {
        Label {
            Text(path)
                .lineLimit(1)
                .truncationMode(.middle)
        } icon: {
            Image(systemName: "folder")
                .foregroundStyle(SettingsTheme.amber)
        }
        .font(.system(size: 12.5))
        .foregroundStyle(SettingsTheme.textPrimary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .help(path)
    }

    private var applyBar: some View {
        HStack(spacing: 12) {
            if session.hasChanges {
                LumenStatusPill(text: model.tr("settings.unapplied_changes_2dd385"), color: SettingsTheme.amber)
                Button(model.tr("settings.revert_272607")) { session.discard() }
                    .buttonStyle(LumenSecondaryButtonStyle())
            } else if model.isIndexing {
                note(model.activityTitle)
            } else if !session.canEditScope && indexStatus.indexPhase == .ready {
                note(model.tr("settings.the_saved_scope_for_this_ac95c1"))
            }
            Spacer()
            Button(indexStatus.indexPhase == .needsIndex ? model.tr("settings.build_index_eb65b9")
                   : model.tr("settings.apply_and_update_index_9ab2b5")) { session.apply() }
                .buttonStyle(LumenPrimaryButtonStyle())
                .disabled(!session.canApply)
                .accessibilityIdentifier("settings.index.apply")
        }
        .padding(.horizontal, 28)
        .padding(.vertical, 13)
        .background(SettingsTheme.cardBackground)
        .overlay(alignment: .top) { LumenSettingsHairline() }
    }

    // MARK: - AI & Models (.translation)

    @ViewBuilder private var aiAndModels: some View {
        let prepareUninstall: @MainActor (Bool, Bool) async -> Void = { removeText, removeImage in
            if removeImage {
                await images.stopAndWait()
            }
            await model.stopBuiltInGemmaForUninstall(includeText: removeText, includeImage: removeImage)
        }
        let handleUninstalled: (GemmaUninstallResult) -> Void = { result in
            if result.removedImage || result.removedText {
                images.handleProjectorUninstalled()
            }
            model.handleBuiltInGemmaUninstalled(removedText: result.removedText, removedImage: result.removedImage)
        }
        TextEmbeddingEngineCard(
            model: model,
            assets: gemmaAssets,
            showAdvanced: $localEmbeddingAdvancedExpanded,
            onGemmaInstalled: { _ in
                model.verifyLocalModel()
                images.adoptInstalledProjector()
                model.refreshCoverageAfterImageBuild()
            },
            onPrepareGemmaUninstall: prepareUninstall,
            onGemmaUninstalled: handleUninstalled
        )
        .settingsSearchAnchor("settings-sec-local-ai", highlighted: highlightedAnchorID)

        imageModelCard(prepareUninstall: prepareUninstall, handleUninstalled: handleUninstalled)

        LumenSettingsCard(title: model.tr("settings.translation_q_a_providers_02c8d4"), icon: "character.bubble", helpID: "help.ai_providers") {
            TranslationSettingsView(model: translation, chinese: model.zh)
        }
        .settingsSearchAnchor("settings-sec-ai-providers", highlighted: highlightedAnchorID)
        .onChange(of: model.allowLanHttp) { _, _ in
            translation.syncAllowLanHttp()
        }
    }

    private func imageModelCard(
        prepareUninstall: @escaping @MainActor (Bool, Bool) async -> Void,
        handleUninstalled: @escaping (GemmaUninstallResult) -> Void
    ) -> some View {
        let assets = gemmaAssets
        let vectors = indexStatus.imageCoverage?.enabled == true
            ? (indexStatus.imageCoverage?.vectors ?? 0)
            : (images.scope?.vectors ?? indexStatus.imageCoverage?.vectors ?? 0)
        let ready = images.projector != nil && assets.textInstalled
        let installedInDefaultHome = assets.imageInstalled && assets.textInstalled
        return LumenSettingsCard(
            title: model.tr("settings.image_search_model_4ec3ce"),
            icon: "photo.on.rectangle.angled",
            trailing: {
                if images.building {
                    LumenStatusPill(text: images.progressPillText(reportedVectors: vectors, chinese: model.zh),
                                    color: SettingsTheme.amber)
                } else if ready {
                    LumenStatusPill(text: model.tr("settings.ready_20c7c5"), color: SettingsTheme.green)
                } else if installedInDefaultHome {
                    LumenStatusPill(text: model.tr("gemma.installed_badge"), color: SettingsTheme.green)
                } else if images.projector != nil {
                    LumenStatusPill(text: model.tr("settings.needs_base_model_1dec7b"), color: SettingsTheme.amber)
                } else {
                    LumenStatusPill(text: model.tr("settings.not_installed_5cc41c"), color: SettingsTheme.textTertiary)
                }
            }
        ) {
            GemmaAssetSettings(
                launcher: model,
                assets: gemmaAssets,
                scope: .imageOnly,
                showAdvancedDisclosure: false,
                installed: { _ in
                    model.verifyLocalModel()
                    images.adoptInstalledProjector()
                    model.refreshCoverageAfterImageBuild()
                },
                prepareUninstall: prepareUninstall,
                uninstalled: handleUninstalled
            )

            LumenSettingsWell(padding: 10) {
                let liveVectors = images.liveVectors(reported: vectors)
                LumenSettingsRow(
                    label: model.tr("settings.indexed_images_08b7b6"),
                    value: images.building
                        ? images.progressDescription(reportedVectors: vectors, chinese: model.zh)
                        : model.tr("settings.mac.images_count", ["count": "\(vectors.formatted())"]),
                    statusColor: liveVectors > 0 ? SettingsTheme.green : SettingsTheme.textSecondary
                )
            }

            DisclosureGroup(model.tr("gemma.advanced_short")) {
                VStack(alignment: .leading, spacing: 10) {
                    GemmaAdvancedControls(
                        launcher: model,
                        assets: GemmaAssetManager.shared,
                        scope: .imageOnly
                    ) { _ in
                        model.verifyLocalModel()
                        images.adoptInstalledProjector()
                        model.refreshCoverageAfterImageBuild()
                    }
                    LumenSettingsHairline()
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.tr("settings.custom_image_projector_gguf_adefc9"))
                                .font(.system(size: 12.5, weight: .medium))
                                .foregroundStyle(SettingsTheme.textPrimary)
                            Text(images.projector?.lastPathComponent ?? model.tr("settings.default_built_in_mmproj_0713ac"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(SettingsTheme.textTertiary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        Spacer(minLength: 8)
                        Button(model.tr("settings.choose_c3b69e"), action: chooseImageProjector)
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .disabled(images.building)
                    }
                }
                .padding(.top, 8)
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(SettingsTheme.textSecondary)

            if images.failed {
                Text(model.tr("semantic.image_indexing_failed_check_the_9e7457"))
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.red)
            }

            note(model.tr("settings.image_search_is_always_powered_944567"))
        }
    }

    // MARK: - Scripts & Shortcuts

    @ViewBuilder private var scriptsAndShortcuts: some View {
        LumenSettingsCard(title: model.tr("settings.local_scripts_804eea"), icon: "terminal", helpID: "help.scripts") {
            LumenSettingsWell(padding: 12) {
                Toggle(model.tr("settings.enable_local_scripts_edfc04"), isOn: Binding(
                    get: { scriptCatalog.scriptsEnabled }, set: { scriptCatalog.setScriptsEnabled($0) }
                ))
                .disabled(scriptCatalog.folder == nil)
                .accessibilityIdentifier("settings.scripts.enabled")

                if let folder = scriptCatalog.folder {
                    LumenSettingsHairline()
                    LumenSettingsRow(
                        label: model.tr("settings.scripts_folder_56ee96"),
                        value: (folder as NSString).abbreviatingWithTildeInPath
                    )
                }
            }

            HStack(spacing: 8) {
                Button(model.tr("settings.choose_folder_0973f1"), action: chooseScriptsFolder)
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .accessibilityIdentifier("settings.scripts.choose")
                if scriptCatalog.folder == nil {
                    Button(model.tr("settings.create_default_folder_enable_a86eda"), action: scriptCatalog.createAndEnable)
                        .buttonStyle(LumenPrimaryButtonStyle())
                        .disabled(scriptCatalog.scriptLoading)
                }
                Button(model.tr("settings.reload_scripts_808463"), action: scriptCatalog.reloadScripts)
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(!scriptCatalog.scriptsEnabled || scriptCatalog.scriptLoading)
            }

            if scriptCatalog.scriptLoading { note(model.tr("settings.loading_scripts_1c9fed")) }
            else if scriptCatalog.scriptFailed {
                Text(model.tr("settings.could_not_read_the_folder_5b8cba"))
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.red)
            } else {
                note(model.tr("settings.mac.scripts_available", ["count": "\(scriptCatalog.scripts.count)"]))
            }

            note(model.tr("settings.only_executables_directly_inside_the_314b2d"))
        }
        .settingsSearchAnchor("settings-sec-scripts", highlighted: highlightedAnchorID)

        LumenSettingsCard(title: model.tr("settings.apple_shortcuts_cca773"), icon: "square.stack.3d.up") {
            LumenSettingsWell(padding: 12) {
                Toggle(model.tr("settings.enable_apple_shortcuts_2d9fa1"), isOn: Binding(
                    get: { scriptCatalog.shortcutsEnabled }, set: { scriptCatalog.setShortcutsEnabled($0) }
                ))
                .accessibilityIdentifier("settings.apple-shortcuts.enabled")
            }

            HStack(spacing: 10) {
                Button(model.tr("settings.refresh_shortcuts_e839df"), action: scriptCatalog.refreshShortcuts)
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(!scriptCatalog.shortcutsEnabled || scriptCatalog.shortcutLoading)
                if scriptCatalog.shortcutLoading { note(model.tr("settings.loading_shortcuts_91651a")) }
                else if scriptCatalog.shortcutFailed {
                    Text(model.tr("settings.could_not_list_shortcuts_84f5ef"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.red)
                } else {
                    note(model.tr("settings.mac.shortcuts_available", ["count": "\(scriptCatalog.shortcuts.count)"]))
                }
            }
        }
    }

    // MARK: - Status & About (.advanced)

    @ViewBuilder private var statusAndAbout: some View {
        let health = Self.indexHealthStatus(model: model, indexStatus: indexStatus)
        LumenSettingsCard(
            title: model.tr("settings.index_health_counts_29956f"),
            icon: "waveform.path.ecg",
            trailing: {
                LumenStatusPill(text: health.badge, color: health.color)
            }
        ) {
            Text(health.summary)
                .font(.system(size: 12.5))
                .foregroundStyle(SettingsTheme.textPrimary)

            if let metrics = model.activityMetrics {
                if let progress = model.activeProgress, let fraction = progress.fraction {
                    ProgressView(metrics, value: fraction)
                        .tint(SettingsTheme.amber)
                } else {
                    Text(metrics)
                        .font(.system(size: 12).monospacedDigit())
                        .foregroundStyle(SettingsTheme.textSecondary)
                }
            } else if model.isIndexing {
                ProgressView().controlSize(.small)
            }

            if let notice = indexStatus.watchNotice {
                NoticeView(model: model, notice: notice)
            }

            if indexStatus.watchState == .failed, !model.scopePending, model.indexWork == nil {
                HStack {
                    Button(model.tr("settings.restart_watching_9c5736")) {
                        model.restartWatcher()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    Spacer(minLength: 0)
                }
            }

            if let report = indexStatus.indexReport {
                let columns = [
                    GridItem(.flexible(), spacing: 10),
                    GridItem(.flexible(), spacing: 10),
                ]
                LazyVGrid(columns: columns, spacing: 10) {
                    LumenSettingsMetricTile(
                        label: model.tr("settings.indexed_items_00d6b4"),
                        value: report.items.formatted(),
                        subtitle: model.tr("settings.names_paths_4b6709"),
                        accent: SettingsTheme.green
                    )
                    LumenSettingsMetricTile(
                        label: model.tr("settings.indexed_documents_3927ee"),
                        value: (report.documents ?? 0).formatted(),
                        subtitle: "PDF · Office · Text",
                        accent: SettingsTheme.amber
                    )
                    LumenSettingsMetricTile(
                        label: model.tr("settings.semantic_chunks_909825"),
                        value: (indexStatus.gemmaCoverage?.embedded_chunks ?? 0).formatted(),
                        subtitle: activeSemanticTileSubtitle,
                        accent: SettingsTheme.amber
                    )
                    LumenSettingsMetricTile(
                        label: model.tr("settings.online_only_files_b89c11"),
                        value: (report.placeholders ?? 0).formatted(),
                        subtitle: model.tr("settings.mac.images_status_count", ["count": "\((indexStatus.imageCoverage?.vectors ?? 0).formatted())"]),
                        accent: SettingsTheme.textTertiary
                    )
                }

                let warnings = [
                    (model.tr("settings.inaccessible_entries_f488ee"), report.entries_unreadable ?? 0),
                    (model.tr("settings.unavailable_items_dda283"), report.unverified ?? 0),
                    (model.tr("settings.documents_without_readable_text_61b62a"), report.documents_not_read ?? 0),
                ].filter { $0.1 > 0 }
                if !warnings.isEmpty {
                    LumenSettingsWell(padding: 10) {
                        ForEach(Array(warnings.enumerated()), id: \.offset) { index, item in
                            if index > 0 { LumenSettingsHairline() }
                            LumenSettingsRow(label: item.0, value: item.1.formatted(), statusColor: SettingsTheme.amber)
                        }
                    }
                }
                fullDiskAccessGuidance
            } else {
                LumenSettingsWell(padding: 10) {
                    Text(indexStatus.indexPhase == .checking ? model.activityTitle
                         : model.tr("settings.index_counts_are_unavailable_11dd12"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.textSecondary)
                }
            }
        }

        about
    }

    private var activeSemanticTileSubtitle: String {
        let cfg = model.textEmbeddingBackend
        if cfg.mode == .localOpenAI {
            return cfg.trimmedModel.isEmpty ? model.tr("settings.local_server_e1aa85") : cfg.trimmedModel
        }
        return indexStatus.gemmaCoverage?.documents_enabled == true ? "EmbeddingGemma 2" : model.tr("settings.documents_off_7af4b2")
    }

    private var diagnosticsContent: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.tr("settings.file_diagnostics_ae91b3"))
                        .font(.system(size: 12.5, weight: .semibold))
                        .foregroundStyle(SettingsTheme.textPrimary)
                    note(model.tr("settings.check_the_name_text_and_b571af"))
                }
                Spacer(minLength: 12)
                Button(model.tr("settings.choose_file_ac260c"), action: chooseDiagnosticFile)
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(indexStatus.scopePending)
                    .accessibilityIdentifier("settings.diagnostics.choose")
            }
            switch indexStatus.fileDiagnosis {
            case .idle:
                EmptyView()
            case .checking(let name):
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(name)
                        .font(.system(size: 12.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .lineLimit(1)
                }
            case .failed(let name):
                LumenSettingsWell(padding: 10) {
                    Text(name).font(.system(size: 12.5, weight: .medium)).lineLimit(1).truncationMode(.middle)
                    Text(model.tr("settings.could_not_read_diagnostics_for_8111bb"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.red)
                }
            case .result(let name, let result):
                LumenSettingsWell(padding: 12) {
                    HStack {
                        Text(name)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(SettingsTheme.textPrimary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer()
                        Button(model.tr("settings.clear_719ea3")) { model.clearFileDiagnosis() }
                            .buttonStyle(.borderless)
                            .font(.system(size: 12))
                            .foregroundStyle(SettingsTheme.textSecondary)
                    }
                    LumenSettingsHairline()
                    LumenSettingsRow(label: model.tr("quicklinks.name_label"), value: diagnosisText(result.name),
                                     statusColor: diagnosisColor(result.name))
                    LumenSettingsRow(label: model.tr("settings.document_text_3d6da0"), value: diagnosisText(result.text),
                                     statusColor: diagnosisColor(result.text))
                    LumenSettingsRow(label: model.tr("settings.semantic_2b3a5e"), value: diagnosisText(result.semantic),
                                     statusColor: diagnosisColor(result.semantic))
                }
            }
            LumenSettingsHairline()
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .center, spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(model.tr("maintenance.export_redacted_title"))
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(SettingsTheme.textPrimary)
                        note(model.tr("settings.mac.diagnostics_save_desc"))
                    }
                    Spacer(minLength: 12)
                    Button(model.tr("maintenance.export_logs_btn")) {
                        if let feedback = exportDiagnostics() {
                            diagnosticsExportIsError = feedback.hasPrefix("error:")
                            diagnosticsExportMessage = feedback.hasPrefix("error:")
                                ? String(feedback.dropFirst("error:".count))
                                : feedback
                        }
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .accessibilityIdentifier("settings.diagnostics.export")
                }
                if let msg = diagnosticsExportMessage {
                    Text(msg)
                        .font(.system(size: 11.5))
                        .foregroundStyle(diagnosticsExportIsError ? SettingsTheme.red : SettingsTheme.green)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder private var about: some View {
        LumenSettingsCard(title: model.tr("settings.about_lumen_e4e9ca"), icon: "sparkles") {
            HStack(spacing: 14) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 56, height: 56)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .shadow(color: .black.opacity(0.16), radius: 3, y: 1.5)
                VStack(alignment: .leading, spacing: 4) {
                    Text(Self.aboutDisplayTitle())
                        .font(.system(size: 17, weight: .bold))
                        .foregroundStyle(SettingsTheme.textPrimary)
                    Text(model.tr("settings.mac.version_label", ["version": "\(version)"]))
                        .font(.system(size: 12.5).monospacedDigit())
                        .foregroundStyle(SettingsTheme.textSecondary)
                    LumenStatusPill(text: model.activityTitle, color: aboutStatusColor)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 2)

            LumenSettingsHairline()

            LumenSettingsWell(padding: 12) {
                LumenSettingsRow(label: model.tr("settings.platform_123a7f"), value: "macOS 14+")
                LumenSettingsHairline()
                LumenSettingsRow(label: model.tr("settings.license_322960"), value: "MIT")
            }

            if let updates {
                LumenSettingsHairline()
                LauncherUpdateControls(updates: updates, model: model)
                    .settingsSearchAnchor("settings-sec-updates", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)
            } else {
                Color.clear
                    .frame(height: 0)
                    .settingsSearchAnchor("settings-sec-updates", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)
            }

            LumenSettingsHairline()

            DisclosureGroup(isExpanded: $advancedMaintenanceExpanded) {
                VStack(alignment: .leading, spacing: 12) {
                    diagnosticsContent
                    LumenSettingsHairline()
                    VStack(alignment: .leading, spacing: 8) {
                        note(model.tr("settings.rescan_the_currently_saved_scope_e11e70"))
                        Button(model.tr("settings.rebuild_index_6b437e")) { confirmRebuild = true }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .disabled(!session.canRebuild)
                            .confirmationDialog(model.tr("settings.rebuild_the_index_using_the_b5f928"),
                                                isPresented: $confirmRebuild, titleVisibility: .visible) {
                                Button(model.tr("settings.rebuild_f45bef")) { model.rebuildSavedIndex() }
                                Button(model.tr("common.cancel"), role: .cancel) {}
                            }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 8)
            } label: {
                HStack(spacing: 6) {
                    Text(model.tr("settings.advanced_maintenance_cc5656"))
                    SettingsHelpButton(helpID: "help.diagnostics")
                }
            }
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(SettingsTheme.textSecondary)
            .settingsSearchAnchor("settings-sec-diagnostics", highlighted: highlightedAnchorID, cornerRadius: LumenTheme.cornerMD)
            .onChange(of: indexStatus.fileDiagnosis) { _, next in
                if case .idle = next { return }
                advancedMaintenanceExpanded = true
            }

            LumenSettingsHairline()

            aboutColophon
        }
    }

    static func aboutColophonText(chinese: Bool) -> String {
        chinese ? "用爱和 Gemini 打造" : "Built with love and Gemini"
    }

    private var aboutColophon: some View {
        HStack {
            Spacer(minLength: 0)
            HStack(spacing: 6) {
                Image(systemName: "heart.fill")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(Color(red: 0.86, green: 0.33, blue: 0.40))
                HStack(spacing: 3.5) {
                    if model.zh {
                        Text("用爱和")
                            .foregroundStyle(SettingsTheme.textSecondary)
                        Text("Gemini")
                            .fontWeight(.semibold)
                            .foregroundStyle(SettingsTheme.amber)
                        Text("打造")
                            .foregroundStyle(SettingsTheme.textSecondary)
                    } else {
                        Text("Built with love and")
                            .foregroundStyle(SettingsTheme.textSecondary)
                        Text("Gemini")
                            .fontWeight(.semibold)
                            .foregroundStyle(SettingsTheme.amber)
                    }
                }
                Image(systemName: "sparkles")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(SettingsTheme.amber.opacity(0.85))
            }
            .font(.system(size: 11.5, weight: .medium))
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(
                Capsule(style: .continuous)
                    .fill(
                        LinearGradient(
                            colors: [
                                Color(red: 0.86, green: 0.33, blue: 0.40).opacity(0.08),
                                SettingsTheme.amber.opacity(0.09),
                            ],
                            startPoint: .leading,
                            endPoint: .trailing
                        )
                    )
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(SettingsTheme.wellBorder, lineWidth: 1)
            )
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Self.aboutColophonText(chinese: model.zh))
            .accessibilityIdentifier("settings.about.colophon")
            Spacer(minLength: 0)
        }
        .padding(.top, 2)
    }

    // MARK: - Helpers

    private func diagnosisColor(_ reason: String) -> Color {
        switch reason {
        case "indexed": return SettingsTheme.green
        case "stale", "unverified", "pending_gemma": return SettingsTheme.amber
        case "index_unavailable", "unreadable", "missing", "gemma_limited": return SettingsTheme.red
        default: return SettingsTheme.textSecondary
        }
    }

    private func diagnosisText(_ reason: String) -> String {
        switch reason {
        case "indexed": return model.tr("settings.indexed_ec8be4")
        case "not_indexed": return model.tr("settings.not_yet_indexed_3072a1")
        case "stale": return model.tr("settings.file_changed_waiting_for_an_b7540f")
        case "unverified": return model.tr("settings.awaiting_access_verification_fb5e45")
        case "index_unavailable": return model.tr("settings.index_unavailable_54449a")
        case "scope_unknown": return model.tr("settings.saved_scope_unavailable_69cefe")
        case "excluded": return model.tr("settings.excluded_by_scope_or_privacy_964b2d")
        case "outside_scope": return model.tr("settings.outside_the_index_scope_70e0d6")
        case "missing": return model.tr("settings.file_missing_5db538")
        case "unreadable": return model.tr("settings.file_is_inaccessible_a41657")
        case "symlink": return model.tr("settings.symbolic_link_8f0852")
        case "not_file": return model.tr("settings.not_a_regular_file_e91295")
        case "cloud_ancestor": return model.tr("settings.the_containing_cloud_folder_is_c77087")
        case "cloud_name_only": return model.tr("settings.online_only_indexed_by_name_a76fcb")
        case "outside_content_scope": return model.tr("settings.outside_the_selected_document_folders_83e338")
        case "text_disabled": return model.tr("settings.document_indexing_is_off_26756c")
        case "unsupported": return model.tr("settings.unsupported_file_type_5606cd")
        case "pdf_helper_unconfigured": return model.tr("settings.pdf_text_extraction_is_unavailable_6034cf")
        case "pending_gemma": return model.tr("settings.awaiting_semantic_indexing_950210")
        case "gemma_limited": return model.tr("settings.semantic_index_storage_limit_reached_dd794f")
        case "gemma_skipped": return model.tr("settings.skipped_during_semantic_indexing_dccecf")
        default: return model.tr("settings.unknown_bc7819")
        }
    }

    private var version: String {
        let bundle = Bundle.main
        let version = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—"
        guard let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String else { return version }
        return "\(version) (\(build))"
    }

    private func wellKicker(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 11.5, weight: .semibold))
            .foregroundStyle(LumenTheme.textSecondary)
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 12))
            .foregroundStyle(SettingsTheme.textSecondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    static func indexHealthStatus(model: Launcher, indexStatus: IndexStatusState) -> (badge: String, color: Color, summary: String) {
        if !model.fileIndexingEnabled {
            return (
                model.tr("status.file_indexing_off"),
                SettingsTheme.textTertiary,
                model.tr("settings.file_indexing.off_banner")
            )
        }
        if model.isIndexing {
            return (model.tr("settings.indexing_995186"), SettingsTheme.amber, model.activityTitle)
        }
        if (indexStatus.watchState == .starting || indexStatus.watchState == .running) && indexStatus.watchProgress != nil {
            return (model.tr("settings.syncing_4ae6fa"), SettingsTheme.amber, model.activityTitle)
        }
        switch indexStatus.watchState {
        case .running:
            return (model.tr("settings.watching_96d9e0"), SettingsTheme.green,
                    model.tr("settings.lumen_is_watching_for_file_3e1c9c"))
        case .paused:
            return (model.tr("settings.paused_c7dfb6"), SettingsTheme.amber,
                    model.tr("settings.file_watching_resumes_after_the_8ad502"))
        case .failed:
            return (model.tr("settings.stopped_51e911"), SettingsTheme.amber,
                    model.tr("settings.file_watching_is_stopped_a10e87"))
        case .starting:
            return (model.tr("settings.checking_97876b"), SettingsTheme.textTertiary,
                    model.tr("settings.checking_the_saved_index_and_79002d"))
        case .checking:
            return (model.tr("settings.checking_97876b"), SettingsTheme.textTertiary,
                    model.tr("settings.checking_file_watching_support_946908"))
        case .needsSetup:
            return (model.tr("settings.setup_needed_42d6f9"), SettingsTheme.textTertiary,
                    model.tr("settings.apply_a_scope_in_index_45ea2d"))
        case .unavailable:
            return (model.tr("settings.manual_4e836f"), SettingsTheme.textTertiary,
                    model.tr("settings.use_manual_index_updates_in_2ee486"))
        }
    }

    private var aboutStatusColor: Color {
        if !model.fileIndexingEnabled { return SettingsTheme.textTertiary }
        if indexStatus.watchState == .failed { return SettingsTheme.amber }
        if indexStatus.watchState == .running || model.canSearch { return SettingsTheme.green }
        return SettingsTheme.textTertiary
    }

    @ViewBuilder private var semanticIndexStatus: some View {
        if let coverage = indexStatus.gemmaCoverage {
            let count = coverage.embedded_chunks.formatted()
            let limit = coverage.chunk_limit.formatted()
            let partial = coverage.documents_enabled && !coverage.complete && !coverage.limited && coverage.pending
            let semanticPaused = (indexStatus.embeddingState == .paused || indexStatus.embeddingPaused || model.isEmbeddingIndexingPaused) && !embeddingActive
            if !coverage.documents_enabled {
                Text(model.tr("settings.enable_document_indexing_to_build_92253e"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.limited && coverage.hasResults {
                Text(model.tr("settings.mac.semantic_limit_reached", ["limit": "\(limit)", "count": "\(count)"]))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.limited {
                Text(model.tr("settings.the_semantic_index_reached_its_520968"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.complete {
                Text(model.tr("settings.mac.semantic_ready_chunks", ["count": "\(count)"]))
                    .foregroundStyle(SettingsTheme.green)
            } else if partial && [.verifying, .running, .pausing].contains(indexStatus.embeddingState) {
                let label = indexStatus.embeddingState == .pausing
                    ? model.tr("settings.mac.semantic_pausing", ["count": "\(count)", "limit": "\(limit)"])
                    : model.tr("settings.mac.semantic_indexing", ["count": "\(count)", "limit": "\(limit)"])
                if coverage.chunk_limit > 0 {
                    ProgressView(value: Double(min(coverage.embedded_chunks, coverage.chunk_limit)),
                                 total: Double(coverage.chunk_limit)) {
                        Text(label).font(.system(size: 12.5))
                    }
                    .tint(SettingsTheme.amber)
                } else {
                    ProgressView { Text(label).font(.system(size: 12.5)) }
                }
            } else if partial && semanticPaused {
                Text(coverage.hasResults
                     ? model.tr("settings.mac.semantic_paused", ["count": "\(count)", "limit": "\(limit)"])
                     : model.tr("settings.semantic_vectors_paused_602486"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.hasResults {
                Text(model.tr("settings.mac.semantic_partial", ["count": "\(count)", "limit": "\(limit)"]))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if indexStatus.indexWork == .embeddings || indexStatus.embeddingState == .verifying {
                Text(model.tr("settings.preparing_the_semantic_index_fae87c"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.pending {
                Text(model.tr("settings.documents_are_ready_for_local_9a99a5"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else if coverage.skipped_chunks > 0 {
                let skipped = coverage.skipped_chunks.formatted()
                Text(model.tr("settings.mac.semantic_skipped", ["count": "\(skipped)"]))
                    .foregroundStyle(SettingsTheme.textSecondary)
            } else {
                Text(model.tr("settings.there_is_no_document_text_828617"))
                    .foregroundStyle(SettingsTheme.textSecondary)
            }
        }
    }
}

/// Comma-separated list editor that commits on Return or focus loss, so typing a comma never re-parses mid-edit.
private struct CommaListField: View {
    let title: String
    let prompt: String
    let values: [String]
    let commit: ([String]) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        LabeledContent(title) {
            TextField(title, text: $text, prompt: Text(prompt))
                .labelsHidden()
                .lumenWellField()
                .frame(maxWidth: 260)
                .focused($focused)
                .onSubmit(apply)
                .onChange(of: focused) { _, now in if !now { apply() } }
        }
        .onAppear { text = values.joined(separator: ", ") }
        .onChange(of: values) { _, now in if !focused { text = now.joined(separator: ", ") } }
    }

    private func apply() {
        let parsed = text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        var seen = Set<String>()
        let unique = parsed.filter { seen.insert($0).inserted }
        if unique != values { commit(unique) }
    }
}

private struct LauncherUpdateControls: View {
    @ObservedObject var updates: UpdateSettings
    let model: Launcher

    private static let checkDateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .short
        formatter.timeStyle = .short
        return formatter
    }()

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Toggle(model.tr("settings.automatically_check_for_updates_every_27e43a"),
                   isOn: $updates.autoCheckUpdates)
                .toggleStyle(.switch)
                .accessibilityIdentifier("settings.updates.autoCheck")
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(model.tr("settings.update_channel_6fabb4"))
                        .font(.system(size: 13))
                        .foregroundStyle(SettingsTheme.textPrimary)
                    SettingsHelpButton(helpID: "help.updates")
                    Spacer(minLength: 8)
                    Picker(model.tr("settings.update_channel_6fabb4"), selection: $updates.updateChannel) {
                        Text(model.tr("settings.stable_only_31fd27")).tag(UpdateChannel.stable)
                        Text(model.tr("settings.include_pre_releases_rc_beta_072438")).tag(UpdateChannel.prerelease)
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .fixedSize()
                    .accessibilityIdentifier("settings.updates.channel")
                    .disabled(updates.busy)
                }
                Text(model.tr("settings.stable_follows_ga_releases_pre_d38503"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let backup = updates.backup {
                Text(model.tr("settings.update_installed_relaunching_lumen_quit_c128db"))
                    .font(.system(size: 12.5))
                Text(model.tr("settings.mac.previous_backup", ["path": "\(backup.path)"]))
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .textSelection(.enabled)
            } else {
                HStack(spacing: 8) {
                    Button(model.tr("settings.check_for_updates_8604ff"), action: updates.check)
                        .buttonStyle(LumenSecondaryButtonStyle())
                        .accessibilityIdentifier("settings.updates.check")
                    if let release = updates.release {
                        if updates.canInstallInPlace {
                            Button(model.tr("settings.mac.install_relaunch", ["version": "\(release.version)"]),
                                   action: updates.installAndRelaunch)
                                .buttonStyle(LumenPrimaryButtonStyle())
                                .accessibilityIdentifier("settings.updates.install")
                        } else {
                            Button(model.tr("settings.mac.open_download", ["version": "\(release.version)"]),
                                   action: updates.openReleasePage)
                                .buttonStyle(LumenPrimaryButtonStyle())
                                .accessibilityIdentifier("settings.updates.download")
                        }
                    }
                    if updates.busy { ProgressView().controlSize(.small) }
                }
                .disabled(updates.busy)

                if let error = updates.error {
                    Text(model.tr("settings.mac.update_failed_detail", ["error": "\(error)"]))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.red)
                        .textSelection(.enabled)
                } else if let release = updates.release {
                    if !release.notes.isEmpty {
                        LumenSettingsWell(padding: 10) {
                            Text(release.notes)
                                .font(.system(size: 12))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .textSelection(.enabled)
                        }
                    }
                } else if updates.checked {
                    Text(model.tr("settings.lumen_is_up_to_date_164967"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.green)
                }

                if updates.isAdHocBuild {
                    Text(model.tr("settings.updates_replace_this_app_in_af01f2"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                if let lastCheck = updates.lastUpdateCheckAt {
                    Text(model.tr("settings.mac.last_checked", ["date": "\(Self.checkDateFormatter.string(from: lastCheck))"]))
                        .font(.system(size: 11))
                        .foregroundStyle(SettingsTheme.textTertiary)
                }
            }
        }
    }
}

struct ShortcutKeycaps: View {
    private let tokens: [String]
    private let accessibilityLabelText: String

    init(label: String) {
        self.accessibilityLabelText = label
        let modifiers: Set<Character> = ["⌃", "⌥", "⇧", "⌘"]
        var parts: [String] = []
        var remainder = Substring(label)
        while let first = remainder.first, modifiers.contains(first) {
            parts.append(String(first))
            remainder = remainder.dropFirst()
        }
        if !remainder.isEmpty {
            let key = String(remainder)
            parts.append(key == "␣" ? "Space" : key)
        }
        self.tokens = parts.isEmpty ? [label] : parts
    }

    init(tokens: [String], accessibilityLabel: String) {
        self.tokens = tokens
        self.accessibilityLabelText = accessibilityLabel
    }

    var body: some View {
        HStack(spacing: 4) {
            ForEach(Array(tokens.enumerated()), id: \.offset) { _, token in
                Text(token)
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.textPrimary)
                    .padding(.horizontal, 6.5)
                    .frame(minWidth: 23, minHeight: 22)
                    .background(SettingsTheme.cardBackground, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .strokeBorder(SettingsTheme.cardBorder, lineWidth: 0.9)
                    }
                    .shadow(color: .black.opacity(0.06), radius: 0.5, y: 1)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabelText)
    }
}

private struct SettingsValueStyle: LabeledContentStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            configuration.label
            Spacer(minLength: 8)
            configuration.content.multilineTextAlignment(.trailing)
        }
    }
}

private struct NoticeView: View {
    @ObservedObject var model: Launcher
    let notice: LauncherNotice

    var body: some View {
        LumenSettingsWell(padding: 10) {
            VStack(alignment: .leading, spacing: 4) {
                Label(model.title(for: notice), systemImage: "info.circle")
                    .foregroundStyle(SettingsTheme.amber)
                if !notice.detail.isEmpty {
                    DisclosureGroup(model.tr("settings.technical_details_764cb0")) {
                        Text(notice.detail)
                            .font(.caption.monospaced())
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .textSelection(.enabled)
                            .lineLimit(5)
                    }
                }
            }
            .font(.system(size: 12))
        }
    }
}

struct ShortcutControl: NSViewRepresentable {
    @ObservedObject var model: Launcher
    let record: (NSEvent) -> Void
    var onRecordingChanged: ((Bool) -> Void)? = nil

    func makeNSView(context: Context) -> HotKeyRecorder {
        let button = HotKeyRecorder(title: "", target: context.coordinator, action: #selector(Coordinator.begin(_:)))
        button.bezelStyle = .rounded
        return button
    }

    func updateNSView(_ button: HotKeyRecorder, context: Context) {
        let title = model.tr("settings.record_c52d7a")
        let prompt = model.tr("settings.press_shortcut_esc_cancels_9b0187")
        if !button.recording { button.title = title }
        button.toolTip = model.tr("settings.mac.press_shortcut_hint")
        button.stopRecording = { [weak button] in
            let wasRecording = button?.recording == true
            button?.recording = false
            button?.title = title
            if wasRecording { onRecordingChanged?(false) }
        }
        button.record = { [weak button] event in
            button?.stopRecording?()
            record(event)
        }
        context.coordinator.prompt = prompt
        context.coordinator.onRecordingChanged = onRecordingChanged
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    @MainActor final class Coordinator: NSObject {
        var prompt = ""
        var onRecordingChanged: ((Bool) -> Void)?
        @objc func begin(_ button: HotKeyRecorder) {
            if button.recording { button.stopRecording?(); return }
            guard button.window?.makeFirstResponder(button) == true else { return }
            button.recording = true
            button.title = prompt
            onRecordingChanged?(true)
        }
    }
}

@MainActor
private extension IndexWork {
    func label(_ model: Launcher) -> String {
        switch self {
        case .names: return model.tr("settings.indexing_names_and_pinyin_928152")
        case .documents: return model.tr("settings.indexing_document_text_19240c")
        case .embeddings: return model.tr("settings.preparing_local_semantic_embeddings_b5a46f")
        }
    }
}

@MainActor
extension HotKeyIssue {
    func title(_ model: Launcher) -> String {
        switch self {
        case .invalid: return model.tr("settings.combine_command_control_or_option_8f14c8")
        case .system: return model.tr("settings.macos_reserves_this_shortcut_choose_bd6c9b")
        case .app: return model.tr("settings.opens_lumen_settings_choose_a_190a43")
        case .panelConflict(let actionName):
            return model.tr("settings.mac.shortcut_used_by_rebind", ["action": "\(actionName)"])
        case .occupied: return model.tr("settings.this_shortcut_is_already_registered_2a3dda")
        case .registration(let status):
            return model.tr("settings.mac.shortcut_reg_status", ["status": "\(status)"])
        }
    }
}

@MainActor
private struct SystemPermissionsSettingsCard: View {
    @ObservedObject var model: Launcher
    @ObservedObject var windowManagement: WindowManagement
    @ObservedObject var indexStatus: IndexStatusState
    @Binding var detailsExpanded: Bool

    private var accessibilityGranted: Bool {
        windowManagement.isTrusted == true
    }

    private var fullDiskAccessGranted: Bool {
        windowManagement.isFullDiskAccessGranted == true
    }

    private var hasUnreadableIndexItems: Bool {
        (indexStatus.indexReport?.entries_unreadable ?? 0) > 0
            || (indexStatus.indexReport?.unverified ?? 0) > 0
    }

    private var needsPermissionAttention: Bool {
        !accessibilityGranted || hasUnreadableIndexItems
    }

    var body: some View {
        LumenSettingsCard(
            title: model.tr("settings.mac.system_permissions"),
            icon: "checkmark.shield",
            helpID: "help.permissions",
            trailing: {
                HStack(spacing: 8) {
                    LumenStatusPill(
                        text: accessibilityGranted
                            ? model.tr("settings.mac.core_ready")
                            : model.tr("settings.mac.accessibility_needed"),
                        color: accessibilityGranted ? SettingsTheme.green : SettingsTheme.amber
                    )
                    Button {
                        windowManagement.refreshPermissions()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .help(model.tr("settings.mac.refresh_permission_status"))
                    .accessibilityLabel(model.tr("settings.mac.refresh_system_permissions"))
                    .accessibilityIdentifier("settings.permissions.refresh")
                }
            }
        ) {
            DisclosureGroup(isExpanded: $detailsExpanded) {
                LumenSettingsWell(padding: 12) {
                    VStack(alignment: .leading, spacing: 12) {
                        // 1. Accessibility Permission
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(alignment: .center, spacing: 12) {
                                Image(systemName: accessibilityGranted ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                                    .font(.system(size: 16))
                                    .foregroundStyle(accessibilityGranted ? SettingsTheme.green : SettingsTheme.amber)
                                    .accessibilityHidden(true)

                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 6) {
                                        Text(model.tr("settings.mac.accessibility"))
                                            .font(.system(size: 13, weight: .semibold))
                                            .foregroundStyle(SettingsTheme.textPrimary)
                                        LumenStatusPill(
                                            text: accessibilityGranted
                                                ? model.tr("settings.mac.granted")
                                                : model.tr("settings.mac.not_granted"),
                                            color: accessibilityGranted ? SettingsTheme.green : SettingsTheme.amber
                                        )
                                    }
                                    Text(model.tr("settings.mac.accessibility_desc"))
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(SettingsTheme.textSecondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                }

                                Spacer(minLength: 8)

                                if accessibilityGranted {
                                    Button(model.tr("ui.system_settings_142fad")) {
                                        windowManagement.openAccessibilitySettings()
                                    }
                                    .buttonStyle(LumenSecondaryButtonStyle())
                                    .fixedSize()
                                    .accessibilityIdentifier("settings.permissions.accessibility.open")
                                } else {
                                    Button(model.tr("settings.mac.grant_access")) {
                                        windowManagement.requestAccessibilityAccess()
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .tint(SettingsTheme.amber)
                                    .fixedSize()
                                    .background(SettingsControlAnchor(identifier: "window-accessibility-settings"))
                                    .accessibilityIdentifier("window-accessibility-settings")
                                }
                            }

                            if !accessibilityGranted {
                                HStack(alignment: .top, spacing: 6) {
                                    Image(systemName: "info.circle")
                                        .font(.system(size: 11))
                                        .foregroundStyle(SettingsTheme.amber)
                                        .padding(.top, 1)
                                        .accessibilityHidden(true)
                                    Text(model.tr("settings.mac.readd_permission_hint"))
                                    .font(.system(size: 11))
                                    .foregroundStyle(SettingsTheme.textSecondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(SettingsTheme.amber.opacity(0.08), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                                        .strokeBorder(SettingsTheme.amber.opacity(0.24), lineWidth: 0.75)
                                )
                            }
                        }

                        LumenSettingsHairline()

                        // 2. Full Disk Access Permission (Optional)
                        HStack(alignment: .center, spacing: 12) {
                            Image(systemName: fullDiskAccessGranted ? "checkmark.circle.fill" : (hasUnreadableIndexItems ? "exclamationmark.circle.fill" : "lock.shield"))
                                .font(.system(size: 16))
                                .foregroundStyle(fullDiskAccessGranted ? SettingsTheme.green : (hasUnreadableIndexItems ? SettingsTheme.amber : SettingsTheme.textTertiary))
                                .accessibilityHidden(true)

                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(model.tr("settings.mac.full_disk_access"))
                                        .font(.system(size: 13, weight: .semibold))
                                        .foregroundStyle(SettingsTheme.textPrimary)
                                    LumenStatusPill(
                                        text: fullDiskAccessGranted
                                            ? model.tr("settings.mac.granted")
                                            : model.tr("settings.mac.optional_off"),
                                        color: fullDiskAccessGranted ? SettingsTheme.green : (hasUnreadableIndexItems ? SettingsTheme.amber : SettingsTheme.textSecondary)
                                    )
                                }
                                Text(model.tr("settings.mac.fda_optional_desc"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                            }

                            Spacer(minLength: 8)

                            Button(fullDiskAccessGranted
                                   ? model.tr("ui.system_settings_142fad")
                                   : model.tr("keybindings.action.open_settings")) {
                                windowManagement.openFullDiskAccessSettings()
                            }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .fixedSize()
                            .accessibilityIdentifier("settings.permissions.full-disk-access.open")
                        }
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("settings.permissions.full-disk-access")
                    }
                }
                .padding(.top, 8)
            } label: {
                Text(needsPermissionAttention
                     ? model.tr("settings.mac.permissions_action_recommended")
                     : model.tr("settings.mac.permission_details_a11y"))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(needsPermissionAttention ? SettingsTheme.amber : SettingsTheme.textSecondary)
            }
            .onAppear {
                if needsPermissionAttention {
                    detailsExpanded = true
                }
            }
            .onChange(of: needsPermissionAttention) { _, needs in
                if needs {
                    detailsExpanded = true
                }
            }
        }
    }
}

@MainActor
private struct SearchSourcesSettingsCard: View {
    @ObservedObject var model: Launcher
    @ObservedObject var bookmarkLibrary: BookmarkLibrary
    @ObservedObject var currencyStore: CurrencyRateStore
    @ObservedObject var personalDataStore: PersonalDataStore

    var body: some View {
        LumenSettingsCard(title: model.tr("settings.search_sources_currency_ffa79e"), icon: "sparkles.rectangle.stack") {
            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .center, spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.tr("settings.browser_bookmarks_40b82e"))
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(SettingsTheme.textPrimary)
                            Text(bookmarkSubtitle)
                                .font(.system(size: 11.5))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Toggle(model.tr("settings.browser_bookmarks_40b82e"), isOn: Binding(
                            get: { bookmarkLibrary.enabled },
                            set: { bookmarkLibrary.setEnabled($0) }
                        ))
                        .labelsHidden()
                        .accessibilityIdentifier("settings.bookmarks.enabled")
                    }

                    LumenSettingsHairline()

                    HStack(alignment: .center, spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.tr("settings.daily_cached_currency_rates_1386d3"))
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(SettingsTheme.textPrimary)
                            Text(currencySubtitle)
                                .font(.system(size: 11.5))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                            if let error = currencyStore.lastError, !error.isEmpty {
                                Text(model.tr("settings.mac.refresh_failed_detail", ["error": "\(error)"]))
                                    .font(.system(size: 11))
                                    .foregroundStyle(SettingsTheme.amber)
                                    .lineLimit(2)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer(minLength: 8)
                        HStack(spacing: 8) {
                            if currencyStore.refreshing {
                                ProgressView()
                                    .controlSize(.small)
                            }
                            Button(model.tr("ui.refresh_56e3ba")) {
                                Task { await currencyStore.refreshNow() }
                            }
                            .buttonStyle(LumenSecondaryButtonStyle())
                            .disabled(currencyStore.refreshing)
                            .accessibilityIdentifier("settings.currency.refresh")

                            Toggle(model.tr("settings.daily_cached_currency_rates_1386d3"), isOn: Binding(
                                get: { currencyStore.autoRefreshEnabled },
                                set: { currencyStore.setAutoRefreshEnabled($0) }
                            ))
                            .labelsHidden()
                            .accessibilityIdentifier("settings.currency.auto-refresh")
                        }
                        .fixedSize()
                    }

                    LumenSettingsHairline()

                    Text(model.tr("settings.personal_sources_off_by_default_2ec6d6"))
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    personalRow(
                        scope: .contacts,
                        title: model.tr("settings.contacts_b0dd61"),
                        auth: personalDataStore.contactsAuth,
                        count: personalDataStore.contactsCount,
                        indexedSummaryKey: "personal_data.authorized_contacts_indexed",
                        isEnabled: personalDataStore.contactsEnabled,
                        setEnabled: { await personalDataStore.setContactsEnabled($0) }
                    )

                    LumenSettingsHairline()

                    personalRow(
                        scope: .calendar,
                        title: model.tr("settings.calendar_events_8dc4bc"),
                        auth: personalDataStore.calendarAuth,
                        count: personalDataStore.eventsCount,
                        indexedSummaryKey: "personal_data.authorized_events_indexed",
                        isEnabled: personalDataStore.calendarEnabled,
                        setEnabled: { await personalDataStore.setCalendarEnabled($0) }
                    )

                    LumenSettingsHairline()

                    personalRow(
                        scope: .reminders,
                        title: model.tr("settings.reminders_ae8c39"),
                        auth: personalDataStore.remindersAuth,
                        count: personalDataStore.remindersCount,
                        indexedSummaryKey: "personal_data.authorized_reminders_indexed",
                        isEnabled: personalDataStore.remindersEnabled,
                        setEnabled: { await personalDataStore.setRemindersEnabled($0) }
                    )
                }
            }
        }
        .onAppear { personalDataStore.refreshAuthorizationStatuses() }
    }

    private var bookmarkSubtitle: String {
        if bookmarkLibrary.enabled {
            return model.tr("settings.mac.bookmarks_indexed_desc", ["count": "\(bookmarkLibrary.count)"])
        }
        return model.tr("settings.chrome_safari_arc_edge_brave_2e25ea")
    }

    private var currencySubtitle: String {
        if currencyStore.snapshot.isFallback {
            return model.tr("settings.snapshot_built_in_baseline_rates_90e38c")
        }
        return model.tr("settings.mac.currency_snapshot", ["date": "\(currencyStore.snapshot.updatedDate)"])
    }

    @ViewBuilder
    private func personalRow(
        scope: PersonalDataScope,
        title: String,
        auth: PersonalDataAuthStatus,
        count: Int,
        indexedSummaryKey: String,
        isEnabled: Bool,
        setEnabled: @escaping (Bool) async -> Void
    ) -> some View {
        let blocked = auth == .denied || auth == .restricted
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(SettingsTheme.textPrimary)
                if blocked {
                    Label(model.tr("settings.permission_required_in_system_settings_54ac8c"),
                          systemImage: "exclamationmark.triangle.fill")
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.amber)
                        .fixedSize(horizontal: false, vertical: true)
                } else if auth == .authorized {
                    Text(isEnabled
                         ? model.tr(indexedSummaryKey, ["count": "\(count)"])
                         : model.tr("settings.authorized_toggle_on_to_search_efe438"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(model.tr("settings.off_by_default_requests_access_d53f6d"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            HStack(spacing: 8) {
                if blocked {
                    Button(model.tr("settings.open_system_settings_4e1356")) {
                        PersonalDataStore.openPrivacySettings(for: scope)
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .accessibilityIdentifier("settings.personal.\(scope.rawValue).privacy")
                }
                Toggle(title, isOn: Binding(
                    get: { isEnabled },
                    set: { value in Task { await setEnabled(value) } }
                ))
                .labelsHidden()
                .accessibilityIdentifier("settings.personal.\(scope.rawValue)")
            }
            .fixedSize()
        }
    }
}
