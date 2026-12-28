import AppKit
import ApplicationServices
import Carbon
import Combine
import SwiftUI
#if LUMEN_MODULAR_BUILD
@testable import LumenCore
#endif

@main
struct LumenApp {
    nonisolated static func linkedMediaURL(forSubtitlePath path: String) -> URL? {
        AppDelegate.linkedMediaURL(forSubtitlePath: path)
    }

    @MainActor static func main() {
        #if LUMEN_SMOKE
        LauncherSmoke.runUpdaterIfRequested()
        let application = NSApplication.shared
        let smoke = LauncherSmoke.configuration()
        let launcher = AppDelegate(smoke: smoke)
        application.delegate = launcher
        application.setActivationPolicy(smoke?.usesOffscreenWindows == true ? .prohibited : .accessory)
        #else
        let application = NSApplication.shared
        let launcher = AppDelegate()
        application.delegate = launcher
        application.setActivationPolicy(.accessory)
        #endif
        withExtendedLifetime(launcher) { application.run() }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, NSTextFieldDelegate {
    let model: Launcher
    let engine: LauncherEngine
    #if LUMEN_SMOKE
    let smoke: LauncherSmoke?
    #endif
    private var targetPasteboard: NSPasteboard {
        #if LUMEN_SMOKE
        smoke?.filePasteboard ?? .general
        #else
        .general
        #endif
    }
    private var selectionContextPasteboard: NSPasteboard {
        #if LUMEN_SMOKE
        smoke?.contextPasteboard ?? targetPasteboard
        #else
        targetPasteboard
        #endif
    }
    let applicationIcons = ResultIconDisplay()
    let contextActions = ContextActions()
    private var contextActionsBackAction: (() -> Void)?
    let commands = LauncherCommands()
    let windowManagement: WindowManagement
    let scriptCatalog: LauncherScriptCatalog
    let inlinePreview: LauncherInlinePreview
    private var inlinePreviewFollowTask: Task<Void, Never>?
    let imageSearch: LauncherImageSearch
    let clipboard: ClipboardManager
    let clipboardFeedback: ClipboardFeedbackController
    let powerMonitor: PowerStateMonitor
    private var literalCommand: String?
    private var catalog = LumenCommandCatalog()
    private var cancellables: Set<AnyCancellable> = []
    private let defaults: UserDefaults?
    private(set) lazy var globalHotKey = GlobalHotKey(signature: GlobalHotKey.defaultSignature) { [weak self] in
        guard let self else { return }
        if self.searchPresented && self.panel.isKeyWindow { self.dismissSearch() }
        else { self.showSearch() }
    }
    private(set) lazy var clipboardHotKey = GlobalHotKey(signature: GlobalHotKey.clipboardSignature) { [weak self] in
        self?.toggleClipboardSearch()
    }
    private(set) lazy var tilingHotKeys = TilingHotKeyManager(
        defaults: defaults,
        enableCarbonRegistration: !isSmokeRun
    ) { [weak self] action in
        self?.triggerGlobalTilingHotKey(action)
    }
    private var browsingHistory = false
    private var pasteActivation: AnyCancellable?
    private var pasteActivationTimeout: DispatchWorkItem?
    private var clipboardCopyTask: Task<Void, Never>?
    private var clipboardCopyToken: UInt64 = 0
    private var clipboardEditSaveTask: Task<Void, Never>?
    private var clipboardEditSaveToken: UInt64 = 0
    private var clipboardEnrichedSearchTask: Task<Void, Never>?
    private var clipboardEnrichedSearchGeneration: UInt64 = 0
    private var statusItem: NSStatusItem?
    private var statusSymbol: String?
    private(set) var statusMenu: NSMenu?
    private var activityItem: NSMenuItem?
    private var metricsItem: NSMenuItem?
    private var buildIndexItem: NSMenuItem?
    private var updateItem: NSMenuItem?
    private var presentationScheduled = false
    private var searchPresentationScheduled = false
    private var statusMenuUpdateScheduled = false
    private var lastSearchFieldPlaceholder: String?
    private var lastSearchFieldAccessibilityLabel: String?
    private var lastHeaderScopeState: (breadcrumbs: [String], zh: Bool)?
    private var lastHeaderAliasState: (title: String, alias: String)?
    let externalVolumes: ExternalVolumeCatalog
    let translation: TranslationPanelModel
    private lazy var agentBridge: AgentBridge = {
        #if LUMEN_SMOKE
        if let root = smoke?.database.deletingLastPathComponent() {
            let dir = root.appendingPathComponent("agent", isDirectory: true)
            return AgentBridge(
                agentDbPath: dir.appendingPathComponent("agent.db").path,
                indexDbPath: engine.database.path,
                agentHomeDir: dir.path,
                scriptsDir: root.appendingPathComponent("scripts", isDirectory: true).path
            )
        }
        #endif
        return AgentBridge(
            indexDbPath: engine.database.path,
            scriptsDir: scriptCatalog.folder
        )
    }()
    private(set) lazy var agentStore: AgentStore = {
        let store = AgentStore(
            bridge: agentBridge,
            resolveProvider: { [weak self] providerID, modelOverride in
                guard let self,
                      let resolved = self.translation.resolvedProviderCredentials(
                        providerID: providerID,
                        modelOverride: modelOverride
                      ) else { return nil }
                return AgentProviderPayload(
                    id: resolved.provider.id.uuidString,
                    name: resolved.provider.name,
                    base_url: resolved.endpointURL,
                    model: resolved.provider.model,
                    api_key: resolved.apiKey,
                    api_format: resolved.provider.resolvedApiFormat,
                    allow_lan_http: self.model.allowLanHttp
                )
            },
            listProviders: { [weak self] in
                self?.translation.providers ?? []
            },
            fetchModels: { [weak self] providerID in
                guard let self else { return [] }
                return await self.translation.fetchAvailableModels(providerID: providerID)
            }
        )
        store.onRequestOpenWindow = { [weak self] in
            guard let self else { return }
            if self.searchPresented { self.dismissSearch() }
            self.agentWindow.show()
        }
        store.onReloadScripts = { [weak self] in
            self?.scriptCatalog.reloadScripts()
        }
        store.searchIndexFiles = { [weak self] query, complete in
            guard let self else { complete([]); return }
            self.engine.search(query, mode: "name") { result in
                if case .success(let hits) = result {
                    complete(hits)
                } else {
                    complete([])
                }
            }
        }
        return store
    }()
    private lazy var agentWindow = AgentWindowController(
        store: agentStore,
        openSettings: { [weak self] in self?.presentSettings(page: .translation) },
        localeState: model.localeState
    )
    private let fileDialogBridge: FileDialogBridge
    private let selectionContextBridge: SelectionContextBridge
    private let contextProbeQueue = DispatchQueue(label: "io.github.surfire.lumen.context-probe", qos: .userInitiated)
    private var lastFrontmostSnapshot: FrontmostAppSnapshot?
    private var fastProbeCompletedGeneration: UInt64 = 0
    private var fastProbeHitSecureFieldGeneration: UInt64 = 0
    private var deepSelectionRetryGeneration: UInt64 = 0
    private var deepSelectionRequestedGeneration: UInt64 = 0
    private var deepSelectionAutoTranslateGeneration: UInt64 = 0
    private var scopeChipHost: NSHostingView<DirectoryScopeHeaderChip>?
    private var aliasPillHost: NSHostingView<FolderAliasHeaderPill>?
    private var searchFieldLeadingDefault: NSLayoutConstraint?
    private var searchFieldLeadingAfterScope: NSLayoutConstraint?
    private var searchFieldTrailingDefault: NSLayoutConstraint?
    private var searchFieldTrailingBeforeAlias: NSLayoutConstraint?
    private var searchFieldTopConstraint: NSLayoutConstraint?
    private var resultsTopConstraint: NSLayoutConstraint?
    private(set) var settings: NSPanel?
    private lazy var updateSettings = UpdateSettings(defaults: defaults ?? .standard)
    private lazy var geometryController = PanelGeometryController(defaults: defaults)
    private lazy var onboardingController = OnboardingWindowController(defaults: defaults)
    private var isSmokeRun: Bool {
        #if LUMEN_SMOKE
        smoke != nil
        #else
        false
        #endif
    }
    private var shouldManageLoginItem: Bool {
        #if LUMEN_SMOKE
        smoke == nil
        #else
        true
        #endif
    }
    private(set) lazy var settingsSession = SettingsSession(model: model, manageLoginItem: shouldManageLoginItem) { [weak self] oldPage, page in
        guard let self else { return }
        if oldPage == .translation { self.translation.endSettingsSession() }
        if page == .index {
            self.externalVolumes.reload()
            self.imageSearch.ensureStatus()
        }
    }
    private var configuredKey: HotKey?
    private var configuredClipboardKey: HotKey?
    private static let clipboardHotKeyDefaultsKey = "lumen.clipboardHotKey"
    private var settingsMenuItem: NSMenuItem?
    private var activeShortcutRecorders = 0
    private var actionInFlight = false
    private enum BackgroundIndexTurn { case text, images }
    private var backgroundIndexTurn: BackgroundIndexTurn = .images
    private(set) var localPreview: LocalPreviewPanel?
    private(set) var searchPresented = false
    private var searchPresentationGeneration: UInt64 = 0

    var panelState: PanelState {
        PanelState.resolve(
            model: model,
            commands: commands,
            translation: translation,
            contextActions: contextActions,
            inlinePreview: inlinePreview,
            hasLocalPreview: localPreview != nil
        )
    }

    private var executableActions: [LaunchAction] {
        (scriptCatalog.scripts + scriptCatalog.shortcuts).map(\.action)
    }

    lazy var searchField: SearchField = {
        let field = SearchField()
        field.delegate = self
        field.target = self
        field.action = #selector(searchFieldAction)
        field.font = .systemFont(ofSize: 22, weight: .regular)
        field.textColor = .labelColor
        field.isBezeled = false
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.isEditable = true
        field.cell?.isScrollable = true
        field.translatesAutoresizingMaskIntoConstraints = false
        return field
    }()

    private(set) lazy var panel: SearchPanel = {
        let initialMetrics = model.panelLayoutMetrics
        let panel = SearchPanel(contentRect: NSRect(x: 0, y: 0, width: initialMetrics.defaultWidth, height: initialMetrics.headerHeight + initialMetrics.footerHeight),
                                styleMask: [.borderless, .nonactivatingPanel],
                                backing: .buffered, defer: false)
        panel.title = "Lumen"
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.isReleasedWhenClosed = false
        panel.isFloatingPanel = true
        panel.isMovable = true
        panel.isMovableByWindowBackground = true
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.delegate = self
        panel.onCancel = { [weak self] in self?.cancelCurrentPanelAction() }
        panel.onContextActions = { [weak self] in self?.toggleContextActions() }
        panel.onClipboardActions = { [weak self] in
            guard let self, self.commands.isClipboardCommand else { return false }
            self.toggleContextActions()
            return true
        }
        panel.onAnswerPage = { [weak self] delta in self?.commands.pageAnswer(delta) ?? false }
        panel.onNavigate = { [weak self] nav in self?.handleListNavigation(nav) ?? false }
        panel.onLeftArrow = { [weak self] in self?.handleContextMenuLeftArrow() ?? false }
        panel.onRightArrow = { [weak self] in self?.handleRightArrowKey() ?? false }
        panel.onSettings = { [weak self] in self?.showSearchSettings() }
        panel.onClipboardDeleteKey = { [weak self] event in
            guard let self else { return false }
            if !self.clipboard.pendingDeletion.isEmpty {
                if !event.isARepeat {
                    switch Int(event.keyCode) {
                    case kVK_Return, kVK_ANSI_KeypadEnter: self.clipboard.finishDeletion(confirm: true)
                    case kVK_Escape: self.clipboard.finishDeletion(confirm: false)
                    case kVK_Space: self.clipboard.skipNextConfirmation.toggle()
                    default: break
                    }
                }
                return true
            }
            guard !self.commands.isEditingClipboard,
                  self.commands.isClipboardCommand, !self.contextActions.isOpen else { return false }
            let mods = event.modifierFlags.intersection([.command, .control, .option, .shift]);
            // Bare Backspace (`kVK_Delete`) must ALWAYS edit the search box (never prompt to delete
            // a clip while browsing up/down). Exit browsing mode and let `NSTextView` deleteBackward.
            if event.keyCode == kVK_Delete && mods.isEmpty {
                self.panel.browsing = false
                return false
            }
            let isForwardDelete = event.keyCode == kVK_ForwardDelete && mods.isEmpty
            let isCommandBackspace = event.keyCode == kVK_Delete && mods == [.command]
            guard isForwardDelete || isCommandBackspace else { return false }
            let isCursorAtEnd: Bool = {
                guard let editor = self.searchField.currentEditor() as? NSTextView else { return true }
                let sel = editor.selectedRange()
                return sel.length == 0 && sel.location == (editor.string as NSString).length
            }()
            let allowed = if isForwardDelete {
                self.panel.browsing || self.searchText.isEmpty || isCursorAtEnd
            } else {
                self.panel.browsing || self.searchText.isEmpty
            }
            guard allowed else { return false }
            if !event.isARepeat { self.deleteSelectedClips() }
            return true
        }
        panel.onPasteAndReturn = { [weak self] repeatKey in
            guard let self, self.commands.isClipboardCommand, !self.commands.isEditingClipboard,
                  !self.contextActions.isOpen,
                  let id = self.commands.clipboardSelection else { return false }
            if !repeatKey { self.copyClipboardItem(id, reopen: true) }
            return true
        }
        panel.onCommandReturn = { [weak self] in
            guard let self else { return false }
            if self.saveActiveClipboardEditIfNeeded() { return true }
            return self.replaceTranslationSelectionIfAvailable()
        }
        panel.isTextEditingActive = { [weak self] in
            self?.commands.isEditingClipboard == true
        }
        panel.onDismissContext = { [weak self] in
            guard let self, self.model.activeContext != nil else { return false }
            self.dismissSelectionContext()
            return true
        }
        panel.onContextQuickAction = { [weak self] slot in
            self?.triggerContextQuickAction(slot: slot) ?? false
        }
        panel.onShiftNavigate = { [weak self] delta in
            guard let self else { return false }
            if self.commands.isClipboardCommand && !self.contextActions.isOpen && !self.commands.isEditingClipboard {
                self.panel.browsing = true
                self.commands.moveClipboard(delta, extend: true)
                return true
            }
            return self.handleShiftFileMultiSelect(delta: delta)
        }
        panel.onAskAIWithSelectedFiles = { [weak self] in
            self?.askAIWithSelectedFiles() ?? false
        }
        panel.onFocusSearch = { [weak self] in
            guard let self else { return }
            self.panel.browsing = false
            self.focusSearch()
            self.searchField.selectText(nil)
        }
        panel.onFloatingPreview = { [weak self] in
            self?.toggleFloatingPreviewAction() ?? false
        }
        panel.resolveKeybinding = { [weak self] event in
            self?.model.keybindings.match(event)
        }
        panel.isSearchFieldClick = { [weak self] point in
            guard let field = self?.searchField else { return false }
            return field.bounds.contains(field.convert(point, from: nil))
        }
        panel.onResetPosition = { [weak self] in self?.resetSearchPanelPosition() }
        panel.onTab = { [weak self] in
            guard let self else { return false }
            self.handleTabCompletion(in: self.searchField.currentEditor() as? NSTextView)
            return true
        }
        panel.onShiftTab = { [weak self] in
            guard let self else { return false }
            return self.handleShiftTabNavigation()
        }
        panel.onSpace = { [weak self] in
            guard let self else { return false }
            let state = self.panelState
            if case .contextMenu = state.overlay { return false }
            if state.mode == .clipboard, self.commands.effectiveSelectedClipIDs.count > 1 { return true }
            if state.mode == .clipboard, let clip = self.commands.previewableClip {
                if self.localPreview != nil { self.closeLocalPreview() }
                else { self.previewClipboardItem(clip) }
                return true
            }
            guard self.panel.browsing, state.mode == .search else { return false }
            guard case .file(let hit) = self.model.selectedResult else { return false }
            self.togglePreview(hit, native: true, allowCloudDownload: true)
            return true
        }
        panel.onFileAction = { [weak self] action in
            guard let self else { return }
            let state = self.panelState
            guard state.mode == .search else { return }
            if case .contextMenu = state.overlay { return }
            switch self.model.selectedResult {
            case .file(let hit):
                if action == .preview { self.togglePreview(hit, allowCloudDownload: true) }
                else if action == .reveal { self.perform(self.model.secondaryFileAction(for: hit), on: hit) }
                else { self.perform(action, on: hit) }
            case .finderFolder(let folder) where action == .reveal:
                self.revealPathInFinder(folder.path)
            case .shortcut(let shortcut) where action == .reveal:
                if case .folder(let path) = shortcut.target {
                    self.revealPathInFinder(path)
                }
            default:
                if action == .preview { _ = self.closeInlinePreview() }
            }
        }
        let content = SearchBackdrop()
        let icon = NSImageView(image: NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil) ?? NSImage())
        icon.image?.isTemplate = true
        icon.symbolConfiguration = .init(pointSize: 18, weight: .medium)
        icon.translatesAutoresizingMaskIntoConstraints = false
        let close = NSButton(image: NSImage(systemSymbolName: "xmark.circle.fill",
                                            accessibilityDescription: model.t("关闭搜索", "Close Search")) ?? NSImage(),
                             target: self, action: #selector(dismissSearch))
        close.isBordered = false
        close.image?.isTemplate = true
        close.setAccessibilityLabel(model.t("关闭搜索", "Close Search"))
        content.appearanceChanged = { [weak icon, weak close, weak content] in
            content?.effectiveAppearance.performAsCurrentDrawingAppearance {
                let tint = NSColor(cgColor: NSColor.secondaryLabelColor.cgColor) ?? .secondaryLabelColor
                icon?.contentTintColor = tint
                close?.contentTintColor = tint
            }
        }
        close.translatesAutoresizingMaskIntoConstraints = false
        let results = NSHostingView(rootView: SearchWindow(
            model: model,
            applicationIcons: applicationIcons,
            contextActions: contextActions,
            translation: translation,
            commands: commands,
            windowManagement: windowManagement,
            inlinePreview: inlinePreview,
            imageSearch: imageSearch,
            clipboard: clipboard,
            selectClipboard: { [weak self] id in
                self?.panel.browsing = true
                self?.commands.chooseClipboard(id)
                self?.focusSearch()
            },
            onClipboardRowClick: { [weak self] id, _, flags in
                guard let self else { return }
                self.panel.browsing = true
                let extend = flags.contains(.shift)
                let toggle = self.commands.clipboardMultiSelect || !flags.isDisjoint(with: [.control, .command])
                self.commands.chooseClipboard(id, toggle: toggle, extend: extend)
                self.focusSearch()
            },
            onSelectClipboardFilter: { [weak self] kind in
                self?.selectClipboardFilter(kind)
            },
            onSelectClipboardSort: { [weak self] sort in
                self?.selectClipboardSort(sort)
            },
            onSelectFileSort: { [weak self] order in
                self?.selectFileSortOrder(order)
            },
            previewClipboard: { [weak self] item in
                self?.previewClipboardItem(item)
            },
            deleteClipboard: { [weak self] in self?.deleteSelectedClips() },
            activateCommand: { [weak self] in self?.activateCommand() },
            activateExecution: { [weak self] in self?.activateExecution() },
            copyOutput: { [weak self] in self?.copyCommandOutput() },
            cancelExecution: { [weak self] in self?.closeExecutionCard() },
            copyDefinition: { [weak self] in self?.copyDefinition() },
            closeDefinition: { [weak self] in self?.closeDefinitionCard() },
            searchCommandAsFiles: { [weak self] in self?.searchCommandAsFiles() },
            closeInlinePreview: { [weak self] in self?.closeInlinePreview() },
            activateTranslation: { [weak self] in self?.activateTranslation() },
            toggleContextActions: { [weak self] in self?.toggleContextActions() },
            showSettings: { [weak self] in self?.showSearchSettings() },
            openSnippets: { [weak self] prefill in self?.openSnippetsSettings(prefill: prefill) },
            beginIndex: { [weak self] in self?.startBackgroundIndex() },
            open: { [weak self] in self?.open($0) },
            selectRow: { [weak self] result, doubleClick in self?.selectRow(result, doubleClick: doubleClick) },
            moveSelection: { [weak self] in self?.moveCurrentSelection($0) },
            fileAction: { [weak self] action, hit in self?.perform(action, on: hit) },
            fillFileDialog: { [weak self] dialog, hit in self?.navigateActiveDialog(dialog, hit: hit) },
            contextItemsForResult: { [weak self] result in
                self?.searchContextItems(for: result, requireSelected: false) ?? []
            },
            dismissFileDialog: { [weak self] in self?.dismissFileDialogQuickSwitch() },
            dismissContext: { [weak self] in self?.dismissSelectionContext() },
            replaceTranslationSelection: { [weak self] in _ = self?.replaceTranslationSelectionIfAvailable() },
            openCitation: { [weak self] citation in self?.openCitationPreview(citation) },
            applyFilterHint: { [weak self] replacement in self?.applyFilterHintCompletion(replacement) },
            openAgentWindow: { [weak self] in self?.escalateOrOpenAgentWindow() },
            runContextQuickAction: { [weak self] action in self?.runContextQuickAction(action) },
            toggleFileSelection: { [weak self] path in
                self?.model.toggleFileSelection(path)
                self?.updatePresentation()
            },
            selectFileRowWithModifiers: { [weak self] hit, flags in
                self?.selectFileRow(hit, modifiers: flags)
            },
            onBrowserTabAction: { [weak self] action, tab in
                self?.performBrowserTabAction(action, on: tab)
            },
            askAIWithSelectedFiles: { [weak self] in _ = self?.askAIWithSelectedFiles() },
            clearSelectedFiles: { [weak self] in
                self?.model.clearFileSelection()
                self?.updatePresentation()
            },
            onExtractClipboardOCR: { [weak self] item in
                guard let self else { return .failed }
                return await self.extractAndCopyClipboardImageOCR(item)
            },
            onDragDropSucceeded: { [weak self] in
                self?.dismissSearch()
            }
        ))
        results.translatesAutoresizingMaskIntoConstraints = false
        results.sizingOptions = []
        let scopeChip = NSHostingView(rootView: DirectoryScopeHeaderChip(breadcrumbs: [], chinese: model.zh) { [weak self] in
            self?.clearDirectoryScopeFromChip()
        })
        scopeChip.translatesAutoresizingMaskIntoConstraints = false
        scopeChip.sizingOptions = [.intrinsicContentSize]
        scopeChip.setContentHuggingPriority(.required, for: .horizontal)
        scopeChip.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        scopeChip.isHidden = true
        self.scopeChipHost = scopeChip
        panel.isHeaderResetClick = { [weak self, weak close] point in
            guard let self else { return false }
            let inHeader = point.y >= self.panel.frame.height - self.model.panelLayoutMetrics.headerHeight
            guard inHeader else { return false }
            let inField = self.searchField.bounds.contains(self.searchField.convert(point, from: nil))
            let inClose = close.map { !$0.isHidden && $0.bounds.contains($0.convert(point, from: nil)) } ?? false
            let inScope = self.scopeChipHost.map { !$0.isHidden && $0.bounds.contains($0.convert(point, from: nil)) } ?? false
            return !inField && !inClose && !inScope
        }

        let aliasPill = NSHostingView(rootView: FolderAliasHeaderPill(title: "", alias: ""))
        aliasPill.translatesAutoresizingMaskIntoConstraints = false
        aliasPill.sizingOptions = [.intrinsicContentSize]
        aliasPill.setContentHuggingPriority(.required, for: .horizontal)
        aliasPill.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        aliasPill.isHidden = true
        self.aliasPillHost = aliasPill

        searchField.setContentHuggingPriority(.defaultLow, for: .horizontal)
        searchField.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        content.addSubview(icon)
        content.addSubview(scopeChip)
        content.addSubview(searchField)
        content.addSubview(aliasPill)
        content.addSubview(close)
        content.addSubview(results)
        panel.contentView = content
        panel.initialFirstResponder = searchField

        let leadingDefault = searchField.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 10)
        let leadingAfterScope = searchField.leadingAnchor.constraint(equalTo: scopeChip.trailingAnchor, constant: 8)
        let trailingDefault = searchField.trailingAnchor.constraint(equalTo: close.leadingAnchor, constant: -11)
        let trailingBeforeAlias = searchField.trailingAnchor.constraint(equalTo: aliasPill.leadingAnchor, constant: -8)
        self.searchFieldLeadingDefault = leadingDefault
        self.searchFieldLeadingAfterScope = leadingAfterScope
        self.searchFieldTrailingDefault = trailingDefault
        self.searchFieldTrailingBeforeAlias = trailingBeforeAlias

        let headerTopInset = max(4, (initialMetrics.headerHeight - 32) / 2)
        let fieldTop = searchField.topAnchor.constraint(equalTo: content.topAnchor, constant: headerTopInset)
        let resTop = results.topAnchor.constraint(equalTo: content.topAnchor, constant: initialMetrics.headerHeight)
        self.searchFieldTopConstraint = fieldTop
        self.resultsTopConstraint = resTop

        NSLayoutConstraint.activate([
            fieldTop,
            icon.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 16),
            icon.centerYAnchor.constraint(equalTo: searchField.centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 22),
            icon.heightAnchor.constraint(equalToConstant: 26),
            scopeChip.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 10),
            scopeChip.centerYAnchor.constraint(equalTo: searchField.centerYAnchor),
            leadingDefault,
            trailingDefault,
            searchField.heightAnchor.constraint(equalToConstant: 32),
            aliasPill.trailingAnchor.constraint(equalTo: close.leadingAnchor, constant: -11),
            aliasPill.centerYAnchor.constraint(equalTo: searchField.centerYAnchor),
            close.centerYAnchor.constraint(equalTo: searchField.centerYAnchor),
            close.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -16),
            close.widthAnchor.constraint(equalToConstant: 22),
            close.heightAnchor.constraint(equalToConstant: 25),
            resTop,
            results.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            results.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            results.bottomAnchor.constraint(equalTo: content.bottomAnchor)
        ])
        updateSearchField()
        return panel
    }()

    private static func defaultEngineLocations() -> (executable: URL, database: URL) {
        let resources = Bundle.main.resourceURL ?? Bundle.main.bundleURL.appendingPathComponent("Contents/Resources")
        return (
            resources.appendingPathComponent("lumen"),
            FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("Library/Application Support/Lumen/index.sqlite")
        )
    }

    #if LUMEN_SMOKE
    init(smoke: LauncherSmoke?) {
        self.smoke = smoke
        inlinePreview = LauncherInlinePreview(downloads: smoke?.previewDownloads ?? .system)
        windowManagement = smoke?.makeWindowManagement() ?? WindowManagement()
        defaults = smoke != nil ? smoke?.shortcutFixturePreferences : .standard
        scriptCatalog = smoke?.makeScriptCatalog() ?? LauncherScriptCatalog(defaults: defaults)
        let locations = Self.defaultEngineLocations()
        let engine = LauncherEngine(executable: smoke?.executable ?? locations.executable,
                                    database: smoke?.database ?? locations.database,
                                    syntheticRoot: smoke?.corpus, gemmaHome: smoke?.gemmaHome)
        self.engine = engine
        let clipboardManager = smoke?.makeClipboardManager() ?? ClipboardManager(defaults: .standard, pasteboard: .general)
        clipboard = clipboardManager
        clipboardFeedback = ClipboardFeedbackController(suppressSystemEffects: smoke != nil)
        powerMonitor = PowerStateMonitor(observeSystem: smoke == nil)
        model = Launcher(engine: engine,
                         defaults: defaults,
                         locale: smoke?.language,
                         currencyStore: smoke?.makeCurrencyStore(),
                         bookmarkLibrary: smoke?.makeBookmarkLibrary(),
                         personalDataStore: smoke?.makePersonalDataStore(),
                         definitionLookup: smoke?.makeDefinitionLookup(),
                         snippetsDirectory: smoke?.makeSnippetsDirectory())
        externalVolumes = ExternalVolumeCatalog(engine: engine)
        imageSearch = LauncherImageSearch(engine: engine, defaults: defaults)
        translation = smoke?.makeTranslationModel() ?? TranslationPanelModel()
        fileDialogBridge = smoke?.makeFileDialogBridge() ?? FileDialogBridge()
        selectionContextBridge = smoke?.makeSelectionContextBridge() ?? SelectionContextBridge()
        super.init()
        model.onFileIndexingDisabled = { [weak self] in
            self?.imageSearch.stop(refreshStatus: false)
        }
    }
    #else
    override init() {
        inlinePreview = LauncherInlinePreview()
        windowManagement = WindowManagement()
        defaults = .standard
        scriptCatalog = LauncherScriptCatalog(defaults: defaults)
        let locations = Self.defaultEngineLocations()
        let engine = LauncherEngine(executable: locations.executable, database: locations.database)
        self.engine = engine
        let clipboardManager = ClipboardManager(defaults: .standard, pasteboard: .general)
        clipboard = clipboardManager
        clipboardFeedback = ClipboardFeedbackController(suppressSystemEffects: false)
        powerMonitor = PowerStateMonitor(observeSystem: true)
        model = Launcher(engine: engine, defaults: defaults)
        externalVolumes = ExternalVolumeCatalog(engine: engine)
        imageSearch = LauncherImageSearch(engine: engine, defaults: defaults)
        translation = TranslationPanelModel()
        fileDialogBridge = FileDialogBridge()
        selectionContextBridge = SelectionContextBridge()
        super.init()
        model.onFileIndexingDisabled = { [weak self] in
            self?.imageSearch.stop(refreshStatus: false)
        }
    }
    #endif

    private func configureResidentUI() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem?.button?.imagePosition = .imageLeading
        loadShortcut()
        loadClipboardShortcut()
        tilingHotKeys.loadSavedBindings(
            model: model,
            mainHotKey: configuredKey,
            clipboardHotKey: configuredClipboardKey
        )
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        LauncherDiagnostics.shared.record(
            level: "INFO",
            component: "app",
            message: "started arch=\(LauncherDiagnostics.runningArch) rosetta=\(LauncherDiagnostics.isRosettaTranslated)"
        )
        model.keybindings.onResolvedChanged = { [weak self] in self?.syncSettingsMenuKeyEquivalent() }
        inlinePreview.onQuickLookReady = { [weak self] in self?.updatePresentation() }
        commands.onCancelQuickAgent = { [weak self] in self?.agentStore.cancelLauncherQuickRun() }
        inlinePreview.excerptProvider = { [weak self] path, query, snippet in
            await self?.engine.excerpt(path: path, query: query, snippet: snippet)
        }
        #if LUMEN_SMOKE
        if smoke == nil { configureResidentUI() }
        #else
        configureResidentUI()
        #endif
        NSApp.appearance = model.appearanceMode.nsAppearance
        model.$appearanceMode.dropFirst().sink { mode in
            NSApp.appearance = mode.nsAppearance
        }.store(in: &cancellables)
        model.$panelDensity.dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.handlePanelLayoutConfigChanged() }
        }.store(in: &cancellables)
        model.$panelCustomWidth.dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.handlePanelLayoutConfigChanged() }
        }.store(in: &cancellables)
        model.$language.dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.updateLanguage() }
        }.store(in: &cancellables)
        model.objectWillChange.sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        model.onSearchResultsUpdated = { [weak self] in
            self?.updateSearchPresentation()
        }
        model.indexStatus.objectWillChange.sink { [weak self] _ in
            self?.scheduleStatusMenuUpdate()
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if self.engine.hasDatabase {
                    self.imageSearch.ensureStatus()
                }
                self.syncClipboardIndexingCapabilities()
            }
        }.store(in: &cancellables)
        model.$textEmbeddingBackend.dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.syncClipboardIndexingCapabilities() }
        }.store(in: &cancellables)
        imageSearch.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.syncClipboardIndexingCapabilities() }
        }.store(in: &cancellables)
        powerMonitor.$isLowPowerMode.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.syncClipboardIndexingCapabilities() }
        }.store(in: &cancellables)
        model.$selectedID.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if self.contextActions.isOpen, self.panelState.mode == .search { self.contextActions.close() }
                self.updateSearchPresentation()
            }
        }.store(in: &cancellables)
        commands.$clipboardSelection.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if self.contextActions.isOpen, self.panelState.mode == .clipboard { self.contextActions.close() }
                self.updateSearchPresentation()
            }
        }.store(in: &cancellables)
        commands.$editingClipboardID.removeDuplicates().dropFirst().sink { [weak self] editID in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.searchPresented, self.commands.isClipboardCommand else { return }
                if editID == nil {
                    self.focusSearch()
                } else {
                    self.focusClipboardInlineEditor()
                }
            }
        }.store(in: &cancellables)
        commands.$windowSelection.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                self?.scheduleSearchPresentationUpdate()
            }
        }.store(in: &cancellables)
        commands.$browserTabSelection.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if self.contextActions.isOpen, self.panelState.mode == .browserTabs { self.contextActions.close() }
                self.scheduleSearchPresentationUpdate()
            }
        }.store(in: &cancellables)
        model.browserTabService.$cachedTabs
            .combineLatest(
                model.browserTabService.$permissionDenied,
                model.browserTabService.$isRefreshing,
                model.browserTabService.$browsersRequiringConsent
            )
            .dropFirst()
            .sink { [weak self] _, _, _, _ in
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.commands.isBrowserTabCommand else { return }
                    self.commands.updateBrowserTabs(from: self.model.browserTabService)
                    self.updateSearchPresentation()
                }
            }.store(in: &cancellables)
        model.browserTabService.$authorizingBrowsers
            .map { !$0.isEmpty }
            .removeDuplicates()
            .dropFirst()
            .sink { [weak self] authorizing in
                DispatchQueue.main.async { [weak self] in
                    guard let self, !authorizing, self.searchPresented else { return }
                    self.panel.makeKeyAndOrderFront(nil)
                    self.focusSearch()
                }
            }.store(in: &cancellables)
        clipboard.$items.dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.commands.isClipboardCommand else { return }
                self.commands.updateClipboard(self.clipboard.items)
                self.scheduleEnrichedClipboardSearch()
                self.updatePresentation()
            }
        }.store(in: &cancellables)
        syncClipboardIndexingCapabilities()
        let sharesGeneralPasteboard = clipboard.pasteboard === selectionContextPasteboard
        if sharesGeneralPasteboard {
            clipboard.onPasteboardChanged = { [weak self] pasteboard in
                self?.selectionContextBridge.observePasteboardChange(pasteboard: pasteboard)
            }
            clipboard.onPollingActiveChanged = { [weak self] active in
                self?.selectionContextBridge.setExternalPollingActive(active)
            }
        }
        clipboard.onDeletionConfirmed = { [weak self] _ in
            if self?.commands.clipboardMultiSelect == true {
                self?.commands.exitClipboardMultiSelect()
            }
        }
        clipboard.onUserCopyCaptured = { [weak self] key in
            self?.emitClipboardFeedback(.copied, key: key)
        }
        clipboard.onExplicitCopy = { [weak self] key in
            self?.emitClipboardFeedback(.copied, key: key)
        }
        clipboard.onBackfillBatchCompleted = { [weak self] in
            guard let self,
                  self.searchPresented,
                  self.commands.isClipboardCommand,
                  self.commands.clipboardEligibleForEnriched else { return }
            self.scheduleEnrichedClipboardSearch()
        }
        clipboard.start()
        #if LUMEN_SMOKE
        if smoke == nil { selectionContextBridge.startMonitoringClipboard(pasteboard: selectionContextPasteboard) }
        #else
        selectionContextBridge.startMonitoringClipboard(pasteboard: selectionContextPasteboard)
        #endif
        if sharesGeneralPasteboard {
            selectionContextBridge.setExternalPollingActive(clipboard.isPollingActive)
        }
        model.onSetAllowHeavyWorkOnBattery = { [weak self] allow in
            self?.powerMonitor.setAllowHeavyWorkOnBattery(allow)
        }
        applyPowerMonitorState()
        powerMonitor.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in self?.applyPowerMonitorState() }
        }.store(in: &cancellables)
        model.snippets.migrateLegacyClipboardTemplates(from: clipboard.store)
        windowManagement.$issue.removeDuplicates().dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        contextActions.$items.dropFirst().sink { [weak self] items in
            if items.isEmpty { self?.contextActionsBackAction = nil }
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        commands.$execution.dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
            self?.scheduleStatusMenuUpdate()
        }.store(in: &cancellables)
        commands.$answer.dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        commands.$definition.dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        inlinePreview.$state.dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        translation.$output.dropFirst().sink { [weak self] _ in
            self?.scheduleSearchPresentationUpdate()
        }.store(in: &cancellables)
        translation.$providers.combineLatest(translation.$selected)
            .map { providers, selected in providers.first { $0.id == selected } }
            .removeDuplicates().dropFirst().sink { [weak self] _ in
                DispatchQueue.main.async { [weak self] in self?.commands.invalidateAnswer() }
            }.store(in: &cancellables)
        model.shortcuts.$entries.combineLatest(model.shortcuts.$includeOptionalLinks)
            .sink { [weak self] entries, includeOptionalLinks in
                self?.updateCatalog(entries: entries, includeOptionalLinks: includeOptionalLinks)
            }.store(in: &cancellables)
        imageSearch.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                guard let self, self.searchPresented, self.commands.isImageCommand else { return }
                self.searchFieldAction()
                self.updatePresentation()
            }
        }.store(in: &cancellables)
        model.isImageIndexingActive = { [weak self] in self?.imageSearch.building == true }
        model.canBootstrapImages = { [weak self] in
            guard let self else { return false }
            if case .unavailable = self.model.localModelState { return false }
            return self.imageSearch.canAutoBuild
        }
        model.shouldDeferEmbeddingsToImages = { [weak self] in
            guard let self else { return false }
            return self.bothSemanticQueuesPending && self.backgroundIndexTurn == .images
        }
        model.maxEmbeddingBatchesPerTurn = { [weak self] in
            guard let self else { return nil }
            return self.bothSemanticQueuesPending ? 100 : nil
        }
        model.onEmbeddingsTurnCompleted = { [weak self] in
            guard let self else { return }
            self.backgroundIndexTurn = .images
            self.scheduleAutomaticImageIndexingIfReady()
        }
        model.onCoverageAccepted = { [weak self] report in
            guard let self else { return }
            let roots = report.scope?.contentFolders ?? self.model.settingsScope.contentFolders
            self.imageSearch.applyCoverage(report.images, contentRoots: roots)
            self.scheduleAutomaticImageIndexingIfReady()
        }
        imageSearch.onBuildFinished = { [weak self] in
            guard let self else { return }
            if self.imageSearch.lastBuildWasBounded {
                self.backgroundIndexTurn = .text
            }
            self.model.refreshCoverageAfterImageBuild()
        }
        model.indexStatus.$localModelState.removeDuplicates().dropFirst().sink { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                self?.scheduleAutomaticImageIndexingIfReady()
            }
        }.store(in: &cancellables)
        scriptCatalog.$scripts.combineLatest(scriptCatalog.$shortcuts).dropFirst().sink { [weak self] scripts, shortcuts in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                let all = scripts + shortcuts
                self.commands.matchExecutables(all.map(\.action), in: self.model)
                if let execution = self.commands.execution, !all.contains(execution.command) {
                    if self.commands.visibleExecution != nil { self.closeExecutionCard() }
                    else { self.commands.cancelExecution() }
                }
                self.updatePresentation()
            }
        }.store(in: &cancellables)
        scriptCatalog.reloadScripts()
        if scriptCatalog.shortcutsEnabled { scriptCatalog.refreshShortcuts() }
        updateLanguage()
        #if LUMEN_SMOKE
        model.start(automaticallyIndex: smoke == nil || smoke?.automaticIndexScenario == true)
        if smoke == nil {
            observeExternalVolumesAndWarmSearch()
            startAutomaticUpdates()
        }
        #else
        model.start(automaticallyIndex: true)
        observeExternalVolumesAndWarmSearch()
        startAutomaticUpdates()
        #endif
        loadApplicationCatalog()
        presentOnboardingIfNeeded()
        #if LUMEN_SMOKE
        if let smoke { Task { @MainActor in await smoke.run(self) } }
        #endif
    }

    private func presentOnboardingIfNeeded() {
        let hasContentRoots = !(defaults?.stringArray(forKey: "contentRootPaths") ?? []).isEmpty
        guard OnboardingWindowController.shouldPresentOnLaunch(
            defaults: defaults,
            hasExistingDatabase: engine.hasDatabase,
            hasConfiguredContentRoots: hasContentRoots,
            isSmokeRun: isSmokeRun
        ) else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(250)) { [weak self] in
            guard let self else { return }
            self.onboardingController.show(
                model: self.model,
                translation: self.translation,
                windowManagement: self.windowManagement,
                recordShortcut: { [weak self] event in self?.recordShortcut(event) },
                onComplete: { [weak self] folders, aiPreset in
                    guard let self else { return }
                    if !folders.isEmpty {
                        var nextScope = self.model.settingsScope
                        var roots = nextScope.content_roots ?? []
                        for folder in folders where !roots.contains(folder) {
                            roots.append(folder)
                        }
                        nextScope.content_roots = roots
                        nextScope.documents = true
                        self.model.applyScope(nextScope)
                    }
                    if aiPreset == "ollama" {
                        self.translation.newProvider()
                        self.translation.editDraft(\.name, value: "Ollama Local")
                        self.translation.editDraft(\.endpoint, value: "http://127.0.0.1:11434/v1")
                    } else if aiPreset == "omlx" {
                        self.translation.newProvider()
                        self.translation.editDraft(\.name, value: "oMLX Local")
                        self.translation.editDraft(\.endpoint, value: "http://127.0.0.1:8000/v1")
                    }
                }
            )
        }
    }

    private func observeExternalVolumesAndWarmSearch() {
        let workspace = NSWorkspace.shared.notificationCenter
        workspace.publisher(for: NSWorkspace.didMountNotification)
            .merge(with: workspace.publisher(for: NSWorkspace.didUnmountNotification),
                   workspace.publisher(for: NSWorkspace.didRenameVolumeNotification))
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.externalVolumeStateChanged() }
            .store(in: &cancellables)
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(300)) { [weak self] in
            guard let self, FileManager.default.fileExists(atPath: self.engine.database.path) else { return }
            self.model.warmNameSearch()
            self.imageSearch.ensureStatus()
        }
    }

    private func schedulePresentationUpdate() {
        guard !presentationScheduled else { return }
        presentationScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.presentationScheduled = false
            self.updatePresentation()
        }
    }

    private func scheduleSearchPresentationUpdate() {
        guard searchPresented, !searchPresentationScheduled else { return }
        searchPresentationScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.searchPresentationScheduled = false
            self.updateSearchPresentation()
        }
    }

    private func scheduleStatusMenuUpdate() {
        guard !statusMenuUpdateScheduled else { return }
        statusMenuUpdateScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.statusMenuUpdateScheduled = false
            self.updateStatusMenuPresentation()
        }
    }

    private func loadApplicationCatalog() {
        #if LUMEN_SMOKE
        if let smoke {
            model.loadApplications(roots: smoke.appRoots, extraApps: [])
            return
        }
        #endif
        guard model.needsApplicationCatalogRefresh else { return }
        let home = FileManager.default.homeDirectoryForCurrentUser
        model.loadApplications(
            roots: LaunchCatalog.applicationRoots(home: home),
            extraApps: [],
            knownSystemBundleIDs: ["com.apple.finder", "com.apple.Safari"]
        )
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        #if LUMEN_SMOKE
        smoke?.wasActivated = true
        #endif
        // Revalidate when returning from System Settings.
        if settings?.isVisible == true || windowManagement.issue == .permissionRequired {
            windowManagement.refreshPermissions()
        }
        if settings?.isVisible == true {
            model.personalDataStore.refreshAuthorizationStatuses()
        }
        #if LUMEN_SMOKE
        guard smoke == nil else { return }
        #endif
        if let configuredKey {
            do {
                let conflictAction = model.keybindings.checkGlobalHotKeyConflict(configuredKey.label)
                try globalHotKey.set(configuredKey,
                                     panelConflictAction: conflictAction,
                                     panelConflictTitle: conflictAction?.title(model),
                                     conflictingHotKey: configuredClipboardKey,
                                     conflictingHotKeyTitle: model.t("剪贴板快捷键", "Clipboard Hotkey"),
                                     enforceDefaultCommaGuard: false)
                model.set(\.hotKey, to: globalHotKey.shortcut)
                model.set(\.hotKeyIssue, to: nil)
            } catch {
                globalHotKey.disable()
                model.set(\.hotKey, to: nil)
                model.set(\.hotKeyIssue, to: error as? HotKeyIssue)
                LauncherDiagnostics.shared.record(
                    level: "WARN",
                    component: "hotkey",
                    message: "register failed: \(String(describing: error))"
                )
            }
        }
        if let configuredClipboardKey {
            do {
                let conflictAction = model.keybindings.checkGlobalHotKeyConflict(configuredClipboardKey.label)
                try clipboardHotKey.set(configuredClipboardKey,
                                        panelConflictAction: conflictAction,
                                        panelConflictTitle: conflictAction?.title(model),
                                        conflictingHotKey: configuredKey,
                                        conflictingHotKeyTitle: model.t("全局快捷键", "Global Shortcut"),
                                        enforceDefaultCommaGuard: false)
                model.set(\.clipboardHotKey, to: clipboardHotKey.shortcut)
                model.set(\.clipboardHotKeyIssue, to: nil)
            } catch {
                clipboardHotKey.disable()
                model.set(\.clipboardHotKey, to: nil)
                model.set(\.clipboardHotKeyIssue, to: error as? HotKeyIssue)
                LauncherDiagnostics.shared.record(
                    level: "WARN",
                    component: "hotkey",
                    message: "clipboard register failed: \(String(describing: error))"
                )
            }
        }
        tilingHotKeys.revalidateAll(
            model: model,
            mainHotKey: configuredKey,
            clipboardHotKey: configuredClipboardKey
        )
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showSearch()
        return false
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let execution = commands.cancelExecution()
        let discovery = scriptCatalog.close()
        guard execution != nil || discovery != nil else { return .terminateNow }
        // Wait for the workers to signal their process groups before AppKit exits.
        Task {
            await execution?.value
            await discovery?.value
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationWillTerminate(_ notification: Notification) {
        agentStore.shutdown()
        localPreview?.close()
        translation.cancel()
        powerMonitor.stop()
        clipboardFeedback.dismissHUDImmediately()
        clipboard.stop()
        selectionContextBridge.stopMonitoringClipboard()
        commands.cancelExecution()
        scriptCatalog.close()
        imageSearch.stop(refreshStatus: false)
        externalVolumes.stop()
        globalHotKey.close()
        clipboardHotKey.close()
        tilingHotKeys.closeAll()
        model.close()
    }

    @objc func showSearch() {
        cancelPendingPasteActivation()
        let firstShow = !searchPresented
        let frontmostSnapshot: FrontmostAppSnapshot?
        let shouldCaptureSelection: Bool
        if firstShow {
            #if LUMEN_SMOKE
            let rawFrontmostApp: NSRunningApplication?
            if let smoke {
                windowManagement.captureTarget()
                rawFrontmostApp = smoke.simulatedFrontmostApp
                shouldCaptureSelection = smoke.contextCaptureEnabled
            } else {
                rawFrontmostApp = NSWorkspace.shared.frontmostApplication
                windowManagement.captureTarget(pid: rawFrontmostApp?.processIdentifier)
                shouldCaptureSelection = true
            }
            let frontmostApp = (smoke == nil && rawFrontmostApp?.processIdentifier == ProcessInfo.processInfo.processIdentifier)
                ? nil
                : rawFrontmostApp
            #else
            let rawFrontmostApp = NSWorkspace.shared.frontmostApplication
            windowManagement.captureTarget(pid: rawFrontmostApp?.processIdentifier)
            let frontmostApp = rawFrontmostApp?.processIdentifier == ProcessInfo.processInfo.processIdentifier
                ? nil
                : rawFrontmostApp
            shouldCaptureSelection = true
            #endif
            frontmostSnapshot = FrontmostAppSnapshot(frontmostApp)
            lastFrontmostSnapshot = frontmostSnapshot
            model.setFileDialogContext(nil, finderFolders: [])
            model.setActiveContext(nil)
        } else {
            frontmostSnapshot = lastFrontmostSnapshot
            shouldCaptureSelection = false
        }
        searchPresentationGeneration &+= 1
        let generation = searchPresentationGeneration
        searchPresented = true
        model.setSearchPresented(true, deferSourceRefresh: true)
        if firstShow {
            model.resetSelectionToFirst()
            geometryController.positionOnShow(panel)
        }
        updateSearchPresentation()
        geometryController.present(panel, firstShow: firstShow, instant: isSmokeRun)
        focusSearch()
        if !isSmokeRun {
            CATransaction.flush()
        }
        if firstShow && !browsingHistory {
            if clipboard.enabled {
                clipboard.sweepExpiredItems()
            }
            DispatchQueue.main.async { [weak self] in
                guard let self,
                      self.searchPresented,
                      self.searchPresentationGeneration == generation else { return }
                self.model.refreshSourcesAfterShow()
                self.scheduleAsyncContextProbe(
                    frontmost: frontmostSnapshot,
                    shouldCaptureSelection: shouldCaptureSelection,
                    generation: generation
                )
                self.loadApplicationCatalog()
                self.model.warmNameSearch()
                LauncherAITools.warmInstalledCache()
            }
        } else if firstShow {
            DispatchQueue.main.async { [weak self] in
                guard let self,
                      self.searchPresented,
                      self.searchPresentationGeneration == generation else { return }
                self.model.refreshSourcesAfterShow()
            }
        }
    }

    private func scheduleAsyncContextProbe(
        frontmost: FrontmostAppSnapshot?,
        shouldCaptureSelection: Bool,
        generation: UInt64
    ) {
        let dialogBridge = self.fileDialogBridge
        let selectionBridge = self.selectionContextBridge
        contextProbeQueue.async { [weak self] in
            // Only the original foreground app can own Return. Other visible panels
            // are targets for an explicit menu action, even when Lumen has focus now.
            let candidate = dialogBridge.detectActiveDialog(frontmost: frontmost)
            let dialog = candidate?.appPID == frontmost?.pid ? candidate : nil
            let finderFolders = dialogBridge.openFinderFolders()
            let axOutcome: AccessibilityCaptureOutcome
            if dialog == nil && shouldCaptureSelection {
                // Passive wake-up probe: strictly fast non-blocking reads, never writing
                // AXEnhancedUserInterface or sleeping on Electron/Chromium.
                axOutcome = selectionBridge.captureAccessibility(
                    pid: frontmost?.pid,
                    bundleIdentifier: frontmost?.bundleIdentifier,
                    appName: frontmost?.localizedName,
                    allowDeepWake: false
                )
            } else {
                axOutcome = .none
            }
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self,
                          self.searchPresented,
                          self.searchPresentationGeneration == generation else {
                        return
                    }
                    self.fastProbeCompletedGeneration = generation
                    self.model.setFileDialogContext(dialog, fallback: candidate, finderFolders: finderFolders)
                    if dialog == nil && shouldCaptureSelection {
                        switch axOutcome {
                        case .secureField:
                            self.fastProbeHitSecureFieldGeneration = generation
                            self.model.setActiveContext(nil)
                        case .captured(let context):
                            self.model.setActiveContext(context)
                        case .none:
                            let clipboardContext = self.selectionContextBridge.captureClipboardFallback(
                                from: self.selectionContextPasteboard
                            )
                            self.model.setActiveContext(clipboardContext)
                        }
                    } else {
                        self.model.setActiveContext(nil)
                    }
                    if !self.searchText.isEmpty {
                        self.searchFieldAction()
                    }
                    self.updatePresentation()
                    if self.deepSelectionAutoTranslateGeneration == generation,
                       self.translation.canTranslate,
                       self.translation.activity == nil,
                       self.translation.output.isEmpty {
                        self.activateTranslation()
                    }
                    if self.deepSelectionRequestedGeneration == generation,
                       self.model.activeContext == nil,
                       self.model.activeFileDialog == nil,
                       self.fastProbeHitSecureFieldGeneration != generation {
                        self.triggerOnDemandDeepSelectionRetry(
                            autoTranslate: self.deepSelectionAutoTranslateGeneration == generation
                        )
                    }
                }
            }
        }
    }

    private func triggerOnDemandDeepSelectionRetry(autoTranslate: Bool = false) {
        guard searchPresented else { return }
        let generation = searchPresentationGeneration
        if autoTranslate {
            deepSelectionAutoTranslateGeneration = generation
        }
        guard model.activeContext == nil,
              model.activeFileDialog == nil,
              fastProbeHitSecureFieldGeneration != generation else {
            return
        }
        #if LUMEN_SMOKE
        if let smoke, !smoke.contextCaptureEnabled { return }
        #endif
        guard fastProbeCompletedGeneration == generation else {
            deepSelectionRequestedGeneration = generation
            return
        }
        guard deepSelectionRetryGeneration != generation,
              let frontmost = lastFrontmostSnapshot,
              frontmost.pid > 0 else {
            return
        }
        deepSelectionRetryGeneration = generation
        let selectionBridge = self.selectionContextBridge
        contextProbeQueue.async { [weak self] in
            let axOutcome = selectionBridge.captureAccessibility(
                pid: frontmost.pid,
                bundleIdentifier: frontmost.bundleIdentifier,
                appName: frontmost.localizedName,
                allowDeepWake: true
            )
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self,
                          self.searchPresented,
                          self.searchPresentationGeneration == generation,
                          self.model.activeContext == nil,
                          self.model.activeFileDialog == nil else {
                        return
                    }
                    switch axOutcome {
                    case .secureField:
                        self.fastProbeHitSecureFieldGeneration = generation
                        return
                    case .captured(let context):
                        self.model.setActiveContext(context)
                        self.searchFieldAction()
                        self.updatePresentation()
                        if self.deepSelectionAutoTranslateGeneration == generation,
                           self.translation.canTranslate,
                           self.translation.activity == nil,
                           self.translation.output.isEmpty {
                            self.activateTranslation()
                        }
                    case .none:
                        break
                    }
                }
            }
        }
    }

    static func screenStorageKey(for screen: NSScreen) -> String {
        PanelGeometryController.screenStorageKey(for: screen)
    }

    func saveSearchPanelTopLeft(_ point: NSPoint, forScreenKey key: String) {
        geometryController.saveTopLeft(point, forScreenKey: key)
    }

    func savedSearchPanelTopLeft(forScreenKey key: String) -> NSPoint? {
        geometryController.savedTopLeft(forScreenKey: key)
    }

    func resetSearchPanelTopLeft(forScreenKey key: String) {
        geometryController.resetTopLeft(forScreenKey: key)
    }

    func screenForCurrentPanel() -> NSScreen? {
        geometryController.screen(for: panel)
    }

    static func screenVisibleFrame(
        forPanelFrame panelFrame: NSRect,
        screens: [(frame: NSRect, visibleFrame: NSRect)]
    ) -> NSRect? {
        PanelGeometryController.screenVisibleFrame(forPanelFrame: panelFrame, screens: screens)
    }

    static func clampedSearchPanelFrame(_ proposedFrame: NSRect, visibleFrame: NSRect) -> NSRect {
        PanelGeometryController.clampedSearchPanelFrame(proposedFrame, visibleFrame: visibleFrame)
    }

    func windowDidMove(_ notification: Notification) {
        guard (notification.object as? NSWindow) === panel else { return }
        geometryController.handleWindowDidMove(panel, isPresented: searchPresented) { [weak self] in
            self?.searchPresented == true
        }
    }

    func resetSearchPanelPosition() {
        geometryController.resetPosition(panel)
    }

    func windowDidBecomeKey(_ notification: Notification) {
        if notification.object is SearchPanel { focusSearch() }
    }

    func windowDidResignKey(_ notification: Notification) {
        guard let window = notification.object as? NSWindow,
              window is SearchPanel || window === localPreview else { return }
        dismissSearchIfFocusLeft()
    }

    private func dismissSearchIfFocusLeft() {
        guard searchPresented else { return }
        if model.browserTabService.isAuthorizing { return }
        let generation = searchPresentationGeneration
        // AppKit can report resignation or closure before the next key window is set.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.searchPresented, self.searchPresentationGeneration == generation,
                  !self.model.browserTabService.isAuthorizing,
                  !self.panel.isKeyWindow, self.localPreview?.isKeyWindow != true else { return }
            self.dismissSearch()
        }
    }

    private func focusSearch() {
        let editor = searchField.currentEditor()
        if panel.firstResponder === searchField || (editor != nil && panel.firstResponder === editor) {
            return
        }
        panel.makeFirstResponder(searchField)
        searchField.refreshTextColor()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if sender === localPreview {
            closeLocalPreview()
            return false
        }
        if !(sender is SearchPanel) { return true }
        dismissSearch()
        return false
    }

    @objc func dismissSearch() { dismissPanel(forPaste: false) }

    private func dismissPanel(forPaste: Bool) {
        guard searchPresented else { return }
        if !clipboard.pendingDeletion.isEmpty { clipboard.finishDeletion(confirm: false) }
        clipboardCopyTask?.cancel()
        clipboardCopyTask = nil
        clipboardEditSaveTask?.cancel()
        clipboardEditSaveTask = nil
        geometryController.flushPendingSaveIfNeeded(for: panel, isPresented: searchPresented)
        searchPresentationGeneration &+= 1
        let dismissGeneration = searchPresentationGeneration
        browsingHistory = false
        searchPresented = false
        model.setSearchPresented(false)
        windowManagement.issue = nil
        panel.browsing = false
        localPreview?.close()
        translation.setCommand(nil)
        resetInlinePreview(clearPin: true)
        commands.closeDefinition()
        if commands.visibleExecution != nil { commands.cancelExecution() }
        commands.update(.search, raw: "", catalog: catalog)
        commands.matchExecutables([], in: model, resetSelection: true)
        cancelEnrichedClipboardSearch()
        commands.resetClipboardInteractionState()
        commands.updateClipboard([])
        literalCommand = nil
        contextActions.close()
        lastFrontmostSnapshot = nil
        deepSelectionRequestedGeneration = 0
        deepSelectionAutoTranslateGeneration = 0
        model.setFileDialogContext(nil, finderFolders: [])
        model.setActiveContext(nil)
        model.clearFileSelection()
        // Release the field editor first so an earlier composition cannot be restored on reopen.
        panel.makeFirstResponder(nil)
        searchField.stringValue = ""
        applicationIcons.cancelPending()
        model.clear()
        updateHeaderScopeUI()
        let allowDeactivate = !isSmokeRun
        geometryController.dismiss(
            panel,
            instant: forPaste || isSmokeRun,
            isStillDismissed: { [weak self] in
                guard let self else { return false }
                return !self.searchPresented && self.searchPresentationGeneration == dismissGeneration
            },
            afterOrderOut: { [weak self] in
                if let self {
                    let metrics = self.model.panelLayoutMetrics
                    self.geometryController.resetHiddenPanelToCompactSize(
                        CGSize(width: metrics.defaultWidth,
                               height: metrics.headerHeight + metrics.footerHeight),
                        on: self.panel
                    )
                }
                if allowDeactivate, NSApp.isActive, !NSApp.windows.contains(where: { $0.isVisible && $0.canBecomeKey }) {
                    NSApp.deactivate()
                }
            }
        )
    }

    @objc func startBackgroundIndex() {
        guard model.fileIndexingEnabled else { return }
        if model.indexPhase == .ready, model.watchState == .needsSetup, model.savedScope == nil, !model.scopePending {
            presentSettings(page: .index)
            return
        }
        model.applyScope(model.settingsScope)
    }

    func controlTextDidChange(_ notification: Notification) {
        panel.browsing = false
        searchFieldAction()
    }

    private var searchText: String {
        (searchField.currentEditor() as? NSTextView)?.string ?? searchField.stringValue
    }

    @objc private func searchFieldAction() {
        let text = searchText
        if text != commands.raw, windowManagement.issue != nil { windowManagement.issue = nil }
        if (searchField.currentEditor() as? NSTextView)?.hasMarkedText() == true {
            if text != commands.raw {
                if commands.answer == .loading { commands.invalidateAnswer() }
                if translation.activity == .translating { translation.cancel() }
            }
            return
        }
        if literalCommand != text { literalCommand = nil }
        let previousState = panelState
        let previousCommand = commands.resolution
        let priorRaw = commands.raw
        if commands.visibleExecution != nil {
            if priorRaw == text { return }
            commands.cancelExecution()
        }
        if commands.definition != nil {
            if priorRaw == text { return }
            commands.closeDefinition()
        }
        let inDirectoryScope = model.activeScopedDirectory != nil
        let routed = browsingHistory
            ? CommandRouter.Resolution(command: .clipboard(text), translationCommand: nil, preservesDirectoryScope: false)
            : CommandRouter.resolve(
                raw: text,
                literalCommand: literalCommand,
                inDirectoryScope: inDirectoryScope,
                activeContext: model.activeContext,
                catalog: catalog
            )
        let next = routed.command
        let translationCommand = routed.translationCommand
        if priorRaw != text || previousCommand != next {
            contextActions.close()
            resetInlinePreview(clearPin: true)
        }
        if previousCommand != next, case .window = next {
            geometryController.setActiveDisplayPortrait(
                windowManagement.activeDisplayIsPortrait(for: windowManagement.targetPID)
            )
        }
        commands.update(next, raw: text, catalog: catalog)
        if priorRaw != text || previousCommand != next {
            commands.matchExecutables(executableActions, in: model, resetSelection: true)
            if case .window = next {
                commands.updateWindowActions(isPortrait: geometryController.activeDisplayIsPortrait, resetSelection: true)
            } else if case .window = previousCommand {
                commands.updateWindowActions(isPortrait: geometryController.activeDisplayIsPortrait, resetSelection: true)
            }
            if case .browserTabs = next {
                model.browserTabService.refreshExplicitIfNeeded { [weak self] in
                    guard let self, self.commands.isBrowserTabCommand else { return }
                    self.commands.updateBrowserTabs(from: self.model.browserTabService)
                    self.updateSearchPresentation()
                }
                commands.updateBrowserTabs(from: model.browserTabService, resetSelection: true)
            }
        }
        translation.setCommand(translationCommand)
        if model.activeContext == nil && model.activeFileDialog == nil {
            let needsSelectionRetry: Bool = {
                if let tc = translationCommand, tc.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return true
                }
                if case .missingArgument(let id) = next, id == "qa" {
                    return true
                }
                return false
            }()
            if needsSelectionRetry {
                triggerOnDemandDeepSelectionRetry()
            }
        }
        if previousCommand != next {
            if commands.isClipboardCommand {
                clipboard.loadHistory()
                imageSearch.ensureStatus()
            }
            commands.updateClipboard(clipboard.items, resetSelection: true)
            if commands.isClipboardCommand {
                scheduleEnrichedClipboardSearch()
            } else {
                cancelEnrichedClipboardSearch()
            }
        }
        model.applyImageOrSearchCommand(
            next,
            rawText: text,
            previousCommand: previousCommand,
            imageSearch: imageSearch,
            preserveDirectoryScope: routed.preservesDirectoryScope
        )
        if panelState != previousState || priorRaw != text || previousCommand != next {
            updateSearchPresentation()
        }
    }

    private func searchCommandAsFiles() {
        browsingHistory = false
        literalCommand = searchText
        searchFieldAction()
        focusSearch()
    }

    private func activateCommand() {
        guard searchPresented, searchText == commands.raw,
              (panel.firstResponder as? NSTextView)?.hasMarkedText() != true else { return }
        switch commands.resolution {
        case .discovery:
            guard let item = commands.selectedEntry, item.keyword != "?",
                  let editor = searchField.currentEditor() as? NSTextView else { return }
            editor.insertText(item.fillText, replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        case .clipboard:
            if commands.isEditingClipboard { return }
            if let id = commands.clipboardSelection { copyClipboardItem(id) }
        case .missingArgument(let id) where id == "qa":
            let scope = model.activeScopedDirectory
            dismissSearch()
            agentWindow.show(workspace: scope)
        case .question(let question):
            if case .answer(let output) = commands.answer {
                if ClipboardManager.writeInternalString(output, to: targetPasteboard) {
                    commands.noteCopied()
                    emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: output))
                }
            } else if commands.answer != .loading, translation.resolvedProviderCredentials() != nil {
                selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
                let scopeDir = model.activeScopedDirectory
                let selectedFiles = model.activeContext?.filePaths ?? []
                let selectedText = model.activeContext?.textPayload
                let launchAgent: (RagContextPayload?) -> Void = { [weak self] rag in
                    guard let self else { return }
                    let ctx = AgentContextPayload(
                        selectedText: selectedText,
                        scopeDir: scopeDir,
                        selectedFiles: selectedFiles,
                        ragCitations: rag?.citations ?? [],
                        groundedContext: rag?.prompt_context.isEmpty == false ? rag?.prompt_context : nil
                    )
                    self.commands.beginAgentQuickAnswer()
                    _ = self.agentStore.startLauncherQuickRun(
                        prompt: question,
                        context: ctx,
                        onDelta: { [weak self] delta in self?.commands.appendAgentDelta(delta) },
                        onCitations: { [weak self] cites in self?.commands.setAgentCitations(cites) },
                        onToolHint: { [weak self] hint in self?.commands.setAgentToolHint(hint) },
                        onFinished: { [weak self] answer, transient, cancelled in
                            self?.commands.finishAgentQuickAnswer(answer, transient: transient, cancelled: cancelled)
                        },
                        onError: { [weak self] _ in
                            self?.commands.failAgentQuickAnswer()
                        }
                    )
                }
                if scopeDir != nil || !selectedFiles.isEmpty {
                    let expectedRaw = commands.raw
                    engine.retrieveRagContext(query: question, scopeDir: scopeDir, files: selectedFiles) { [weak self] rag in
                        guard let self, self.searchPresented, self.commands.raw == expectedRaw else { return }
                        let emptyNotice: String?
                        if rag?.citations.isEmpty != false {
                            let skipped = rag?.skipped_cloud ?? 0
                            emptyNotice = skipped > 0
                                ? L10n.t("rag.no_local_sources_cloud", ["count": "\(skipped)"])
                                : L10n.t("rag.no_local_sources")
                        } else {
                            emptyNotice = nil
                        }
                        self.commands.setRagContext(rag, query: question, emptyNotice: emptyNotice)
                        launchAgent(rag)
                    }
                } else {
                    commands.setRagContext(nil, query: question)
                    launchAgent(nil)
                }
            }
        case .web(_, _, let url):
            #if LUMEN_SMOKE
            if let smoke {
                selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
                smoke.dispatchedQuicklinks.append(url)
                dismissSearch()
                return
            }
            #endif
            if NSWorkspace.shared.open(url) {
                selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
                dismissSearch()
            } else { commands.recordWebFailure() }
        default: break
        }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        guard control === searchField, !textView.hasMarkedText() else { return false }
        switch commandSelector {
        case #selector(NSResponder.moveUp(_:)): moveCurrentSelection(-1)
        case #selector(NSResponder.moveDown(_:)): moveCurrentSelection(1)
        case #selector(NSResponder.scrollPageUp(_:)), #selector(NSResponder.pageUp(_:)):
            _ = handleListNavigation(.page(-1))
        case #selector(NSResponder.scrollPageDown(_:)), #selector(NSResponder.pageDown(_:)):
            _ = handleListNavigation(.page(1))
        case #selector(NSResponder.scrollToBeginningOfDocument(_:)),
             #selector(NSResponder.moveToBeginningOfDocument(_:)):
            _ = handleListNavigation(.home)
        case #selector(NSResponder.scrollToEndOfDocument(_:)),
             #selector(NSResponder.moveToEndOfDocument(_:)):
            _ = handleListNavigation(.end)
        case #selector(NSResponder.moveLeft(_:)):
            if handleContextMenuLeftArrow() { return true }
            panel.browsing = false
            return false
        case #selector(NSResponder.moveRight(_:)):
            if contextActions.isOpen { return true }
            if PanelGeometry.shouldOpenContextMenuOnRightArrow(
                isContextMenuOpen: false,
                hasMarkedText: textView.hasMarkedText(),
                selectedRange: textView.selectedRange(),
                utf16Length: (textView.string as NSString).length,
                isBrowsing: panel.browsing,
                hasEligibleTarget: hasRightArrowContextMenuTarget()
            ), openContextActionsForRightArrow() {
                return true
            }
            panel.browsing = false
            return false
        case #selector(NSResponder.insertTab(_:)):
            handleTabCompletion(in: textView)
        case #selector(NSResponder.insertBacktab(_:)):
            _ = handleShiftTabNavigation()
        case #selector(NSResponder.deleteBackward(_:)):
            if contextActions.isOpen { return true }
            guard searchText.isEmpty, panelState.mode == .search, model.popDirectoryScope() else { return false }
            panel.browsing = false
            updatePresentation()
            return true
        case #selector(NSResponder.insertNewline(_:)):
            if commands.isEditingClipboard { return true }
            if NSApp.currentEvent?.modifierFlags.contains(.command) == true {
                if case .question = commands.resolution {
                    escalateOrOpenAgentWindow()
                    return true
                }
                if case .missingArgument(let id) = commands.resolution, id == "qa" {
                    escalateOrOpenAgentWindow()
                    return true
                }
            }
            searchFieldAction()
            openSelection()
        case #selector(NSResponder.cancelOperation(_:)): cancelCurrentPanelAction()
        default: return false
        }
        return true
    }

    private func enterDirectoryScope(_ path: String, in textView: NSTextView? = nil) {
        panel.browsing = false
        model.pushDirectoryScope(path)
        if let editor = textView ?? (searchField.currentEditor() as? NSTextView) {
            editor.string = ""
        }
        searchField.stringValue = ""
        literalCommand = nil
        searchFieldAction()
        updatePresentation()
        focusSearch()
    }

    private func clearDirectoryScopeFromChip() {
        panel.browsing = false
        model.clearDirectoryScope()
        updatePresentation()
        focusSearch()
    }

    private func dismissFileDialogQuickSwitch() {
        model.clearFileDialogContext()
        updatePresentation()
        focusSearch()
    }

    private func dismissSelectionContext() {
        selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
        model.setActiveContext(nil)
        searchFieldAction()
        updatePresentation()
        if searchField.currentEditor() == nil || panel.firstResponder !== searchField.currentEditor() {
            focusSearch()
        }
    }

    func applyFilterHintCompletion(_ replacement: String) {
        panel.browsing = false
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.string = replacement
            editor.setSelectedRange(NSRange(location: replacement.utf16.count, length: 0))
        }
        searchField.stringValue = replacement
        literalCommand = nil
        searchFieldAction()
        updatePresentation()
        focusSearch()
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.setSelectedRange(NSRange(location: replacement.utf16.count, length: 0))
        }
    }

    private func activeClipboardFilterHints(for raw: String? = nil) -> [QueryFilterHint] {
        guard commands.isClipboardCommand, !commands.isEditingClipboard else { return [] }
        return ClipboardItem.suggestFilterHints(
            for: raw ?? commands.raw,
            recentApps: clipboard.recentSourceAppNames,
            chinese: model.zh
        )
    }

    private func handleTabCompletion(in textView: NSTextView?) {
        let state = panelState
        if state.mode == .commandCard, commands.resolution == .discovery,
           let item = commands.selectedEntry, item.keyword != "?" {
            applyFilterHintCompletion(item.fillText)
            return
        }
        if case .contextMenu = state.overlay { return }
        let raw = textView?.string ?? searchText
        if state.mode == .clipboard {
            guard !commands.isEditingClipboard else { return }
            let trimmed = raw.lowercased()
            if !browsingHistory && (trimmed == "cb" || trimmed == "clip") && !raw.contains(where: \.isWhitespace) {
                applyFilterHintCompletion(trimmed + " ")
                return
            }
            if state.overlay == .none,
               let first = activeClipboardFilterHints(for: raw).first {
                applyFilterHintCompletion(first.replacement)
                return
            }
            cycleClipboardFilter(delta: 1)
            return
        }
        if case .translation(let command) = state.mode {
            if !raw.isEmpty, command.text.isEmpty,
               !raw.contains(where: { $0.isWhitespace || $0 == "/" || $0 == "\\" }) {
                let completed = raw.allSatisfy(\.isASCII) ? raw.lowercased() + " " : raw + " "
                applyFilterHintCompletion(completed)
            }
            return
        }
        guard state.mode == .search || state.mode == .clipboard else { return }
        let selectedFolder: String? = {
            guard state.mode == .search, let selected = model.selectedResult else { return nil }
            switch selected {
            case .file(let hit) where hit.kind == "directory" && !hit.name.lowercased().hasSuffix(".app"):
                return hit.path
            case .finderFolder(let folder):
                return folder.path
            case .shortcut(let shortcut):
                if case .folder(let path) = shortcut.target { return path }
                return nil
            default:
                return nil
            }
        }()
        if state.mode == .search,
           state.overlay == .none,
           let hints = QueryFilterHints.suggestions(for: raw),
           let first = hints.first {
            let trailing = raw.split(whereSeparator: \.isWhitespace).last.map(String.init)?.lowercased() ?? ""
            let isExplicit = trailing.contains(":") || trailing.contains("：") || raw.contains(where: \.isWhitespace) || trailing.count >= 2 || selectedFolder == nil
            let isExactCommand = !raw.contains(where: \.isWhitespace) && catalog.entries.contains(where: { $0.keyword != "?" && $0.keyword == trailing })
            if isExplicit && !isExactCommand {
                applyFilterHintCompletion(first.replacement)
                return
            }
        }
        if model.activeScopedDirectory != nil {
            if let folder = selectedFolder {
                enterDirectoryScope(folder, in: textView)
            }
            return
        }
        if panel.browsing, let folder = selectedFolder {
            enterDirectoryScope(folder, in: textView)
            return
        }
        if !raw.isEmpty, !raw.contains(where: { $0.isWhitespace || $0 == "/" || $0 == "\\" }) {
            let lower = raw.lowercased()
            let keywords = catalog.entries.map(\.keyword).filter { $0 != "?" }
            if let exact = keywords.first(where: { $0 == lower }) {
                applyFilterHintCompletion(exact + " ")
                return
            }
            if state.mode == .clipboard && lower == "clip" {
                applyFilterHintCompletion("clip ")
                return
            }
            if state.mode == .search,
               let folderShortcut = model.shortcuts.folderShortcut(forAlias: raw),
               case .folder(let folderPath) = folderShortcut.target {
                enterDirectoryScope(folderPath, in: textView)
                return
            }
            if lower.count >= 2 || selectedFolder == nil,
               let prefix = keywords.first(where: { $0.hasPrefix(lower) }) {
                applyFilterHintCompletion(prefix + " ")
                return
            }
        }
        if let folder = selectedFolder {
            enterDirectoryScope(folder, in: textView)
        }
    }

    func selectRow(_ result: LauncherResult, doubleClick: Bool) {
        if panelState.mode == .window, case .action(let action) = result {
            commands.chooseWindowAction(action.id)
            updateSearchPresentation()
            if doubleClick { open(result) }
            return
        }
        if panelState.mode == .browserTabs, case .browserTab(let tab) = result {
            commands.chooseBrowserTab(tab.id)
            updateSearchPresentation()
            if doubleClick { open(result) }
            return
        }
        if case .file(let hit) = result {
            model.setFileSelectionAnchor(hit.path)
        }
        panel.browsing = true
        model.selectRowByUser(result.id)
        updateSearchPresentation()
        if doubleClick { open(result) }
    }

    func selectFileRow(_ hit: SearchHit, modifiers: NSEvent.ModifierFlags) {
        guard panelState.mode == .search else { return }
        panel.browsing = true
        if modifiers.contains(.command) {
            model.toggleFileSelection(hit.path, updateAnchor: true)
        } else if modifiers.contains(.shift) {
            model.selectFileRange(to: hit.path)
        } else {
            model.setFileSelectionAnchor(hit.path)
        }
        model.selectRowByUser(LauncherResult.file(hit).id)
        updateSearchPresentation()
    }

    private func performBrowserTabAction(_ action: BrowserTabQuickAction, on tab: BrowserTabItem) {
        switch action {
        case .activate:
            activateBrowserTab(tab)
        case .copyURL:
            guard !tab.url.isEmpty else { return }
            copyTextAndDismiss(tab.url)
        case .copyMarkdown:
            guard !tab.url.isEmpty else { return }
            let md = BrowserTabService.formatMarkdownLink(title: tab.title, url: tab.url)
            copyTextAndDismiss(md)
        case .close:
            closeBrowserTab(tab)
        }
    }

    private static let listPageStep = 8

    @discardableResult
    private func handleListNavigation(_ nav: PanelListNavigation) -> Bool {
        let delta: Int
        switch nav {
        case .step(let d): delta = d
        case .page(let pages): delta = pages * Self.listPageStep
        case .home: delta = -1_000_000
        case .end: delta = 1_000_000
        }
        let state = panelState
        switch (state.mode, state.overlay) {
        case (.scriptOutput, _), (.translation, _), (.imageSetup, _), (.definition, _):
            return false
        case (.commandCard, _):
            guard commands.resolution == .discovery, !commands.entries.isEmpty else { return false }
            commands.move(delta)
            return true
        case (.clipboard, .contextMenu), (.browserTabs, .contextMenu), (.search, .contextMenu):
            guard !contextActions.items.isEmpty else { return false }
            contextActions.move(delta)
            return true
        case (.clipboard, _):
            guard !commands.isEditingClipboard, !commands.clipboardRows.isEmpty else { return false }
            panel.browsing = true
            commands.moveClipboard(delta)
            return true
        case (.window, _):
            guard !commands.windowRows.isEmpty else { return false }
            commands.moveWindowSelection(delta)
            return true
        case (.browserTabs, _):
            guard !commands.browserTabRows.isEmpty else { return false }
            commands.moveBrowserTabSelection(delta)
            return true
        case (.search, _):
            guard !model.visibleResults.isEmpty else { return false }
            panel.browsing = true
            model.moveSelection(delta)
            updateSearchPresentation()
            return true
        }
    }

    private func moveCurrentSelection(_ delta: Int) {
        _ = handleListNavigation(.step(delta))
    }

    @discardableResult
    private func resetInlinePreview(clearPin: Bool) -> Bool {
        inlinePreviewFollowTask?.cancel()
        inlinePreviewFollowTask = nil
        return inlinePreview.close(clearPin: clearPin)
    }

    @discardableResult func closeInlinePreview() -> Bool {
        let hadPin = inlinePreview.isPinned
        let closed = resetInlinePreview(clearPin: true)
        guard closed || hadPin else { return false }
        updatePresentation()
        return true
    }

    private func clearSearchField() {
        panel.browsing = false
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.string = ""
        }
        searchField.stringValue = ""
        searchFieldAction()
        focusSearch()
    }

    private func cancelCurrentPanelAction() {
        let state = panelState
        switch state.overlay {
        case .localQuickLook:
            closeLocalPreview()
            return
        case .contextMenu:
            if !navigateContextActionsBack() {
                contextActions.close()
                updatePresentation()
            }
            return
        case .inlinePreview, .inlinePreviewStandby:
            closeInlinePreview()
            return
        case .none:
            break
        }
        switch state.mode {
        case .scriptOutput:
            closeExecutionCard()
            return
        case .definition:
            closeDefinitionCard()
            return
        case .commandCard:
            if commands.answer == .loading {
                commands.invalidateAnswer()
                return
            }
        case .translation:
            if translation.activity == .translating {
                translation.cancel()
                return
            }
        case .clipboard:
            if commands.isEditingClipboard {
                commands.cancelClipboardEdit()
                focusSearch()
                return
            }
            if commands.clipboardMultiSelect || commands.clipboardSelectedIDs.count > 1 {
                commands.exitClipboardMultiSelect()
                return
            }
        case .imageSetup, .window, .browserTabs, .search:
            break
        }
        if !searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            clearSearchField()
        } else if model.activeScopedDirectory != nil {
            panel.browsing = false
            model.clearDirectoryScope()
            updatePresentation()
            focusSearch()
        } else if model.fileSortOrder.isExplicit {
            panel.browsing = false
            model.setFileSortOrder(.relevance)
            updatePresentation()
            focusSearch()
        } else {
            dismissSearch()
        }
    }

    private func cancelPendingPasteActivation() {
        pasteActivation = nil
        pasteActivationTimeout?.cancel()
        pasteActivationTimeout = nil
    }

    private func copyClipboardItem(_ id: Int64, reopen: Bool = false) {
        guard searchPresented, commands.isClipboardCommand, commands.clipboardSelection == id else { return }
        let clips = commands.selectedClips
        guard case .clipboard(let filter) = commands.resolution, !clips.isEmpty else { return }
        let presentation = searchPresentationGeneration
        let expectedGeneration = clipboard.clearGeneration
        let ids = Set(clips.map(\.id))
        clipboardCopyTask?.cancel()
        clipboardCopyToken &+= 1
        let token = clipboardCopyToken
        clipboardCopyTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer {
                if self.clipboardCopyToken == token {
                    self.clipboardCopyTask = nil
                }
            }
            let copied = await self.clipboard.copySelection(clips)
            guard !Task.isCancelled,
                  copied,
                  self.searchPresented,
                  self.searchPresentationGeneration == presentation,
                  self.clipboard.clearGeneration == expectedGeneration,
                  self.commands.isClipboardCommand else { return }
            guard reopen else { self.dismissAndPaste(historyIDs: ids); return }
            self.dismissAndPaste(historyIDs: ids) { [weak self] in
                guard let self, !self.searchPresented else { return }
                self.showClipboardSearch()
                if !filter.isEmpty { self.setSearchFieldAndRoute(filter) }
                self.commands.restoreClipboardSelection(ids, focus: id)
            }
        }
    }

    private func emitClipboardFeedback(_ action: ClipboardFeedbackAction, key: String) {
        guard clipboard.feedbackSoundEnabled || clipboard.feedbackHUDEnabled else { return }
        _ = clipboardFeedback.trigger(
            action,
            key: key,
            soundEnabled: clipboard.feedbackSoundEnabled,
            hudEnabled: clipboard.feedbackHUDEnabled,
            chinese: model.zh
        )
    }

    private func dismissAndPaste(historyIDs: Set<Int64> = [], afterPaste: (() -> Void)? = nil) {
        // A replacement build may have lost Accessibility access. Keep the
        // selection and offer a manual paste instead of silently closing.
        windowManagement.refreshTrust()
        if !historyIDs.isEmpty && windowManagement.isTrusted != true {
            contextActions.close()
            windowManagement.issue = .permissionRequired
            emitClipboardFeedback(.copied, key: "clip-copy:\(historyIDs.sorted())")
            return
        }
        let pid = lastFrontmostSnapshot?.pid
        dismissPanel(forPaste: true)
        let generation = searchPresentationGeneration
        let board = targetPasteboard
        let change = board.changeCount
        let target = pid.flatMap { NSRunningApplication(processIdentifier: $0) }
        let pasteKey = "paste:\(change)"

        func paste() {
            guard let afterPaste else {
                #if LUMEN_SMOKE
                if let smoke {
                    smoke.pasteIntoPreviousAppCount += 1
                    clipboard.notePasted(historyIDs)
                    emitClipboardFeedback(.pasted, key: pasteKey)
                    return
                }
                #endif
                guard let target, target.isActive, board.changeCount == change else { return }
                if Self.postPaste(to: target.processIdentifier) {
                    clipboard.notePasted(historyIDs)
                    emitClipboardFeedback(.pasted, key: pasteKey)
                }
                return
            }
            // The nonactivating panel still takes keyboard focus when it returns.
            // Finish the target's Paste action before making the panel key again.
            Task { @MainActor [weak self] in
                guard let self, self.searchPresentationGeneration == generation,
                      board.changeCount == change else { return }
                #if LUMEN_SMOKE
                if let smoke {
                    smoke.historyVisibleAtPaste = self.searchPresented
                    guard smoke.pasteReceiver.readSelection(from: board, type: .string) else { return }
                    smoke.pasteIntoPreviousAppCount += 1
                    self.clipboard.notePasted(historyIDs)
                    self.emitClipboardFeedback(.pasted, key: pasteKey)
                }
                #endif
                if let target, !self.isSmokeRun {
                    if await self.pasteBeforeReturning(to: target, generation: generation, change: change) {
                        self.clipboard.notePasted(historyIDs)
                        self.emitClipboardFeedback(.pasted, key: pasteKey)
                    }
                    guard target.isActive else { return }
                }
                guard self.searchPresentationGeneration == generation else { return }
                afterPaste()
            }
        }
        #if LUMEN_SMOKE
        if smoke != nil { paste(); return }
        #endif
        guard let target, windowManagement.isTrusted == true else {
            emitClipboardFeedback(.copied, key: "clip-fallback:\(change)")
            return
        }
        if target.isActive { paste(); return }
        cancelPendingPasteActivation()
        let targetPID = target.processIdentifier
        pasteActivation = NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didActivateApplicationNotification)
            .filter { ($0.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.processIdentifier == targetPID }
            .first()
            .sink { [weak self] _ in
                self?.cancelPendingPasteActivation()
                paste()
            }
        let timeout = DispatchWorkItem { [weak self] in
            self?.cancelPendingPasteActivation()
        }
        pasteActivationTimeout = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(1500), execute: timeout)
        if !target.activate() { cancelPendingPasteActivation() }
    }

    private func pasteBeforeReturning(to target: NSRunningApplication, generation: UInt64, change: Int) async -> Bool {
        let pid = target.processIdentifier
        let command = await Task.detached(priority: .userInitiated) {
            LiveSelectionAXSystemBridge().pasteMenuItem(for: pid)
        }.value
        guard target.isActive, searchPresentationGeneration == generation,
              targetPasteboard.changeCount == change else { return false }
        if let command {
            let result = await Task.detached(priority: .userInitiated) {
                guard let item = command.axElement else { return AXError.invalidUIElement }
                return AXUIElementPerformAction(item, kAXPressAction as CFString)
            }.value
            // A timeout may mean the app already accepted the action. Never paste twice.
            if result == .success || result == .cannotComplete { return result == .success }
        }
        guard target.isActive, searchPresentationGeneration == generation,
              targetPasteboard.changeCount == change else { return false }
        let sent = Self.postPaste(to: pid)
        try? await Task.sleep(for: .milliseconds(60))
        return sent
    }

    private static func postPaste(to pid: pid_t) -> Bool {
        guard let source = CGEventSource(stateID: .privateState),
              let down = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: false) else { return false }
        down.flags = .maskCommand
        up.flags = .maskCommand
        down.postToPid(pid)
        up.postToPid(pid)
        return true
    }

    private func deleteSelectedClips() {
        let ids = commands.effectiveSelectedClipIDs
        guard !ids.isEmpty else { return }
        closeLocalPreview()
        clipboard.requestDeletion(ids)
    }

    private func showClipboardActions() {
        guard let clip = commands.selectedClipboardItem else { return }
        var items: [ContextActions.Item] = [
            .init(id: "copy-clip", title: model.t("粘贴", "Paste"), symbol: "doc.on.doc") { [weak self] in
                self?.copyClipboardItem(clip.id)
            },
            .init(id: "pin-clip", title: clip.pinned ? model.t("取消固定", "Unpin") : model.t("固定", "Pin"),
                  symbol: clip.pinned ? "pin.slash" : "pin") { [weak self] in self?.clipboard.togglePin(id: clip.id) },
            .init(id: "delete-clip", title: model.t("删除", "Delete"), symbol: "trash") { [weak self] in
                self?.deleteSelectedClips()
            }
        ]
        if let text = clip.text {
            items.append(.init(id: "save-as-snippet", title: model.t("存为短语…", "Save as Snippet…"),
                               symbol: "text.badge.plus") { [weak self] in
                self?.openSnippetsSettings(prefill: text)
            })
        } else if clip.isImage {
            items.append(.init(
                id: "ocr-clip",
                title: model.tr("clipboard.action.ocr"),
                symbol: "text.viewfinder"
            ) { [weak self] in
                guard let self else { return }
                Task { @MainActor [weak self] in
                    _ = await self?.extractAndCopyClipboardImageOCR(clip)
                }
            })
        }
        let activeClipSort = commands.clipboardEffectiveSort
        let clipSortTitle: String
        if activeClipSort != .relevance {
            let activeLabel = clipboardSortMenuTitle(for: activeClipSort)
            let label = model.tr("sort.label", fallbackChinese: "排序", fallbackEnglish: "Sort")
            clipSortTitle = model.zh ? "\(label)：\(activeLabel)…" : "\(label): \(activeLabel)…"
        } else {
            clipSortTitle = model.tr("sort.menu_ellipsis", fallbackChinese: "排序方式…", fallbackEnglish: "Sort Results…")
        }
        items.append(.init(
            id: "sort-clipboard",
            title: clipSortTitle,
            symbol: "arrow.up.arrow.down"
        ) { [weak self] in
            self?.showClipboardSortActions()
        })
        showContextActions(items)
    }

    @discardableResult
    private func extractAndCopyClipboardImageOCR(_ clip: ClipboardItem) async -> ClipboardImageOCR.Outcome {
        guard clip.isImage else { return .failed }
        let outcome = await clipboard.extractTextFromImage(id: clip.id)
        switch outcome {
        case .text(let extracted):
            if ClipboardManager.writeInternalString(extracted, to: targetPasteboard) {
                _ = clipboardFeedback.trigger(
                    .copied,
                    key: "ocr:\(clip.id):\(ClipboardManager.feedbackKey(forText: extracted))",
                    soundEnabled: clipboard.feedbackSoundEnabled,
                    hudEnabled: clipboard.feedbackHUDEnabled,
                    chinese: model.zh,
                    customStatusText: model.tr("clipboard.ocr.success")
                )
            }
        case .empty:
            _ = clipboardFeedback.trigger(
                .copied,
                key: "ocr-empty:\(clip.id)",
                soundEnabled: false,
                hudEnabled: clipboard.feedbackHUDEnabled,
                chinese: model.zh,
                customStatusText: model.tr("clipboard.ocr.empty"),
                customSymbolName: "text.viewfinder"
            )
        case .failed:
            _ = clipboardFeedback.trigger(
                .copied,
                key: "ocr-failed:\(clip.id)",
                soundEnabled: false,
                hudEnabled: clipboard.feedbackHUDEnabled,
                chinese: model.zh,
                customStatusText: model.tr("clipboard.ocr.failed"),
                customSymbolName: "exclamationmark.triangle.fill"
            )
        }
        return outcome
    }

    private func showContextActions(_ items: [ContextActions.Item], onBack: (() -> Void)? = nil) {
        contextActionsBackAction = onBack
        contextActions.show(items)
    }

    @discardableResult
    private func navigateContextActionsBack() -> Bool {
        guard contextActions.isOpen, let back = contextActionsBackAction else { return false }
        back()
        updatePresentation()
        return true
    }

    private func handleContextMenuLeftArrow() -> Bool {
        guard contextActions.isOpen else { return false }
        if !navigateContextActionsBack() {
            contextActions.close()
            updatePresentation()
        }
        return true
    }

    private func hasRightArrowContextMenuTarget() -> Bool {
        guard !commands.isEditingClipboard else { return false }
        switch panelState.mode {
        case .search:
            return model.selectedResult != nil
        case .clipboard:
            return commands.selectedClipboardItem != nil || !commands.selectedClips.isEmpty
        case .browserTabs:
            return commands.selectedBrowserTab != nil
        case .scriptOutput, .translation, .imageSetup, .window, .commandCard, .definition:
            return false
        }
    }

    @discardableResult
    private func openContextActionsForRightArrow() -> Bool {
        guard !contextActions.isOpen, hasRightArrowContextMenuTarget() else { return false }
        switch panelState.mode {
        case .search:
            showSearchContextActions()
        case .clipboard:
            showClipboardActions()
        case .browserTabs:
            showBrowserTabContextActions()
        case .scriptOutput, .translation, .imageSetup, .window, .commandCard, .definition:
            return false
        }
        guard contextActions.isOpen else { return false }
        updatePresentation()
        return true
    }

    private func handleRightArrowKey() -> Bool {
        if contextActions.isOpen { return true }
        guard hasRightArrowContextMenuTarget() else { return false }
        if let editor = searchField.currentEditor() as? NSTextView, panel.firstResponder === editor {
            guard PanelGeometry.shouldOpenContextMenuOnRightArrow(
                isContextMenuOpen: false,
                hasMarkedText: editor.hasMarkedText(),
                selectedRange: editor.selectedRange(),
                utf16Length: (editor.string as NSString).length,
                isBrowsing: panel.browsing,
                hasEligibleTarget: true
            ) else {
                return false
            }
            return openContextActionsForRightArrow()
        }
        guard panel.browsing else { return false }
        return openContextActionsForRightArrow()
    }

    private func toggleContextActions() {
        let state = panelState
        if case .contextMenu = state.overlay {
            contextActions.close()
            updatePresentation()
            return
        }
        switch state.mode {
        case .clipboard:
            showClipboardActions()
        case .browserTabs:
            showBrowserTabContextActions()
        case .search:
            showSearchContextActions()
        case .scriptOutput, .translation, .imageSetup, .window, .commandCard, .definition:
            break
        }
    }

    private func showBrowserTabContextActions() {
        guard let tab = commands.selectedBrowserTab else { return }
        let items = browserTabContextItems(for: tab, requireSelectedInSearch: false)
        guard !items.isEmpty else { return }
        showContextActions(items)
    }

    private func browserTabContextItems(for tab: BrowserTabItem, requireSelectedInSearch: Bool) -> [ContextActions.Item] {
        let rowID = LauncherResult.browserTab(tab).id
        func tabItem(_ id: String, _ titleKey: String, _ symbol: String, _ callback: @escaping () -> Void) -> ContextActions.Item {
            .init(id: id, title: model.tr(titleKey), symbol: symbol) { [weak self] in
                guard let self else { return }
                if requireSelectedInSearch, self.panelState.mode == .search, self.model.selectedResult?.id != rowID {
                    return
                }
                callback()
            }
        }
        var actions: [ContextActions.Item] = [
            tabItem("activate-tab", "tab.action.activate", "return") { [weak self] in
                self?.activateBrowserTab(tab)
            },
            tabItem("close-tab", "tab.action.close", "xmark.circle") { [weak self] in
                self?.closeBrowserTab(tab)
            },
        ]
        if !tab.url.isEmpty {
            actions.append(tabItem("copy-tab-url", "tab.action.copy_url", "link") { [weak self] in
                self?.copyTextAndDismiss(tab.url)
            })
            actions.append(tabItem("copy-tab-markdown", "tab.action.copy_markdown", "doc.on.doc") { [weak self] in
                let md = BrowserTabService.formatMarkdownLink(title: tab.title, url: tab.url)
                self?.copyTextAndDismiss(md)
            })
        }
        return actions
    }

    private func activateBrowserTab(_ tab: BrowserTabItem) {
        contextActions.close()
        dismissSearch()
        Task { @MainActor [weak self] in
            guard let self else { return }
            let ok = await self.model.browserTabService.activateTab(tab)
            if !ok, let url = URL(string: tab.url),
               let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme) {
                _ = NSWorkspace.shared.open(url)
            }
        }
    }

    private func closeBrowserTab(_ tab: BrowserTabItem) {
        contextActions.close()
        Task { @MainActor [weak self] in
            guard let self else { return }
            _ = await self.model.browserTabService.closeTab(tab)
            if self.commands.isBrowserTabCommand {
                self.commands.updateBrowserTabs(from: self.model.browserTabService)
            }
            self.updateSearchPresentation()
        }
    }

    nonisolated private static let linkedMediaExtensions = ["mp4", "mov", "m4v", "mkv", "m4a", "mp3", "wav", "flac"]

    nonisolated static func linkedMediaURL(forSubtitlePath path: String) -> URL? {
        let url = URL(fileURLWithPath: path)
        let ext = url.pathExtension.lowercased()
        guard ext == "srt" || ext == "vtt" else { return nil }
        let stem = url.deletingPathExtension()
        guard !stem.lastPathComponent.isEmpty else { return nil }
        return withNoDatalessMaterialization { () -> URL? in
            for mediaExt in linkedMediaExtensions {
                let candidate = stem.appendingPathExtension(mediaExt)
                if SearchHit.existsOnDisk(at: candidate.path, kind: "file", permitsDatalessLeaf: true) {
                    return candidate
                }
            }
            return nil
        }
    }

    private func showSearchContextActions() {
        guard let selected = model.selectedResult else { return }
        let items = searchContextItems(for: selected, requireSelected: true)
        guard !items.isEmpty else { return }
        showContextActions(items)
    }

    func searchContextItems(for result: LauncherResult, requireSelected: Bool) -> [ContextActions.Item] {
        var items: [ContextActions.Item] = []
        func localizedItem(_ id: String, _ title: String, _ symbol: String, _ callback: @escaping () -> Void) {
            items.append(.init(id: id, title: title, symbol: symbol) { [weak self] in
                guard let self else { return }
                if requireSelected, self.model.selectedResult?.id != result.id { return }
                callback()
            })
        }
        func item(_ id: String, _ zh: String, _ en: String, _ symbol: String, _ callback: @escaping () -> Void) {
            localizedItem(id, model.t(zh, en), symbol, callback)
        }
        let targetDialog = model.activeFileDialog ?? model.fallbackFileDialog
        let isDialogPrimary = (model.activeFileDialog != nil)

        switch result {
        case .calculation:
            item("copy", "复制结果", "Copy Result", "doc.on.doc") { [weak self] in self?.open(result) }
        case .dictionary(let dict):
            item("show-definition", "查看释义", "Show Definition", "return") { [weak self] in self?.open(result) }
            item("copy-definition", "复制释义", "Copy Definition", "doc.on.doc") { [weak self] in
                self?.copyTextAndDismiss(dict.fullText)
            }
            item("copy-word", "复制单词", "Copy Word", "textformat") { [weak self] in
                self?.copyTextAndDismiss(dict.word)
            }
        case .bookmark(let bm):
            item("open-bookmark", "在浏览器中打开", "Open in Browser", "return") { [weak self] in self?.open(result) }
            item("copy-bookmark-url", "复制链接", "Copy URL", "link") { [weak self] in
                self?.copyTextAndDismiss(bm.url)
            }
        case .browserTab(let tab):
            return browserTabContextItems(for: tab, requireSelectedInSearch: requireSelected)
        case .contact(let contact):
            item("open-contact", "在通讯录中打开", "Open in Contacts", "return") { [weak self] in self?.open(result) }
            if let phone = contact.primaryPhone, !phone.isEmpty {
                item("copy-phone", "复制电话", "Copy Phone", "phone") { [weak self] in
                    self?.copyTextAndDismiss(phone)
                }
            }
            if let email = contact.primaryEmail, !email.isEmpty {
                item("copy-email", "复制邮箱", "Copy Email", "envelope") { [weak self] in
                    self?.copyTextAndDismiss(email)
                }
            }
            if !contact.fullName.isEmpty {
                item("copy-contact-name", "复制姓名", "Copy Name", "doc.on.doc") { [weak self] in
                    self?.copyTextAndDismiss(contact.fullName)
                }
            }
        case .calendarEvent(let event):
            if event.meetingURL != nil {
                item("join-meeting", "加入会议", "Join Meeting", "return") { [weak self] in self?.open(result) }
                item("open-calendar", "在日历中打开", "Open in Calendar", "calendar") { [weak self] in
                    self?.openCalendarEvent(event, preferMeetingURL: false)
                }
            } else {
                item("open-calendar", "在日历中打开", "Open in Calendar", "return") { [weak self] in self?.open(result) }
            }
            item("copy-event-info", "复制日程信息", "Copy Event Info", "doc.on.doc") { [weak self] in
                self?.copyTextAndDismiss(Self.formattedEventInfo(event))
            }
        case .reminder(let reminder):
            item("complete-reminder", "标记为已完成", "Complete Reminder", "return") { [weak self] in self?.open(result) }
            item("copy-reminder-title", "复制提醒标题", "Copy Title", "doc.on.doc") { [weak self] in
                self?.copyTextAndDismiss(reminder.title)
            }
            item("open-reminders", "在提醒事项中打开", "Open Reminders", "checklist") { [weak self] in
                self?.openRemindersApp(reminder)
            }
        case .file(let hit):
            if let dialog = targetDialog {
                let dialogTitle = model.dialogContextActionTitle(for: dialog, isDirectory: hit.kind == "directory")
                localizedItem("fill-active-dialog", dialogTitle, isDialogPrimary ? "return" : "folder.badge.gearshape") { [weak self] in
                    self?.navigateActiveDialog(dialog, hit: hit)
                }
            }
            func addFileAction(_ action: FileAction, primary: Bool) {
                switch action {
                case .open:
                    item("open", "打开", "Open", primary ? "return" : "arrow.up.forward.square") { [weak self] in
                        self?.perform(.open, on: hit)
                    }
                case .reveal:
                    item("reveal", "在 Finder 中显示", "Show in Finder", primary ? "return" : "folder") { [weak self] in
                        self?.perform(.reveal, on: hit)
                    }
                default:
                    break
                }
            }
            addFileAction(model.primaryFileAction(for: hit), primary: !isDialogPrimary)
            addFileAction(model.secondaryFileAction(for: hit), primary: false)
            if hit.kind == "file" {
                if let mediaURL = Self.linkedMediaURL(forSubtitlePath: hit.path) {
                    let ext = mediaURL.pathExtension.lowercased()
                    item("open-linked-media", "打开关联媒体 (.\(ext))", "Open Linked Media (.\(ext))", "play.rectangle") { [weak self] in
                        self?.openLinkedMedia(mediaURL, for: hit)
                    }
                }
                if !hit.name.lowercased().hasSuffix(".app") {
                    item("preview", "内嵌预览", "Inline Preview", "eye") { [weak self] in
                        self?.previewFile(hit, allowCloudDownload: true)
                    }
                    item("quick-look", "在窗口中预览", "Preview in Window", "macwindow") { [weak self] in
                        self?.previewFile(hit, forceWindow: true, allowCloudDownload: true)
                    }
                }
            }
            item("copy-name", "复制名称", "Copy Name", "doc.on.doc") { [weak self] in self?.perform(.copyName, on: hit) }
            item("copy-path", "复制路径", "Copy Path", "link") { [weak self] in self?.perform(.copyPath, on: hit) }
            item("copy-file", "复制文件", "Copy File", "doc.on.clipboard") { [weak self] in
                self?.perform(.copyFile, on: hit)
            }
            if hit.kind == "file" {
                item("search-in-folder", "在所在文件夹中搜索", "Search in Parent Folder", "folder.badge.magnifyingglass") { [weak self] in
                    self?.perform(.searchInFolder, on: hit)
                }
            }
            item("open-in-terminal", "在终端中打开", "Open in Terminal", "terminal") { [weak self] in
                self?.perform(.openInTerminal, on: hit)
            }
            item("open-in-ai", "在 AI 工具中打开…", "Open in AI Tool…", "sparkles") { [weak self] in
                self?.showOpenInAIActions(for: hit)
            }
            if hit.kind == "file" && !hit.name.lowercased().hasSuffix(".app") {
                item("open-with", "打开方式…", "Open With…", "arrow.up.forward.app") { [weak self] in
                    self?.showOpenWithActions(for: hit)
                }
            }
            if hit.isResident && hit.kind == "directory" {
                item("pin-folder", "固定项目文件夹", "Pin Project Folder", "pin") { [weak self] in
                    guard let self else { return }
                    self.model.resolve(hit, action: .open) { [weak self] url in
                        self?.pin(title: hit.name, target: .folder(url.path))
                    }
                }
            }
            if !model.isImageSearch {
                let activeSort = model.effectiveFileSortOrder
                let sortTitle: String
                if activeSort != .relevance {
                    let activePill = fileSortPillTitle(for: activeSort)
                    let label = model.tr("sort.label", fallbackChinese: "排序", fallbackEnglish: "Sort")
                    sortTitle = model.zh ? "\(label)：\(activePill)…" : "\(label): \(activePill)…"
                } else {
                    sortTitle = model.tr("sort.menu_ellipsis", fallbackChinese: "排序方式…", fallbackEnglish: "Sort Results…")
                }
                localizedItem("sort-results", sortTitle, "arrow.up.arrow.down") { [weak self] in
                    self?.showFileSortActions()
                }
            }
        case .action(let action):
            item("open", "打开", "Open", "return") { [weak self] in self?.open(result) }
            if case .executable(let command) = action.destination, case .shortcut = command.source {
                item("shortcut-input", "使用输入文件运行…", "Run with Input File…", "doc") { [weak self] in
                    self?.prepareExecution(command, withInputFile: true)
                }
            }
            if case .application = action.destination {
                item("pin-app", "固定应用", "Pin Application", "pin") { [weak self] in
                    guard let self, self.model.containsCurrentAction(action) else { return }
                    self.pin(title: action.title(chinese: self.model.zh), target: .application(action.id))
                }
            }
        case .shortcut(let shortcut):
            let isFolderShortcut: Bool
            if case .folder(let path) = shortcut.target {
                isFolderShortcut = true
                if let dialog = targetDialog {
                    let dialogTitle = model.dialogContextActionTitle(for: dialog, isDirectory: true)
                    localizedItem("fill-active-dialog", dialogTitle, isDialogPrimary ? "return" : "folder.badge.gearshape") { [weak self] in
                        self?.navigateActiveDialog(dialog, path: path, isDirectory: true)
                    }
                }
            } else {
                isFolderShortcut = false
            }
            item("open", "打开", "Open", (!isDialogPrimary || !isFolderShortcut) ? "return" : "arrow.up.forward.square") { [weak self] in self?.open(result) }
            if case .folder(let path) = shortcut.target {
                item("search-inside", "目录内搜索", "Search Inside", "magnifyingglass") { [weak self] in
                    self?.enterDirectoryScope(path)
                }
                item("open-in-ai", "在 AI 工具中打开…", "Open in AI Tool…", "sparkles") { [weak self] in
                    self?.showOpenInAIActions(forDirectoryPath: path)
                }
            }
            item("toggle-pin", shortcut.pinned ? "取消固定" : "固定", shortcut.pinned ? "Unpin" : "Pin", "pin") { [weak self] in
                self?.model.shortcuts.togglePin(shortcut)
            }
        case .snippet(let snippet):
            item("paste-snippet", "粘贴展开内容", "Paste Expanded", "return") { [weak self] in
                self?.open(result)
            }
            item("copy-snippet", "复制展开内容", "Copy Expanded", "doc.on.doc") { [weak self] in
                self?.copySnippetAndDismiss(snippet)
            }
            item("toggle-snippet-pin",
                 snippet.pinnedToHome ? "取消首页置顶" : "在首页置顶",
                 snippet.pinnedToHome ? "Unpin from Home" : "Pin to Home",
                 "pin") { [weak self] in
                self?.model.snippets.togglePinToHome(snippet.id)
            }
            item("manage-snippets", "管理常用短语…", "Manage Snippets…", "text.badge.plus") { [weak self] in
                self?.openSnippetsSettings(prefill: nil)
            }
        case .finderFolder(let folder):
            if let dialog = targetDialog {
                let dialogTitle = model.dialogContextActionTitle(for: dialog, isDirectory: true)
                localizedItem("fill-active-dialog", dialogTitle, isDialogPrimary ? "return" : "folder.badge.gearshape") { [weak self] in
                    self?.navigateActiveDialog(dialog, path: folder.path, isDirectory: true)
                }
            }
            item("search-inside", "目录内搜索", "Search Inside", "magnifyingglass") { [weak self] in
                self?.enterDirectoryScope(folder.path)
            }
            item("reveal", "在 Finder 中显示", "Show in Finder", "folder") { [weak self] in
                self?.revealPathInFinder(folder.path)
            }
            item("copy-path", "复制路径", "Copy Path", "link") { [weak self] in
                self?.copyTextAndDismiss(folder.path)
            }
        case .askAI:
            item("ask-local-ai", "问本机 AI", "Ask Local AI", "sparkles") { [weak self] in self?.open(result) }
        case .webFallback(_, _, _, let url):
            item("open-web", "在浏览器中打开", "Open in Browser", "globe") { [weak self] in self?.open(result) }
            item("copy-url", "复制链接", "Copy URL", "link") { [weak self] in self?.copyTextAndDismiss(url.absoluteString) }
        }
        return items
    }

    private func triggerContextQuickAction(slot: Int) -> Bool {
        guard searchPresented,
              panelState.mode == .search,
              panelState.overlay == .none,
              !model.hasQuery,
              let context = model.activeContext else { return false }
        if context.textPayload != nil {
            switch slot {
            case 1: runContextQuickAction(.translate); return true
            case 2: runContextQuickAction(.askAI); return true
            case 3: runContextQuickAction(.summarize); return true
            case 4: runContextQuickAction(.saveAsSnippet); return true
            default: return false
            }
        } else {
            switch slot {
            case 1: runContextQuickAction(.askAI); return true
            case 2: runContextQuickAction(.summarize); return true
            default: return false
            }
        }
    }

    private func runContextQuickAction(_ action: ContextQuickAction) {
        guard searchPresented, let context = model.activeContext else { return }
        switch action {
        case .translate:
            setSearchFieldAndRoute("tr ")
            if translation.canTranslate { activateTranslation() }
        case .askAI:
            if !context.filePaths.isEmpty {
                let files = context.filePaths
                let scope = model.activeScopedDirectory
                dismissSearch()
                agentStore.openWithSelectedFiles(files, workspace: scope)
            } else {
                setSearchFieldAndRoute("ai ")
            }
        case .summarize:
            let prompt = model.zh ? "qa 总结要点" : "qa summarize key points"
            setSearchFieldAndRoute(prompt)
            activateCommand()
        case .saveAsSnippet:
            if let text = context.textPayload {
                openSnippetsSettings(prefill: text)
            }
        }
    }

    private func setSearchFieldAndRoute(_ text: String) {
        panel.browsing = false
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.string = text
            editor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        }
        searchField.stringValue = text
        literalCommand = nil
        searchFieldAction()
        updatePresentation()
        focusSearch()
        if let editor = searchField.currentEditor() as? NSTextView {
            editor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        }
    }

    private func handleShiftFileMultiSelect(delta: Int) -> Bool {
        guard searchPresented, panelState.mode == .search, panelState.overlay == .none else { return false }
        guard case .file(let hit) = model.selectedResult else { return false }
        panel.browsing = true
        if model.selectionAnchorPath == nil {
            model.setFileSelectionAnchor(hit.path)
        }
        model.toggleFileSelection(hit.path, updateAnchor: false)
        model.moveSelection(delta)
        updatePresentation()
        return true
    }

    @discardableResult
    private func askAIWithSelectedFiles() -> Bool {
        guard searchPresented, !model.selectedFilePaths.isEmpty else { return false }
        let files = model.selectedFilePaths
        let scope = model.activeScopedDirectory
        dismissSearch()
        agentStore.openWithSelectedFiles(files, workspace: scope)
        return true
    }

    private func pin(title: String, target: SavedShortcut.Target) {
        if let saved = model.shortcuts.entries.first(where: { $0.target == target }) {
            if !saved.pinned { model.shortcuts.togglePin(saved) }
        } else if !model.shortcuts.save(.init(id: UUID(), title: title, alias: "", target: target, pinned: true)) {
            model.openingFailed()
        }
    }

    private func openSelection() {
        let state = panelState
        switch (state.mode, state.overlay) {
        case (.scriptOutput, _):
            activateExecution()
        case (.definition(_, let text, false), _):
            if let text, !text.isEmpty { copyDefinition() }
        case (.definition(_, _, true), _), (.imageSetup, _):
            break
        case (.clipboard, .contextMenu), (.browserTabs, .contextMenu), (.search, .contextMenu):
            contextActions.run()
        case (.clipboard, _), (.commandCard, _):
            if state.mode == .clipboard && commands.isEditingClipboard { return }
            activateCommand()
        case (.window, _):
            if let action = commands.selectedWindowAction { runAction(action) }
        case (.browserTabs, _):
            if let tab = commands.selectedBrowserTab { activateBrowserTab(tab) }
        case (.translation, _):
            activateTranslation()
        case (.search, _):
            if let selected = model.selectedResult { open(selected) }
        }
    }

    private func open(_ result: LauncherResult) {
        guard panelState.mode == .search || panelState.mode == .window || panelState.mode == .browserTabs else { return }
        switch result {
        case .file(let hit):
            if let dialog = model.activeFileDialog {
                navigateActiveDialog(dialog, hit: hit)
            } else {
                perform(model.primaryFileAction(for: hit), on: hit)
            }
        case .action(let action): runAction(action)
        case .shortcut(let shortcut):
            if let dialog = model.activeFileDialog, case .folder(let path) = shortcut.target {
                guard searchPresented, model.visibleResults.contains(result),
                      SearchHit.existsOnDisk(at: path, kind: "directory", permitsDatalessLeaf: true) else {
                    model.openingFailed()
                    return
                }
                model.shortcuts.noteOpened(shortcut)
                dismissSearch()
                fileDialogBridge.navigate(dialog, toPath: path, isDirectory: true) { [weak self] ok in
                    guard let self, !ok else { return }
                    self.reportFileDialogNavigationFailure()
                }
            } else {
                openShortcut(shortcut)
            }
        case .snippet(let snippet):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            let expanded = model.snippets.expand(snippet, liveClipboardText: clipboard.currentPasteboardPreviewText())
            if ClipboardManager.writeInternalString(expanded, to: targetPasteboard) {
                model.snippets.noteUsed(snippet.id)
                dismissAndPaste()
            } else {
                model.openingFailed()
            }
        case .finderFolder(let folder):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            if let dialog = model.activeFileDialog {
                navigateActiveDialog(dialog, path: folder.path, isDirectory: true)
            } else if SearchHit.existsOnDisk(at: folder.path, kind: "directory", permitsDatalessLeaf: true) {
                let url = URL(fileURLWithPath: folder.path, isDirectory: true)
                #if LUMEN_SMOKE
                if let smoke { smoke.opened = url; dismissSearch(); return }
                #endif
                if NSWorkspace.shared.open(url) { dismissSearch() }
                else { model.openingFailed() }
            } else {
                model.openingFailed()
            }
        case .calculation(let calculation):
            guard searchPresented, model.calculation == calculation else { return }
            copyTextAndDismiss(calculation.copyValue)
        case .dictionary(let dict):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            contextActions.close()
            resetInlinePreview(clearPin: true)
            commands.lookupDefinition(dict.word) { @Sendable _ in dict.fullText }
            updatePresentation()
        case .bookmark(let bookmark):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            guard let url = URL(string: bookmark.url),
                  let scheme = url.scheme?.lowercased(),
                  ["http", "https", "file"].contains(scheme) else {
                model.openingFailed()
                return
            }
            openExternalURLAndDismiss(url)
        case .browserTab(let tab):
            guard searchPresented else { return }
            activateBrowserTab(tab)
        case .contact(let contact):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            openContactInApp(contact)
        case .calendarEvent(let event):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            openCalendarEvent(event, preferMeetingURL: true)
        case .reminder(let reminder):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            Task { @MainActor [weak self] in
                guard let self else { return }
                if await self.model.personalDataStore.completeReminder(id: reminder.id) {
                    if self.searchPresented { self.dismissSearch() }
                } else {
                    self.model.openingFailed()
                }
            }
        case .askAI(let prompt):
            guard searchPresented else { return }
            setSearchFieldAndRoute("qa \(prompt)")
            activateCommand()
        case .webFallback(_, _, _, let url):
            guard searchPresented, model.visibleResults.contains(result) else { return }
            openExternalURLAndDismiss(url)
        }
    }

    private func copyTextAndDismiss(_ text: String) {
        if ClipboardManager.writeInternalString(text, to: targetPasteboard) {
            emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: text))
            if searchPresented { dismissSearch() }
        } else {
            model.openingFailed()
        }
    }

    private func openExternalURLAndDismiss(_ url: URL) {
        #if LUMEN_SMOKE
        if let smoke {
            smoke.dispatchedQuicklinks.append(url)
            if searchPresented { dismissSearch() }
            return
        }
        #endif
        if NSWorkspace.shared.open(url) {
            if searchPresented { dismissSearch() }
        } else {
            model.openingFailed()
        }
    }

    private func openAppByBundleIdentifier(_ bundleIdentifier: String) -> Bool {
        guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier) else {
            return false
        }
        #if LUMEN_SMOKE
        if let smoke {
            smoke.dispatchedQuicklinks.append(appURL)
            if searchPresented { dismissSearch() }
            return true
        }
        #endif
        if NSWorkspace.shared.open(appURL) {
            if searchPresented { dismissSearch() }
            return true
        }
        return false
    }

    private func openContactInApp(_ contact: ContactHit) {
        let encoded = contact.id.addingPercentEncoding(withAllowedCharacters: .urlHostAllowed) ?? ""
        if !encoded.isEmpty, let url = URL(string: "addressbook://\(encoded)") {
            #if LUMEN_SMOKE
            if smoke != nil {
                openExternalURLAndDismiss(url)
                return
            }
            #endif
            if NSWorkspace.shared.urlForApplication(toOpen: url) != nil {
                openExternalURLAndDismiss(url)
                return
            }
        }
        if openAppByBundleIdentifier("com.apple.AddressBook") { return }
        if let fallback = contact.primaryPhone ?? contact.primaryEmail ?? (contact.fullName.isEmpty ? nil : contact.fullName) {
            copyTextAndDismiss(fallback)
        } else {
            model.openingFailed()
        }
    }

    private func openCalendarEvent(_ event: CalendarEventHit, preferMeetingURL: Bool) {
        if preferMeetingURL, let meeting = event.meetingURL, let url = SavedShortcut.webURL(meeting) {
            openExternalURLAndDismiss(url)
            return
        }
        if let calURL = URL(string: "calshow:\(Int(event.startDate.timeIntervalSinceReferenceDate))") {
            #if LUMEN_SMOKE
            if smoke != nil {
                openExternalURLAndDismiss(calURL)
                return
            }
            #endif
            if NSWorkspace.shared.urlForApplication(toOpen: calURL) != nil {
                openExternalURLAndDismiss(calURL)
                return
            }
        }
        if !openAppByBundleIdentifier("com.apple.iCal") {
            model.openingFailed()
        }
    }

    private func openRemindersApp(_ reminder: ReminderHit) {
        let encoded = reminder.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? ""
        let reminderURL = URL(string: encoded.isEmpty ? "x-apple-reminderkit://" : "x-apple-reminderkit://REMCDReminder/\(encoded)")
        if let reminderURL {
            #if LUMEN_SMOKE
            if smoke != nil {
                openExternalURLAndDismiss(reminderURL)
                return
            }
            #endif
            if NSWorkspace.shared.urlForApplication(toOpen: reminderURL) != nil {
                openExternalURLAndDismiss(reminderURL)
                return
            }
        }
        if !openAppByBundleIdentifier("com.apple.reminders") {
            model.openingFailed()
        }
    }

    private static func formattedEventInfo(_ event: CalendarEventHit) -> String {
        var parts = ["\(event.title) — \(event.dateSummary)"]
        if let location = event.location, !location.isEmpty {
            parts.append(location)
        }
        if let meetingURL = event.meetingURL, !meetingURL.isEmpty {
            parts.append(meetingURL)
        }
        return parts.joined(separator: "\n")
    }

    private func openShortcut(_ shortcut: SavedShortcut) {
        guard searchPresented, model.visibleResults.contains(where: {
            if case .shortcut(let current) = $0 { return current == shortcut }
            return false
        }) else { return }
        let url: URL
        switch shortcut.target {
        case .application:
            guard let app = model.application(for: shortcut) else { model.openingFailed(); return }
            runAction(app, shortcut: shortcut)
            return
        case .folder(let path):
            guard SearchHit.existsOnDisk(at: path, kind: "directory", permitsDatalessLeaf: true) else { model.openingFailed(); return }
            url = URL(fileURLWithPath: path, isDirectory: true)
        case .web(let destination):
            guard let verified = SavedShortcut.webURL(destination.absoluteString) else { model.openingFailed(); return }
            url = verified
        }
        #if LUMEN_SMOKE
        if let smoke {
            smoke.dispatchedQuicklinks.append(url)
        } else if !NSWorkspace.shared.open(url) { model.openingFailed(); return }
        #else
        if !NSWorkspace.shared.open(url) { model.openingFailed(); return }
        #endif
        model.shortcuts.noteOpened(shortcut)
        dismissSearch()
    }

    private func prepareExecution(_ command: LauncherExecutable, withInputFile: Bool = false) {
        guard searchPresented, commands.canStartExecutable, scriptCatalog.contains(command),
              searchText == commands.raw, (panel.firstResponder as? NSTextView)?.hasMarkedText() != true,
              commands.executableMatches.contains(where: { $0.action.destination == .executable(command) }) else { return }
        contextActions.close()
        resetInlinePreview(clearPin: true)
        let defaultArg = SelectionContextBridge.defaultExecutableArgument(for: model.activeContext)
        if withInputFile {
            commands.prompt(command, placeholder: model.t("本机文件的绝对路径", "Absolute path to a local file"), required: true)
            if case .selectedFiles(let paths, _)? = model.activeContext, let firstPath = paths.first {
                commands.executionArgument = firstPath
            }
        } else if let placeholder = command.argument {
            commands.prompt(command, placeholder: placeholder, required: false)
            if let defaultArg {
                commands.executionArgument = defaultArg
            }
        } else if case .shortcut = command.source {
            let fileInput: String?
            if case .selectedFiles(let paths, _)? = model.activeContext,
               let first = paths.first,
               SearchHit.pathAttributes(at: first, kind: "file") != nil {
                fileInput = first
            } else {
                fileInput = nil
            }
            runExecutable(command, argument: fileInput)
        } else {
            runExecutable(command, argument: defaultArg)
        }
        updatePresentation()
    }

    private func activateExecution() {
        guard searchPresented, let execution = commands.visibleExecution,
              (panel.firstResponder as? NSTextView)?.hasMarkedText() != true else { return }
        switch execution.phase {
        case .argument(_, let required):
            let text = commands.executionArgument
            guard !required || !text.isEmpty else { return }
            runExecutable(execution.command, argument: text.isEmpty ? nil : text)
        case .finished: copyCommandOutput()
        case .running: break
        }
    }

    private func runExecutable(_ command: LauncherExecutable, argument: String?) {
        guard commands.canStartExecutable, scriptCatalog.contains(command) else { return }
        if argument != nil {
            selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
        }
        if command.mode == .silent { dismissSearch() }
        else { focusSearch() }
        commands.run(command, argument: argument, catalog: scriptCatalog)
        updatePresentation()
    }

    private func copyCommandOutput() {
        let output = commands.visibleExecution?.output ?? ""
        commands.copyOutput(to: targetPasteboard)
        if commands.outputCopied {
            emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: output))
        }
    }

    private func closeExecutionCard() {
        guard commands.visibleExecution != nil else { return }
        commands.cancelExecution()
        if searchPresented { focusSearch(); updatePresentation() }
    }

    private func copyDefinition() {
        let text = commands.definition?.text ?? ""
        commands.copyDefinition(to: targetPasteboard)
        if commands.definitionCopied {
            emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: text))
        }
    }

    private func closeDefinitionCard() {
        guard commands.definition != nil else { return }
        commands.closeDefinition()
        if searchPresented { focusSearch(); updatePresentation() }
    }

    private func runAction(_ action: LaunchAction, shortcut: SavedShortcut? = nil) {
        if case .executable(let command) = action.destination { prepareExecution(command); return }
        let current = shortcut.map { saved in
            model.visibleResults.contains { row in
                if case .shortcut(let value) = row { return value == saved && model.application(for: value) == action }
                return false
            }
        } ?? (commands.isWindowCommand ? commands.windowRows.contains(action) : model.containsCurrentAction(action))
        guard searchPresented, current, !actionInFlight else { return }
        if case .system(.define(let word)) = action.destination {
            contextActions.close()
            resetInlinePreview(clearPin: true)
            commands.lookupDefinition(word, fetcher: model.definitionLookup)
            updatePresentation()
            return
        }
        actionInFlight = true
        let query = model.query
        let raw = commands.raw
        let presentation = searchPresentationGeneration
        let finished: (Bool, WindowActionIssue?) -> Void = { [weak self] success, issue in
            guard let self else { return }
            self.actionInFlight = false
            if success { self.model.noteActionPerformed(action) }
            guard self.searchPresented, self.searchPresentationGeneration == presentation,
                  self.model.query == query, self.commands.raw == raw else { return }
            if success { self.dismissSearch() }
            else if let issue {
                self.contextActions.close()
                self.windowManagement.issue = issue
            } else { self.model.openingFailed() }
        }
        if case .window(let command) = action.destination {
            windowManagement.perform(command) { issue in finished(issue == nil, issue) }
        } else {
            #if LUMEN_SMOKE
            if let smoke {
                smoke.dispatch(action) { finished($0, nil) }
                return
            }
            #endif
            LaunchDispatcher.perform(action, chinese: model.zh) { finished($0, nil) }
        }
    }

    private func openLinkedMedia(_ url: URL, for hit: SearchHit) {
        guard model.containsCurrentFile(hit),
              SearchHit.existsOnDisk(at: url.path, kind: "file", permitsDatalessLeaf: true) else {
            model.openingFailed()
            return
        }
        let config = NSWorkspace.OpenConfiguration()
        #if LUMEN_SMOKE
        if let smoke, smoke.simulatesFileOpen(url) {
            smoke.opened = url
            dismissSearch()
            return
        }
        let isSmoke = smoke != nil
        if isSmoke && url.pathExtension.lowercased() != "app"
            && NSWorkspace.shared.urlForApplication(toOpen: url) == nil
        {
            model.openingFailed()
            return
        }
        config.activates = !isSmoke
        config.promptsUserIfNeeded = !isSmoke
        #else
        config.activates = true
        config.promptsUserIfNeeded = true
        #endif
        NSWorkspace.shared.open(url, configuration: config) { [weak self] app, error in
            DispatchQueue.main.async {
                guard let self else { return }
                if app != nil && error == nil {
                    self.model.noteFileOpened(hit)
                    self.dismissSearch()
                } else {
                    self.model.openingFailed()
                }
            }
        }
    }

    private func openFile(_ hit: SearchHit) {
        model.resolve(hit, action: .open) { [weak self] url in
            guard let self else { return }
            let config = NSWorkspace.OpenConfiguration()
            #if LUMEN_SMOKE
            if let smoke = self.smoke, smoke.simulatesFileOpen(url) {
                smoke.opened = url
                self.dismissSearch()
                return
            }
            let isSmoke = self.smoke != nil
            if isSmoke && url.pathExtension.lowercased() != "app"
                && NSWorkspace.shared.urlForApplication(toOpen: url) == nil
            {
                self.model.openingFailed()
                return
            }
            config.activates = !isSmoke
            config.promptsUserIfNeeded = !isSmoke
            #else
            config.activates = true
            config.promptsUserIfNeeded = true
            #endif
            NSWorkspace.shared.open(url, configuration: config) { [weak self] app, error in
                DispatchQueue.main.async {
                    guard let self else { return }
                    if app != nil && error == nil {
                        self.model.noteFileOpened(hit)
                        self.dismissSearch()
                    } else {
                        self.model.openingFailed()
                    }
                }
            }
        }
    }

    func revealInFinder(_ hit: SearchHit) {
        model.resolve(hit, action: .reveal) { [weak self] url in
            guard let self else { return }
            #if LUMEN_SMOKE
            if let smoke = self.smoke {
                smoke.revealed = url
            } else {
                NSWorkspace.shared.activateFileViewerSelecting([url])
            }
            #else
            NSWorkspace.shared.activateFileViewerSelecting([url])
            #endif
            self.model.noteFileOpened(hit)
            self.dismissSearch()
        }
    }

    func perform(_ action: FileAction, on hit: SearchHit) {
        switch action {
        case .open: openFile(hit)
        case .reveal: revealInFinder(hit)
        case .preview: previewFile(hit, allowCloudDownload: true)
        case .copyName, .copyPath:
            model.resolve(hit, action: action) { [weak self] _ in
                guard let self, self.searchPresented else { return }
                let value = action == .copyName ? hit.name : hit.path
                if ClipboardManager.writeInternalString(value, to: self.targetPasteboard) {
                    self.model.copied(action)
                    self.emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: value))
                } else { self.model.openingFailed() }
            }
        case .copyFile:
            if hit.isPlaceholder {
                model.cloudCopyBlocked()
                return
            }
            model.resolve(hit, action: action) { [weak self] url in
                guard let self, self.searchPresented else { return }
                #if LUMEN_SMOKE
                if self.smoke?.isSimulatedDataless(url) == true {
                    self.model.cloudCopyBlocked()
                    return
                }
                #endif
                if LauncherFileTools.isResidentForFileCopy(url) {
                    if ClipboardManager.writeInternalFileURL(url, to: self.targetPasteboard) {
                        self.model.copied(.copyFile)
                        self.emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forFilePath: url.path))
                    } else {
                        self.model.openingFailed()
                    }
                } else if SearchHit.existsOnDisk(at: hit.path, kind: hit.kind, permitsDatalessLeaf: true) {
                    self.model.cloudCopyBlocked()
                } else {
                    self.model.openingFailed()
                }
            }
        case .openInTerminal:
            model.resolve(hit, action: action) { [weak self] url in
                guard let self, self.searchPresented else { return }
                let dirURL = LauncherFileTools.targetDirectoryForTerminal(path: url.path, isDirectory: hit.kind == "directory")
                #if LUMEN_SMOKE
                let terminalURL = self.smoke?.preferredTerminalOverride ?? LauncherFileTools.preferredTerminalApplicationURL()
                #else
                let terminalURL = LauncherFileTools.preferredTerminalApplicationURL()
                #endif
                guard let terminalURL else {
                    self.model.openingFailed()
                    return
                }
                #if LUMEN_SMOKE
                if let smoke = self.smoke {
                    smoke.openedInTerminal.append((directory: dirURL, terminal: terminalURL))
                    self.model.noteFileOpened(hit)
                    self.dismissSearch()
                    return
                }
                #endif
                let config = NSWorkspace.OpenConfiguration()
                config.activates = true
                NSWorkspace.shared.open([dirURL], withApplicationAt: terminalURL, configuration: config) { [weak self] app, error in
                    DispatchQueue.main.async {
                        guard let self else { return }
                        if app != nil && error == nil {
                            self.model.noteFileOpened(hit)
                            self.dismissSearch()
                        } else {
                            self.model.openingFailed()
                        }
                    }
                }
            }
        case .openInAITool(let tool):
            model.resolve(hit, action: action) { [weak self] url in
                guard let self else { return }
                let dirURL = LauncherFileTools.targetDirectoryForTerminal(path: url.path, isDirectory: hit.kind == "directory")
                self.launchAITool(tool, in: dirURL, recordHit: hit)
            }
        case .openWith(let appURL):
            model.resolve(hit, action: action) { [weak self] url in
                guard let self, self.searchPresented else { return }
                #if LUMEN_SMOKE
                if let smoke = self.smoke {
                    smoke.openedWith.append((file: url, application: appURL))
                    self.model.noteFileOpened(hit)
                    self.dismissSearch()
                    return
                }
                #endif
                let config = NSWorkspace.OpenConfiguration()
                config.activates = true
                NSWorkspace.shared.open([url], withApplicationAt: appURL, configuration: config) { [weak self] app, error in
                    DispatchQueue.main.async {
                        guard let self else { return }
                        if app != nil && error == nil {
                            self.model.noteFileOpened(hit)
                            self.dismissSearch()
                        } else {
                            self.model.openingFailed()
                        }
                    }
                }
            }
        case .searchInFolder:
            guard searchPresented, model.containsCurrentFile(hit) else { return }
            let parentPath = (hit.path as NSString).deletingLastPathComponent
            guard !parentPath.isEmpty,
                  SearchHit.existsOnDisk(at: parentPath, kind: "directory", permitsDatalessLeaf: true) else {
                model.openingFailed()
                return
            }
            enterDirectoryScope(parentPath)
        }
    }

    private func showOpenWithActions(for hit: SearchHit) {
        guard searchPresented, model.containsCurrentFile(hit),
              hit.kind == "file", !hit.name.lowercased().hasSuffix(".app") else { return }
        let url = URL(fileURLWithPath: hit.path)
        #if LUMEN_SMOKE
        let apps = smoke?.openWithAppsOverride?(url) ?? LauncherFileTools.openWithApplications(for: url)
        #else
        let apps = LauncherFileTools.openWithApplications(for: url)
        #endif
        var submenu: [ContextActions.Item] = [
            .init(id: "open-with-back", title: model.t("← 返回", "← Back"), symbol: "chevron.left") { [weak self] in
                self?.showSearchContextActions()
            }
        ]
        for app in apps {
            submenu.append(.init(
                id: "open-with-app:\(app.bundleID ?? app.url.path)",
                title: app.name,
                symbol: "app"
            ) { [weak self] in
                self?.perform(.openWith(app.url), on: hit)
            })
        }
        showContextActions(submenu) { [weak self] in
            self?.showSearchContextActions()
        }
        updatePresentation()
    }

    private func showOpenInAIActions(for hit: SearchHit) {
        guard searchPresented, model.containsCurrentFile(hit) else { return }
        #if LUMEN_SMOKE
        let tools = smoke?.openInAIToolsOverride?() ?? LauncherAITools.discoverAndCacheInstalled()
        #else
        let tools = LauncherAITools.discoverAndCacheInstalled()
        #endif
        var submenu: [ContextActions.Item] = [
            .init(id: "open-in-ai-back", title: model.t("← 返回", "← Back"), symbol: "chevron.left") { [weak self] in
                self?.showSearchContextActions()
            }
        ]
        if tools.isEmpty {
            submenu.append(.init(
                id: "open-in-ai-empty",
                title: model.t("未检测到已安装的 AI 工具", "No AI tools detected"),
                symbol: "sparkles"
            ) { [weak self] in
                self?.showSearchContextActions()
            })
        } else {
            for tool in tools {
                submenu.append(.init(
                    id: "open-in-ai-tool:\(tool.id)",
                    title: tool.displayName,
                    symbol: tool.symbol
                ) { [weak self] in
                    self?.perform(.openInAITool(tool), on: hit)
                })
            }
        }
        showContextActions(submenu) { [weak self] in
            self?.showSearchContextActions()
        }
        updatePresentation()
    }

    private func showOpenInAIActions(forDirectoryPath path: String) {
        guard searchPresented else { return }
        #if LUMEN_SMOKE
        let tools = smoke?.openInAIToolsOverride?() ?? LauncherAITools.discoverAndCacheInstalled()
        #else
        let tools = LauncherAITools.discoverAndCacheInstalled()
        #endif
        var submenu: [ContextActions.Item] = [
            .init(id: "open-in-ai-back", title: model.t("← 返回", "← Back"), symbol: "chevron.left") { [weak self] in
                self?.showSearchContextActions()
            }
        ]
        if tools.isEmpty {
            submenu.append(.init(
                id: "open-in-ai-empty",
                title: model.t("未检测到已安装的 AI 工具", "No AI tools detected"),
                symbol: "sparkles"
            ) { [weak self] in
                self?.showSearchContextActions()
            })
        } else {
            let dirURL = URL(fileURLWithPath: path, isDirectory: true)
            for tool in tools {
                submenu.append(.init(
                    id: "open-in-ai-tool:\(tool.id)",
                    title: tool.displayName,
                    symbol: tool.symbol
                ) { [weak self] in
                    self?.launchAITool(tool, in: dirURL, recordHit: nil)
                })
            }
        }
        showContextActions(submenu) { [weak self] in
            self?.showSearchContextActions()
        }
        updatePresentation()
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

    private func clipboardSortMenuTitle(for order: SearchSortOrder) -> String {
        switch order {
        case .relevance: return model.tr("clipboard.sort.default", fallbackChinese: "默认", fallbackEnglish: "Default")
        case .timeDesc: return model.tr("clipboard.sort.newest", fallbackChinese: "最新优先", fallbackEnglish: "Newest")
        case .timeAsc: return model.tr("clipboard.sort.oldest", fallbackChinese: "最早优先", fallbackEnglish: "Oldest")
        case .sizeDesc: return model.tr("sort.pill.size_desc", fallbackChinese: "大小 ↓", fallbackEnglish: "Size ↓")
        case .sizeAsc: return model.tr("sort.pill.size_asc", fallbackChinese: "大小 ↑", fallbackEnglish: "Size ↑")
        }
    }

    private func showFileSortActions() {
        guard searchPresented, panelState.mode == .search, !model.isImageSearch else { return }
        let activeSort = model.effectiveFileSortOrder
        var submenu: [ContextActions.Item] = [
            .init(
                id: "sort-results-back",
                title: model.tr("tray.back_c32ae9", fallbackChinese: "← 返回", fallbackEnglish: "← Back"),
                symbol: "chevron.left"
            ) { [weak self] in
                self?.showSearchContextActions()
            }
        ]
        for order in SearchSortOrder.allCases {
            submenu.append(.init(
                id: "sort-results:\(order.rawValue)",
                title: fileSortMenuTitle(for: order),
                symbol: activeSort == order ? "checkmark" : "arrow.up.arrow.down"
            ) { [weak self] in
                self?.selectFileSortOrder(order)
            })
        }
        showContextActions(submenu) { [weak self] in
            self?.showSearchContextActions()
        }
        updatePresentation()
    }

    private func showClipboardSortActions() {
        guard searchPresented, commands.isClipboardCommand else { return }
        let activeSort = commands.clipboardEffectiveSort
        let options: [SearchSortOrder] = [.relevance, .timeDesc, .timeAsc]
        var submenu: [ContextActions.Item] = [
            .init(
                id: "sort-clipboard-back",
                title: model.tr("tray.back_c32ae9", fallbackChinese: "← 返回", fallbackEnglish: "← Back"),
                symbol: "chevron.left"
            ) { [weak self] in
                self?.showClipboardActions()
            }
        ]
        for order in options {
            submenu.append(.init(
                id: "sort-clipboard:\(order.rawValue)",
                title: clipboardSortMenuTitle(for: order),
                symbol: activeSort == order ? "checkmark" : "arrow.up.arrow.down"
            ) { [weak self] in
                self?.selectClipboardSort(order)
            })
        }
        showContextActions(submenu) { [weak self] in
            self?.showClipboardActions()
        }
        updatePresentation()
    }

    private func launchAITool(_ tool: LauncherAITool, in dirURL: URL, recordHit hit: SearchHit?) {
        #if LUMEN_SMOKE
        if let smoke = self.smoke {
            smoke.openedInAITool.append((directory: dirURL, tool: tool))
            if let hit { self.model.noteFileOpened(hit) }
            self.dismissSearch()
            return
        }
        let terminalURL = self.smoke?.preferredTerminalOverride ?? LauncherFileTools.preferredTerminalApplicationURL()
        #else
        let terminalURL = LauncherFileTools.preferredTerminalApplicationURL()
        #endif
        LauncherAITools.launch(tool, in: dirURL, preferredTerminalURL: terminalURL, pasteboard: targetPasteboard) { [weak self] ok in
            guard let self else { return }
            if ok {
                if let hit { self.model.noteFileOpened(hit) }
                if self.searchPresented { self.dismissSearch() }
            } else {
                self.model.openingFailed()
            }
        }
    }

    private func copySnippetAndDismiss(_ snippet: SavedSnippet) {
        let expanded = model.snippets.expand(snippet, liveClipboardText: clipboard.currentPasteboardPreviewText())
        if ClipboardManager.writeInternalString(expanded, to: targetPasteboard) {
            model.snippets.noteUsed(snippet.id)
            emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: expanded))
            if searchPresented { dismissSearch() }
        } else {
            model.openingFailed()
        }
    }

    private func openSnippetsSettings(prefill: String?) {
        if searchPresented { dismissSearch() }
        settingsSession.pendingSnippetContent = prefill
        presentSettings(page: .snippets)
    }

    private func navigateActiveDialog(_ dialog: FileDialogContext, hit: SearchHit) {
        let isDirectory = hit.kind == "directory"
        model.resolve(hit, action: .open) { [weak self] url in
            guard let self, self.searchPresented else { return }
            self.model.noteFileOpened(hit)
            self.dismissSearch()
            self.fileDialogBridge.navigate(dialog, toPath: url.path, isDirectory: isDirectory) { [weak self] ok in
                guard let self, !ok else { return }
                self.reportFileDialogNavigationFailure()
            }
        }
    }

    private func navigateActiveDialog(_ dialog: FileDialogContext, path: String, isDirectory: Bool) {
        guard SearchHit.existsOnDisk(at: path, kind: isDirectory ? "directory" : "file", permitsDatalessLeaf: true) else {
            model.openingFailed()
            return
        }
        dismissSearch()
        fileDialogBridge.navigate(dialog, toPath: path, isDirectory: isDirectory) { [weak self] ok in
            guard let self, !ok else { return }
            self.reportFileDialogNavigationFailure()
        }
    }

    private func reportFileDialogNavigationFailure() {
        model.dialogNavigationFailed()
        if !isSmokeRun {
            NSSound.beep()
        }
    }

    private func revealPathInFinder(_ path: String) {
        guard SearchHit.existsOnDisk(at: path, kind: "directory", permitsDatalessLeaf: true) else {
            model.openingFailed()
            return
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        #if LUMEN_SMOKE
        if let smoke {
            smoke.revealed = url
            dismissSearch()
            return
        }
        #endif
        NSWorkspace.shared.activateFileViewerSelecting([url])
        dismissSearch()
    }

    private func refreshInlinePreview() {
        let previewed = inlinePreview.hit
        guard previewed != nil || inlinePreview.isPinned else { return }
        guard commands.visibleExecution == nil, commands.definition == nil, !model.scopePending else {
            resetInlinePreview(clearPin: true)
            return
        }
        if let previewed, commands.showsCard,
           commands.ragCitations.contains(where: { $0.path == previewed.path }) {
            inlinePreview.retainPreview(for: previewed)
            return
        }
        let selected = model.selectedResult
        if case .file(let hit) = selected, model.containsCurrentFile(hit) {
            if let previewed, previewed.path == hit.path, previewed.kind == hit.kind,
               previewed.snippet == hit.snippet, previewed.document_stamp == hit.document_stamp,
               previewed.pdf_page == hit.pdf_page {
                inlinePreview.retainPreview(for: hit)
                if case .ready(let item, _) = inlinePreview.state, item.kind == .windowHandoff {
                    resetInlinePreview(clearPin: false)
                    do { try showLocalPreview(hit, at: item.url) }
                    catch { model.previewFailed() }
                }
                return
            }
            if inlinePreview.isPinned {
                // Cancel any active cloud hydration immediately when moving away from a placeholder.
                if case .downloading = inlinePreview.state {
                    _ = inlinePreview.close(clearPin: false)
                }
                inlinePreviewFollowTask?.cancel()
                inlinePreviewFollowTask = nil
                guard let kind = LauncherInlinePreview.kind(hit),
                      hit.isResident || hit.isPlaceholder else {
                    _ = inlinePreview.close(clearPin: false)
                    return
                }
                let query = model.query
                if hit.isPlaceholder && !hit.isResident {
                    // Transition immediately to non-hydrating unavailable state so the pane
                    // neither flashes the prior local file nor races an immediate explicit Cmd+Y.
                    inlinePreview.show(hit, kind: kind, allowCloudDownload: false, query: query)
                    updatePresentation()
                    return
                }
                let targetID = hit.id
                inlinePreviewFollowTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(for: .milliseconds(60))
                    guard !Task.isCancelled, let self, self.searchPresented,
                          self.inlinePreview.isPinned, !self.model.scopePending,
                          case .file(let current) = self.model.selectedResult,
                          current.id == targetID,
                          self.model.containsCurrentFile(current),
                          let currentKind = LauncherInlinePreview.kind(current),
                          current.isResident || current.isPlaceholder else { return }
                    // Follow-selection never silently materializes cloud-only placeholders.
                    self.inlinePreview.show(current, kind: currentKind, allowCloudDownload: false, query: query)
                    self.updatePresentation()
                }
                return
            }
            inlinePreview.retainPreview(for: hit)
            if case .ready(let item, _) = inlinePreview.state, item.kind == .windowHandoff {
                resetInlinePreview(clearPin: false)
                do { try showLocalPreview(hit, at: item.url) }
                catch { model.previewFailed() }
            }
        } else if !(selected == nil && previewed?.isCloudReference == true && model.searching &&
                    model.selectedID == previewed?.id && previewed.map(model.hits.contains) == true) {
            inlinePreviewFollowTask?.cancel()
            inlinePreviewFollowTask = nil
            _ = inlinePreview.close(clearPin: model.hits.isEmpty)
        }
        // Hydration itself can trigger a watch refresh. If the selected row is
        // unchanged, wait for its refreshed metadata instead of cancelling sync.
    }

    private func openCitationPreview(_ citation: RagCitationPayload) {
        guard searchPresented else { return }
        var isDir: ObjCBool = false
        let treatsAsDirectory = citation.matched_by == "scope_inventory"
            || (FileManager.default.fileExists(atPath: citation.path, isDirectory: &isDir) && isDir.boolValue)
        if treatsAsDirectory {
            NSWorkspace.shared.open(URL(fileURLWithPath: citation.path))
            return
        }
        let hit = SearchHit(
            path: citation.path,
            name: citation.name,
            kind: "file",
            availability: "local",
            matched_by: citation.matched_by,
            snippet: citation.excerpt,
            document_stamp: nil,
            pdf_page: citation.pdf_page
        )
        guard let kind = LauncherInlinePreview.kind(hit) else {
            NSWorkspace.shared.open(URL(fileURLWithPath: citation.path))
            return
        }
        inlinePreviewFollowTask?.cancel()
        inlinePreviewFollowTask = nil
        inlinePreview.isPinned = false
        inlinePreview.show(hit, kind: kind, allowCloudDownload: false, query: commands.ragQuery)
        updatePresentation()
    }

    private func closeLocalPreview() {
        guard let localPreview else { return }
        // A deliberate toggle returns to search, unlike focus leaving either window.
        localPreview.delegate = nil
        self.localPreview = nil
        if searchPresented, localPreview.isKeyWindow { panel.makeKeyAndOrderFront(nil); focusSearch() }
        localPreview.close()
    }

    private func togglePreview(_ hit: SearchHit, native: Bool = false, allowCloudDownload: Bool = false) {
        if localPreview != nil { closeLocalPreview(); return }
        // When pinned inline preview paused on a cloud-only file without hydrating, an explicit
        // Cmd+Y upgrades that item to download and preview instead of closing the pane.
        if !native, allowCloudDownload,
           let kind = LauncherInlinePreview.kind(hit) {
            let needsCloudUpgrade: Bool = {
                if case .unavailable(let item, .notLocal) = inlinePreview.state, item.id == hit.path {
                    return true
                }
                if inlinePreview.isPinned, hit.isPlaceholder, !hit.isResident {
                    if inlinePreview.hit?.path != hit.path { return true }
                    if case .loading(let item) = inlinePreview.state, item.id == hit.path { return true }
                }
                return false
            }()
            if needsCloudUpgrade {
                inlinePreviewFollowTask?.cancel()
                inlinePreviewFollowTask = nil
                inlinePreview.isPinned = true
                _ = inlinePreview.close(clearPin: false)
                inlinePreview.show(hit, kind: kind, allowCloudDownload: true, query: model.query)
                updatePresentation()
                return
            }
        }
        if closeInlinePreview() { return }
        previewFile(hit, forceWindow: native, allowCloudDownload: allowCloudDownload)
    }

    private func previewFile(_ hit: SearchHit, forceWindow: Bool = false, allowCloudDownload: Bool = false) {
        guard searchPresented, !model.scopePending, model.containsCurrentFile(hit) else { return }
        if !forceWindow {
            guard let kind = LauncherInlinePreview.kind(hit) else { return }
            guard hit.isResident || hit.isPlaceholder else { return }
            model.selectRowByUser(hit.id)
            inlinePreviewFollowTask?.cancel()
            inlinePreviewFollowTask = nil
            if inlinePreview.hit == hit {
                _ = resetInlinePreview(clearPin: true)
            } else {
                inlinePreview.isPinned = true
                inlinePreview.show(hit, kind: kind, allowCloudDownload: allowCloudDownload, query: model.query)
            }
            updatePresentation()
            return
        }
        guard hit.kind == "file", !hit.name.lowercased().hasSuffix(".app") else { return }
        model.selectRowByUser(hit.id)
        model.resolve(hit, action: .preview) { [weak self] url in
            guard let self, self.searchPresented, !self.model.scopePending, self.model.containsCurrentFile(hit),
                  self.model.selectedResult?.id == hit.id else { return }
            let ext = url.pathExtension.lowercased()
            let needsQuickLookBanner = hit.snippet != nil && ext != "pdf"
                && MacPreviewRenderer.richFormat(forExtension: ext) == nil
                && !MacPreviewRenderer.isPlainTextExtension(ext)
            if needsQuickLookBanner {
                do {
                    try self.inlinePreview.withResidentFile(url, expectedStamp: nil) {}
                } catch is LocalFile.Placeholder where allowCloudDownload {
                    self.inlinePreview.show(hit, kind: .windowHandoff, allowCloudDownload: true, query: self.model.query)
                    self.updatePresentation()
                    return
                } catch {
                    self.model.previewFailed()
                    return
                }
                let trimmedQuery = self.model.query.trimmingCharacters(in: .whitespacesAndNewlines)
                let highlight = hit.isSemanticCandidate ? hit.snippet : (trimmedQuery.isEmpty ? hit.snippet : trimmedQuery)
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    let context = await self.engine.excerpt(path: hit.path, query: highlight, snippet: hit.snippet)
                    guard self.searchPresented, !self.model.scopePending, self.model.containsCurrentFile(hit),
                          self.model.selectedResult?.id == hit.id else { return }
                    self.presentResolvedLocalPreview(hit, at: url, context: context, allowCloudDownload: allowCloudDownload)
                }
                return
            }
            self.presentResolvedLocalPreview(hit, at: url, context: nil, allowCloudDownload: allowCloudDownload)
        }
    }

    private func presentResolvedLocalPreview(_ hit: SearchHit, at url: URL, context: String?, allowCloudDownload: Bool) {
        do {
            try showLocalPreview(hit, at: url, context: context)
        } catch is LocalFile.Placeholder where allowCloudDownload {
            inlinePreview.show(hit, kind: .windowHandoff, allowCloudDownload: true, query: model.query)
            updatePresentation()
        } catch {
            model.previewFailed()
        }
    }

    private func previewMetrics() -> (visible: NSRect, maxSize: NSSize, scale: CGFloat) {
        let activeScreen = panel.screen
            ?? NSScreen.screens.first(where: { $0.frame.contains(NSEvent.mouseLocation) })
            ?? NSScreen.main
        let visible = activeScreen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        let maxSize = NSSize(width: min(visible.width * 0.78, 1100), height: min(visible.height * 0.80, 860))
        let scale = activeScreen?.backingScaleFactor ?? 2
        return (visible, maxSize, scale)
    }

    private func presentLocalPreview(_ preview: LocalPreviewPanel, on visible: NSRect) {
        localPreview?.close()
        localPreview = preview
        preview.onToggle = { [weak self] in self?.closeLocalPreview() }
        preview.delegate = self
        #if LUMEN_SMOKE
        if smoke == nil {
            preview.setFrameOrigin(NSPoint(x: visible.midX - preview.frame.width / 2,
                                           y: visible.midY - preview.frame.height / 2))
            makeLocalPreviewKey()
        } else {
            preview.setFrameOrigin(NSPoint(x: -12_000, y: -12_000))
        }
        #else
        preview.setFrameOrigin(NSPoint(x: visible.midX - preview.frame.width / 2,
                                       y: visible.midY - preview.frame.height / 2))
        makeLocalPreviewKey()
        #endif
    }

    private func showLocalPreview(_ hit: SearchHit, at url: URL, context: String? = nil) throws {
        let metrics = previewMetrics()
        let trimmedQuery = model.query.trimmingCharacters(in: .whitespacesAndNewlines)
        let highlight = hit.isSemanticCandidate ? hit.snippet : (trimmedQuery.isEmpty ? hit.snippet : trimmedQuery)
        guard let preview = try inlinePreview.withResidentFile(url, expectedStamp: nil, {
            LocalPreviewPanel(url: url, title: hit.name, page: hit.pdf_page,
                              highlight: highlight, snippet: hit.snippet,
                              context: context, isRelated: hit.isSemanticCandidate,
                              chinese: model.zh,
                              maxSize: metrics.maxSize, backingScale: metrics.scale)
        }) else { throw PreviewFailure.invalidContent }
        presentLocalPreview(preview, on: metrics.visible)
    }

    private func previewClipboardItem(_ item: ClipboardItem) {
        guard searchPresented, commands.isClipboardCommand, item.text == nil else { return }
        if localPreview != nil { closeLocalPreview(); return }
        let metrics = previewMetrics()
        if let path = item.filePath {
            let url = URL(fileURLWithPath: path)
            do {
                guard let preview = try inlinePreview.withResidentFile(url, expectedStamp: nil, {
                    LocalPreviewPanel(url: url, title: url.lastPathComponent,
                                      chinese: model.zh,
                                      maxSize: metrics.maxSize, backingScale: metrics.scale)
                }) else { model.previewFailed(); return }
                presentLocalPreview(preview, on: metrics.visible)
            } catch {
                model.previewFailed()
            }
            return
        }
        let store = clipboard.store
        let expectedID = item.id
        Task.detached(priority: .utility) {
            guard let data = try? store.image(id: expectedID), let image = NSImage(data: data) else { return }
            await MainActor.run { [weak self] in
                guard let self, self.searchPresented, self.commands.isClipboardCommand,
                      self.commands.previewableClip?.id == expectedID,
                      let preview = LocalPreviewPanel(image: image, title: self.model.t("剪贴板图片", "Clipboard Image"),
                                                      maxSize: metrics.maxSize, backingScale: metrics.scale) else { return }
                self.presentLocalPreview(preview, on: metrics.visible)
            }
        }
    }

    func makeLocalPreviewKey() {
        guard let localPreview else { return }
        localPreview.makeKeyAndOrderFront(nil)
    }

    private func chooseQuicklinkFolder(_ complete: @escaping (URL) -> Void) {
        guard let settings else { return }
        #if LUMEN_SMOKE
        if let smoke {
            if let folder = smoke.chosenQuicklinkFolder { complete(folder) }
            return
        }
        #endif
        let picker = NSOpenPanel()
        picker.canChooseDirectories = true
        picker.canChooseFiles = false
        picker.allowsMultipleSelection = false
        picker.resolvesAliases = false
        picker.beginSheetModal(for: settings) { response in
            if response == .OK, let url = picker.url { complete(url) }
        }
    }

    func chooseScriptsFolder() {
        guard let settings else { return }
        #if LUMEN_SMOKE
        if let smoke {
            if let folder = smoke.chosenScriptsFolder { scriptCatalog.selectFolder(folder) }
            return
        }
        #endif
        let picker = NSOpenPanel()
        picker.canChooseDirectories = true
        picker.canChooseFiles = false
        picker.allowsMultipleSelection = false
        picker.resolvesAliases = false
        picker.directoryURL = scriptCatalog.folder.map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? LauncherScriptFiles.suggestedFolder.deletingLastPathComponent()
        picker.beginSheetModal(for: settings) { [weak self] response in
            if response == .OK, let url = picker.url { self?.scriptCatalog.selectFolder(url) }
        }
    }

    func externalVolumeStateChanged() {
        model.externalVolumesChanged()
        if settings?.isVisible == true, settingsSession.page == .index { externalVolumes.reload() }
    }

    @objc func showSettings() { presentSettings(page: nil) }

    @objc func showAgentWindow() {
        if searchPresented { dismissSearch() }
        agentWindow.show()
    }

    func escalateOrOpenAgentWindow() {
        let scope = model.activeScopedDirectory
        if let transient = commands.transientSnapshot {
            dismissSearch()
            agentStore.promoteTransientTurn(transient)
            return
        }
        if case .question(let question) = commands.resolution {
            dismissSearch()
            agentWindow.show(initialPrompt: question, workspace: scope)
            return
        }
        dismissSearch()
        agentWindow.show(workspace: scope)
    }

    @objc private func checkForUpdatesFromMenu() {
        presentSettings(page: .advanced)
        updateSettings.checkIfIdle()
    }

    private func startAutomaticUpdates() {
        #if LUMEN_SMOKE
        if smoke == nil {
            LauncherUpdater.cleanupStaleBackups()
        }
        #else
        LauncherUpdater.cleanupStaleBackups()
        #endif
        updateSettings.startAutomaticChecks()
        updateSettings.$release.dropFirst().sink { [weak self] _ in
            self?.scheduleStatusMenuUpdate()
        }.store(in: &cancellables)
    }

    private var isQuestion: Bool {
        if case .question = commands.resolution { return true }
        return false
    }

    private func showSearchSettings() {
        switch panelState.mode {
        case .browserTabs:
            settingsSession.pendingAnchorID = "settings-sec-browser-tabs"
            presentSettings(page: .general)
        case .clipboard, .window:
            presentSettings(page: .general)
        case .imageSetup: presentSettings(page: .index)
        case .translation: presentSettings(page: .translation)
        case .commandCard: presentSettings(page: isQuestion ? .translation : nil)
        case .search: presentSettings(page: model.isImageSearch ? .index : nil)
        case .scriptOutput, .definition: presentSettings(page: nil)
        }
    }

    private func presentSettings(page: SettingsPage?) {
        windowManagement.refreshPermissions()
        if let page, page != settingsSession.page { settingsSession.page = page }
        else if settingsSession.page == .index, settings?.isVisible != true { externalVolumes.reload() }
        #if LUMEN_SMOKE
        if smoke == nil { NSApp.activate() }
        #else
        NSApp.activate()
        #endif
        if settings == nil {
            let window = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 780, height: 620),
                                 styleMask: [.titled, .closable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
            window.titlebarAppearsTransparent = true
            window.titleVisibility = .hidden
            window.isReleasedWhenClosed = false
            window.hidesOnDeactivate = false
            window.contentMinSize = NSSize(width: 740, height: 560)
            window.delegate = self
            let updates: UpdateSettings? = updateSettings
            window.contentView = NSHostingView(rootView: LauncherSettings(
                model: model,
                indexStatus: model.indexStatus,
                session: settingsSession,
                translation: translation,
                volumes: externalVolumes,
                images: imageSearch,
                clipboard: clipboard,
                windowManagement: windowManagement,
                tilingHotKeys: tilingHotKeys,
                scriptCatalog: scriptCatalog,
                updates: updates,
                chooseScriptsFolder: { [weak self] in self?.chooseScriptsFolder() },
                chooseImageFolder: { [weak self] in self?.chooseImageResource(folder: true) },
                chooseImageProjector: { [weak self] in self?.chooseImageResource(folder: false) },
                chooseQuicklinkFolder: { [weak self] in self?.chooseQuicklinkFolder($0) },
                recordShortcut: { [weak self] in self?.recordShortcut($0) },
                selectDoubleTapShortcut: { [weak self] in self?.selectDoubleTapShortcut($0) },
                disableShortcut: { [weak self] in self?.disableShortcut() },
                recordClipboardShortcut: { [weak self] in self?.recordClipboardShortcut($0) },
                clearClipboardShortcut: { [weak self] in self?.clearClipboardShortcut() },
                recordTilingShortcut: { [weak self] action, event in self?.recordTilingShortcut(action, event: event) },
                clearTilingShortcut: { [weak self] action in self?.tilingHotKeys.clear(action) },
                onShortcutRecordingChanged: { [weak self] active in self?.setShortcutRecording(active) },
                openQuickTour: { [weak self] in self?.presentQuickTour() },
                chooseDirectories: { [weak self] in self?.chooseSettingsDirectories($0) },
                chooseDiagnosticFile: { [weak self] in self?.chooseDiagnosticFile() },
                exportDiagnostics: { [weak self] in self?.exportDiagnosticsReport() }
            ))
            #if LUMEN_SMOKE
            if smoke == nil { window.center() }
            else { window.setFrameOrigin(NSPoint(x: -12_000, y: -12_000)) }
            #else
            window.center()
            #endif
            settings = window
        }
        settings?.title = model.t("Lumen 设置", "Lumen Settings")
        model.setSettingsPresented(true)
        #if LUMEN_SMOKE
        if smoke == nil { settings?.makeKeyAndOrderFront(nil) }
        #else
        settings?.makeKeyAndOrderFront(nil)
        #endif
        let preservePermissionIssue = windowManagement.issue == .permissionRequired
        if searchPresented { dismissSearch() }
        if preservePermissionIssue && windowManagement.isTrusted != true {
            windowManagement.issue = .permissionRequired
        }
    }

    func chooseImageResource(folder: Bool) {
        guard let settings else { return }
        #if LUMEN_SMOKE
        if let smoke {
            if folder, let url = smoke.chosenImageFolder { imageSearch.setFolder(url) }
            else if !folder, let url = smoke.chosenImageProjector { imageSearch.setProjector(url) }
            return
        }
        #endif
        let picker = NSOpenPanel()
        picker.canChooseFiles = !folder
        picker.canChooseDirectories = folder
        picker.resolvesAliases = false
        picker.canDownloadUbiquitousContents = false
        picker.beginSheetModal(for: settings) { [weak self] result in
            guard result == .OK, let url = picker.url else { return }
            if folder { self?.imageSearch.setFolder(url) } else { self?.imageSearch.setProjector(url) }
        }
    }

    func chooseSettingsDirectories(_ group: ScopeFolders) {
        guard let settings else { return }
        #if LUMEN_SMOKE
        if let smoke {
            if let urls = smoke.chosenSettingsDirectories {
                smoke.chosenSettingsDirectories = nil
                settingsSession.add(urls, to: group)
            }
            return
        }
        #endif
        let open = NSOpenPanel()
        open.canChooseFiles = false
        open.canChooseDirectories = true
        open.allowsMultipleSelection = true
        open.resolvesAliases = false
        open.prompt = model.t("添加", "Add")
        open.message = model.t("选择要添加的目录。更改会在应用后生效。",
                               "Choose folders to add. Changes take effect when you apply them.")
        open.beginSheetModal(for: settings) { [weak self] result in
            guard result == .OK else { return }
            self?.settingsSession.add(open.urls, to: group)
        }
    }

    func chooseDiagnosticFile() {
        guard let settings, !model.scopePending else { return }
        #if LUMEN_SMOKE
        if let smoke {
            if let file = smoke.chosenDiagnosticFile {
                smoke.chosenDiagnosticFile = nil
                diagnoseFile(file)
            }
            return
        }
        #endif
        let open = NSOpenPanel()
        open.canChooseFiles = true
        open.canChooseDirectories = false
        open.resolvesAliases = false
        open.prompt = model.t("检查", "Check")
        open.message = model.t("选择一个要查看索引状态的文件。", "Choose a file to check its indexing status.")
        open.beginSheetModal(for: settings) { [weak self] result in
            guard result == .OK, let file = open.url else { return }
            self?.diagnoseFile(file)
        }
    }

    private func diagnoseFile(_ url: URL) {
        guard !clipboard.store.contains(url) else { model.clearFileDiagnosis(); return }
        model.diagnoseFile(url)
    }

    func exportDiagnosticsReport() -> String? {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = LauncherDiagnostics.defaultFileName()
        panel.allowedContentTypes = [.plainText]
        panel.title = model.t("导出脱敏诊断报告", "Export Redacted Diagnostics")
        panel.message = model.t(
            "报告仅包含版本、硬件架构、状态计数与脱敏错误日志，不含文件名、搜索词、剪贴板或密钥。",
            "Includes version, hardware/arch, status counts, and redacted errors only — no file names, queries, clipboard, or keys."
        )
        guard panel.runModal() == .OK, let url = panel.url else { return nil }
        let report = LauncherDiagnostics.buildReport(
            model: model,
            indexStatus: model.indexStatus,
            updates: updateSettings,
            volumes: externalVolumes,
            gemmaAssets: GemmaAssetManager.shared
        )
        do {
            try LauncherDiagnostics.exportReport(report, to: url)
            return model.t("已导出脱敏诊断报告：\(url.lastPathComponent)", "Exported diagnostics report: \(url.lastPathComponent)")
        } catch {
            LauncherDiagnostics.shared.record(level: "ERROR", component: "diagnostics", message: "export failed: \(error.localizedDescription)")
            return "error:" + model.t("导出失败：\(error.localizedDescription)", "Export failed: \(error.localizedDescription)")
        }
    }

    func windowWillClose(_ notification: Notification) {
        if let localPreview, (notification.object as? NSWindow) === localPreview {
            self.localPreview = nil
            dismissSearchIfFocusLeft()
        }
        if let settings, (notification.object as? NSWindow) === settings {
            model.setSettingsPresented(false)
            settings.makeFirstResponder(nil)
            activeShortcutRecorders = 0
            globalHotKey.resume()
            clipboardHotKey.resume()
            tilingHotKeys.resumeAll()
            settingsSession.pendingSnippetContent = nil
            translation.endSettingsSession()
            model.clearFileDiagnosis()
        }
    }

    @objc func showTranslation() {
        showSearch()
        if model.activeContext == nil {
            triggerOnDemandDeepSelectionRetry(autoTranslate: true)
        }
        guard let editor = searchField.currentEditor() as? NSTextView, !editor.hasMarkedText() else { return }
        editor.insertText("tr ", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
    }

    private func activateTranslation() {
        guard searchPresented, translation.activity == nil, let command = translation.command, searchText == command.raw,
              (panel.firstResponder as? NSTextView)?.hasMarkedText() != true else { return }
        selectionContextBridge.markClipboardContextHandled(for: model.activeContext, pasteboard: selectionContextPasteboard)
        if translation.output.isEmpty {
            translation.translate()
        } else {
            if ClipboardManager.writeInternalString(translation.output, to: targetPasteboard) {
                translation.noteCopied()
                emitClipboardFeedback(.copied, key: ClipboardManager.feedbackKey(forText: translation.output))
            }
        }
    }

    private func replaceTranslationSelectionIfAvailable() -> Bool {
        guard searchPresented,
              case .translation(let command) = panelState.mode,
              searchText == command.raw,
              !translation.output.isEmpty,
              model.activeContext?.canReplaceInPlace == true,
              (panel.firstResponder as? NSTextView)?.hasMarkedText() != true else {
            return false
        }
        guard ClipboardManager.writeInternalString(translation.output, to: targetPasteboard) else {
            return false
        }
        translation.noteCopied()
        dismissAndPaste()
        return true
    }

    private func handleShiftTabNavigation() -> Bool {
        guard searchPresented,
              commands.isClipboardCommand,
              !contextActions.isOpen,
              !commands.isEditingClipboard else { return false }
        cycleClipboardFilter(delta: -1)
        return true
    }

    func selectFileSortOrder(_ order: SearchSortOrder) {
        guard panelState.mode == .search, !model.isImageSearch else { return }
        model.setFileSortOrder(order)
        if searchField.stringValue != model.query {
            if let editor = searchField.currentEditor() as? NSTextView {
                editor.string = model.query
                editor.setSelectedRange(NSRange(location: model.query.utf16.count, length: 0))
            }
            searchField.stringValue = model.query
            commands.update(.search, raw: model.query, catalog: catalog)
        }
        updatePresentation()
        focusSearch()
    }

    func selectClipboardFilter(_ kind: ClipboardFilterKind) {
        guard commands.isClipboardCommand else { return }
        commands.setClipboardFilterKind(kind, items: clipboard.items)
        scheduleEnrichedClipboardSearch()
        updatePresentation()
        focusSearch()
    }

    func selectClipboardSort(_ sort: SearchSortOrder) {
        guard commands.isClipboardCommand else { return }
        let raw = searchText
        let cleaned = ClipboardItem.strippingSortTokens(from: raw)
        commands.clipboardSortOrder = sort
        if cleaned != raw {
            if let editor = searchField.currentEditor() as? NSTextView {
                editor.string = cleaned
                editor.setSelectedRange(NSRange(location: cleaned.utf16.count, length: 0))
            }
            searchField.stringValue = cleaned
            literalCommand = nil
            searchFieldAction()
            if commands.clipboardEffectiveSort != sort {
                commands.setClipboardSortOrder(sort, items: clipboard.items)
                scheduleEnrichedClipboardSearch()
            }
        } else {
            commands.setClipboardSortOrder(sort, items: clipboard.items)
            scheduleEnrichedClipboardSearch()
        }
        updatePresentation()
        focusSearch()
    }

    func cycleClipboardFilter(delta: Int) {
        guard commands.isClipboardCommand else { return }
        commands.cycleClipboardFilterKind(delta: delta, items: clipboard.items)
        scheduleEnrichedClipboardSearch()
        updatePresentation()
        focusSearch()
    }

    func syncClipboardIndexingCapabilities() {
        let docsEnabled = model.gemmaCoverage?.documents_enabled
        let allowFileBody = docsEnabled != false
        let validOpenAI = model.textEmbeddingBackend.mode == .localOpenAI
            && model.textEmbeddingBackend.isValidLocalOpenAI(allowLanHttp: engine.allowLanHttp)
        let allowTextSemantic = (model.localModelState == .ready || validOpenAI)
            && docsEnabled == true
            && !model.indexStatus.embeddingPaused
        let imageProjector: URL? = imageSearch.readyProjector
            ?? ((imageSearch.scope?.hasFolders == true) ? imageSearch.projector : nil)
        let allowImageSemantic = imageProjector != nil
        let autoBackgroundOCR = docsEnabled == true || allowImageSemantic

        clipboard.indexingCapabilities = ClipboardIndexingCapabilities(
            allowFileBody: allowFileBody,
            allowTextSemantic: allowTextSemantic,
            allowImageSemantic: allowImageSemantic,
            autoBackgroundOCR: autoBackgroundOCR,
            gemmaHome: engine.installedGemmaHome?.path,
            projectorPath: imageProjector?.path,
            openAIURL: validOpenAI ? model.textEmbeddingBackend.trimmedBaseURL : nil,
            openAIModel: validOpenAI ? model.textEmbeddingBackend.trimmedModel : nil,
            allowLanHttp: validOpenAI && engine.allowLanHttp,
            isLowPowerMode: powerMonitor.isLowPowerMode
        )
    }

    private func cancelEnrichedClipboardSearch() {
        clipboardEnrichedSearchGeneration &+= 1
        clipboardEnrichedSearchTask?.cancel()
        clipboardEnrichedSearchTask = nil
    }

    private func scheduleEnrichedClipboardSearch() {
        cancelEnrichedClipboardSearch()
        guard searchPresented,
              commands.isClipboardCommand,
              case .clipboard(let rawQuery) = commands.resolution else { return }
        guard commands.clipboardEligibleForEnriched, !clipboard.items.isEmpty else { return }
        let caps = clipboard.indexingCapabilities
        guard caps.allowFileBody || caps.allowTextSemantic || caps.allowImageSemantic else { return }

        let generation = clipboardEnrichedSearchGeneration
        let clearGeneration = clipboard.clearGeneration
        let uiFilter = commands.clipboardFilterKind
        let liveClips = clipboard.liveClipRefs()
        let vectorsDBPath = clipboard.store.vectorsDatabaseURL.path
        let allowFileBody = caps.allowFileBody
        let allowTextSemantic = caps.allowTextSemantic
        let allowImageSemantic = caps.allowImageSemantic
        let limit = max(clipboard.items.count, 50)
        let now = Date.now
        let timeZone = TimeZone.current

        clipboardEnrichedSearchTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(120))
            guard let self,
                  !Task.isCancelled,
                  self.clipboardEnrichedSearchGeneration == generation,
                  self.clipboard.clearGeneration == clearGeneration,
                  self.searchPresented,
                  self.commands.isClipboardCommand else { return }
            let hits = await self.engine.searchClipboardEnriched(
                query: rawQuery,
                uiFilter: uiFilter,
                vectorsDBPath: vectorsDBPath,
                liveClips: liveClips,
                allowFileBody: allowFileBody,
                allowTextSemantic: allowTextSemantic,
                allowImageSemantic: allowImageSemantic,
                limit: limit,
                now: now,
                timeZone: timeZone
            )
            guard !Task.isCancelled,
                  self.clipboardEnrichedSearchGeneration == generation,
                  self.clipboard.clearGeneration == clearGeneration,
                  self.searchPresented,
                  self.commands.isClipboardCommand else { return }
            self.clipboardEnrichedSearchTask = nil
            if !hits.isEmpty {
                self.commands.applyEnrichedClipboardHits(hits, items: self.clipboard.items)
                self.updatePresentation()
            }
        }
    }

    @objc func toggleClipboardSearch() {
        if searchPresented && commands.isClipboardCommand {
            dismissSearch()
        } else {
            showClipboardSearch()
        }
    }

    func toggleClipboardHistory() { toggleClipboardSearch() }

    func showClipboardSearch() {
        browsingHistory = true
        showSearch()
        model.clearDirectoryScope()
        model.setFileDialogContext(nil, finderFolders: [])
        model.setActiveContext(nil)
        clipboard.loadHistory()
        imageSearch.ensureStatus()
        setSearchFieldAndRoute("")
        commands.updateClipboard(clipboard.items, resetSelection: true)
        scheduleEnrichedClipboardSearch()
        updatePresentation()
    }

    private func focusClipboardInlineEditor() {
        guard searchPresented, commands.isClipboardCommand, commands.isEditingClipboard else { return }
        panel.contentView?.layoutSubtreeIfNeeded()
        let searchEditor = searchField.currentEditor()
        func findEditableTextView(in view: NSView) -> NSTextView? {
            if let tv = view as? NSTextView, tv !== searchEditor, tv.isEditable {
                return tv
            }
            for subview in view.subviews {
                if let found = findEditableTextView(in: subview) {
                    return found
                }
            }
            return nil
        }
        if let root = panel.contentView, let tv = findEditableTextView(in: root) {
            if panel.firstResponder !== tv {
                panel.makeFirstResponder(tv)
            }
        }
    }

    private func saveActiveClipboardEditIfNeeded() -> Bool {
        guard searchPresented, commands.isClipboardCommand, let id = commands.editingClipboardID else { return false }
        guard clipboardEditSaveTask == nil, !commands.isSavingClipboardEdit else { return true }
        let draft = commands.editingClipboardDraft
        guard !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            commands.setClipboardEditError(model.t("内容不能为空。", "Text cannot be empty."))
            return true
        }
        let presentation = searchPresentationGeneration
        let expectedGeneration = clipboard.clearGeneration
        commands.setSavingClipboardEdit(true)
        clipboardEditSaveToken &+= 1
        let token = clipboardEditSaveToken
        clipboardEditSaveTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer {
                if self.clipboardEditSaveToken == token {
                    self.clipboardEditSaveTask = nil
                    self.commands.setSavingClipboardEdit(false)
                }
            }
            let updated = await self.clipboard.updateText(id: id, text: draft)
            guard !Task.isCancelled,
                  self.searchPresented,
                  self.searchPresentationGeneration == presentation,
                  self.clipboard.clearGeneration == expectedGeneration,
                  self.commands.isClipboardCommand,
                  self.commands.editingClipboardID == id else { return }
            if updated {
                self.commands.cancelClipboardEdit()
                self.commands.updateClipboard(self.clipboard.items)
                self.commands.chooseClipboard(id)
                self.focusSearch()
            } else {
                self.commands.setClipboardEditError(self.model.t("无法保存更改。", "Could not save changes."))
            }
        }
        return true
    }

    func setShortcutRecording(_ active: Bool) {
        if active {
            activeShortcutRecorders += 1
            globalHotKey.suspend()
            clipboardHotKey.suspend()
            tilingHotKeys.suspendAll()
        } else {
            activeShortcutRecorders = max(0, activeShortcutRecorders - 1)
            if activeShortcutRecorders == 0 {
                globalHotKey.resume()
                clipboardHotKey.resume()
                tilingHotKeys.resumeAll()
            }
        }
    }

    private func triggerGlobalTilingHotKey(_ action: TilingHotKeyAction) {
        if searchPresented {
            dismissSearch()
        }
        windowManagement.captureTarget()
        windowManagement.perform(action.windowCommand) { [weak self] issue in
            guard let self else { return }
            if issue == .permissionRequired {
                self.windowManagement.issue = .permissionRequired
                self.presentSettings(page: .general)
            }
        }
    }

    func recordTilingShortcut(_ action: TilingHotKeyAction, event: NSEvent) {
        tilingHotKeys.record(
            event: event,
            for: action,
            model: model,
            mainHotKey: configuredKey,
            clipboardHotKey: configuredClipboardKey
        )
    }

    func presentQuickTour() {
        onboardingController.showQuickTour(model: model) { [weak self] prefix in
            guard let self else { return }
            DispatchQueue.main.async {
                self.showSearch()
                self.setSearchFieldAndRoute(prefix)
                self.panel.makeKeyAndOrderFront(nil)
                self.focusSearch()
            }
        }
    }

    private func toggleFloatingPreviewAction() -> Bool {
        let state = panelState
        if case .contextMenu = state.overlay { return false }
        if localPreview != nil {
            closeLocalPreview()
            return true
        }
        if state.mode == .clipboard, let clip = commands.previewableClip {
            previewClipboardItem(clip)
            return true
        }
        guard state.mode == .search, case .file(let hit) = model.selectedResult else { return false }
        togglePreview(hit, native: true, allowCloudDownload: true)
        return true
    }

    func recordShortcut(_ event: NSEvent) {
        do {
            let key = try HotKey(event: event)
            if let tilingConflict = tilingHotKeys.conflictingAction(for: key) {
                throw HotKeyIssue.panelConflict(tilingConflict.title(model))
            }
            let conflictAction = model.keybindings.checkGlobalHotKeyConflict(key.label)
            try globalHotKey.set(key,
                                 panelConflictAction: conflictAction,
                                 panelConflictTitle: conflictAction?.title(model),
                                 conflictingHotKey: configuredClipboardKey,
                                 conflictingHotKeyTitle: model.t("剪贴板快捷键", "Clipboard Hotkey"),
                                 enforceDefaultCommaGuard: false)
            configuredKey = key
            model.set(\.hotKey, to: globalHotKey.shortcut)
            model.set(\.hotKeyIssue, to: nil)
            model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                      clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
            defaults?.set(try JSONEncoder().encode(key), forKey: "launcher.shortcut")
            defaults?.set(false, forKey: "launcher.shortcutDisabled")
        } catch {
            model.set(\.hotKeyIssue, to: error as? HotKeyIssue)
        }
    }

    func selectDoubleTapShortcut(_ modifier: DoubleTapModifier?) {
        if let modifier {
            do {
                let key = HotKey.doubleTap(modifier)
                let conflictAction = model.keybindings.checkGlobalHotKeyConflict(key.label)
                try globalHotKey.set(key,
                                     panelConflictAction: conflictAction,
                                     panelConflictTitle: conflictAction?.title(model),
                                     conflictingHotKey: configuredClipboardKey,
                                     conflictingHotKeyTitle: model.t("剪贴板快捷键", "Clipboard Hotkey"),
                                     enforceDefaultCommaGuard: false)
                configuredKey = key
                model.set(\.hotKey, to: globalHotKey.shortcut)
                model.set(\.hotKeyIssue, to: nil)
                model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                          clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
                defaults?.set(try JSONEncoder().encode(key), forKey: "launcher.shortcut")
                defaults?.set(false, forKey: "launcher.shortcutDisabled")
            } catch {
                model.set(\.hotKeyIssue, to: error as? HotKeyIssue)
            }
            return
        }

        // Switching back to standard shortcut mode from a double-tap trigger restores `.standard`.
        guard configuredKey?.doubleTap != nil || model.hotKey?.doubleTap != nil else { return }
        let fallback = HotKey.standard
        do {
            let conflictAction = model.keybindings.checkGlobalHotKeyConflict(fallback.label)
            try globalHotKey.set(fallback,
                                 panelConflictAction: conflictAction,
                                 panelConflictTitle: conflictAction?.title(model),
                                 conflictingHotKey: configuredClipboardKey,
                                 conflictingHotKeyTitle: model.t("剪贴板快捷键", "Clipboard Hotkey"),
                                 enforceDefaultCommaGuard: false)
            configuredKey = fallback
            model.set(\.hotKey, to: globalHotKey.shortcut)
            model.set(\.hotKeyIssue, to: nil)
            model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                      clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
            defaults?.set(try JSONEncoder().encode(fallback), forKey: "launcher.shortcut")
            defaults?.set(false, forKey: "launcher.shortcutDisabled")
        } catch {
            model.set(\.hotKeyIssue, to: error as? HotKeyIssue)
        }
    }

    func disableShortcut() {
        globalHotKey.disable()
        configuredKey = nil
        model.set(\.hotKey, to: nil)
        model.set(\.hotKeyIssue, to: nil)
        model.keybindings.refresh(globalHotKeyLabel: nil,
                                  clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
        defaults?.set(true, forKey: "launcher.shortcutDisabled")
    }

    func recordClipboardShortcut(_ event: NSEvent) {
        do {
            let key = try HotKey(event: event)
            if let tilingConflict = tilingHotKeys.conflictingAction(for: key) {
                throw HotKeyIssue.panelConflict(tilingConflict.title(model))
            }
            let conflictAction = model.keybindings.checkGlobalHotKeyConflict(key.label)
            try clipboardHotKey.set(key,
                                    panelConflictAction: conflictAction,
                                    panelConflictTitle: conflictAction?.title(model),
                                    conflictingHotKey: configuredKey,
                                    conflictingHotKeyTitle: model.t("全局快捷键", "Global Shortcut"),
                                    enforceDefaultCommaGuard: false)
            configuredClipboardKey = key
            model.set(\.clipboardHotKey, to: clipboardHotKey.shortcut)
            model.set(\.clipboardHotKeyIssue, to: nil)
            model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                      clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
            defaults?.set(try JSONEncoder().encode(key), forKey: Self.clipboardHotKeyDefaultsKey)
        } catch {
            model.set(\.clipboardHotKeyIssue, to: error as? HotKeyIssue)
        }
    }

    func clearClipboardShortcut() {
        clipboardHotKey.disable()
        configuredClipboardKey = nil
        model.set(\.clipboardHotKey, to: nil)
        model.set(\.clipboardHotKeyIssue, to: nil)
        model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                  clipboardHotKeyLabel: nil)
        defaults?.removeObject(forKey: Self.clipboardHotKeyDefaultsKey)
    }

    private func loadClipboardShortcut() {
        guard let saved = defaults?.data(forKey: Self.clipboardHotKeyDefaultsKey).flatMap({
            try? JSONDecoder().decode(HotKey.self, from: $0)
        }) else {
            configuredClipboardKey = nil
            model.set(\.clipboardHotKey, to: nil)
            model.set(\.clipboardHotKeyIssue, to: nil)
            return
        }
        configuredClipboardKey = saved
        do {
            let conflictAction = model.keybindings.checkGlobalHotKeyConflict(saved.label)
            try clipboardHotKey.set(saved,
                                    panelConflictAction: conflictAction,
                                    panelConflictTitle: conflictAction?.title(model),
                                    conflictingHotKey: configuredKey,
                                    conflictingHotKeyTitle: model.t("全局快捷键", "Global Shortcut"),
                                    enforceDefaultCommaGuard: false)
            model.set(\.clipboardHotKey, to: clipboardHotKey.shortcut)
            model.set(\.clipboardHotKeyIssue, to: nil)
            model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label,
                                      clipboardHotKeyLabel: clipboardHotKey.shortcut?.label)
        } catch {
            clipboardHotKey.disable()
            model.set(\.clipboardHotKey, to: nil)
            model.set(\.clipboardHotKeyIssue, to: error as? HotKeyIssue)
        }
    }

    private func loadShortcut() {
        guard defaults?.bool(forKey: "launcher.shortcutDisabled") != true else {
            model.keybindings.refresh(globalHotKeyLabel: nil)
            return
        }
        let saved = defaults?.data(forKey: "launcher.shortcut").flatMap {
            try? JSONDecoder().decode(HotKey.self, from: $0)
        }
        let shortcut = saved ?? .standard
        configuredKey = shortcut
        do {
            let conflictAction = model.keybindings.checkGlobalHotKeyConflict(shortcut.label)
            try globalHotKey.set(shortcut,
                                 panelConflictAction: conflictAction,
                                 panelConflictTitle: conflictAction?.title(model),
                                 enforceDefaultCommaGuard: false)
            model.set(\.hotKey, to: globalHotKey.shortcut)
            model.keybindings.refresh(globalHotKeyLabel: globalHotKey.shortcut?.label)
        } catch {
            model.set(\.hotKeyIssue, to: error as? HotKeyIssue)
            model.keybindings.refresh(globalHotKeyLabel: nil)
        }
    }

    private func updateCatalog(entries: [SavedShortcut]? = nil, includeOptionalLinks: Bool? = nil) {
        let resolvedEntries = entries ?? model.shortcuts.entries
        let resolvedOptional = includeOptionalLinks ?? model.shortcuts.includeOptionalLinks
        catalog = LumenCommandCatalog(includeOptionalLinks: resolvedOptional,
                                      additionalLinks: resolvedEntries.compactMap(\.queryLink),
                                      chinese: model.zh)
        if searchPresented { searchFieldAction() }
    }

    private func updateLanguage() {
        updateSearchField()
        updateCatalog()
        updateStatusMenu()
        installEditMenu()
        settings?.title = model.t("Lumen 设置", "Lumen Settings")
    }

    private func updateSearchField() {
        let placeholder: String
        if let currentFolder = model.activeScopeBreadcrumbs.last {
            placeholder = model.t("在「\(currentFolder)」中搜索", "Search in “\(currentFolder)”")
        } else {
            placeholder = model.t("搜索文件、应用和系统设置", "Search files, apps, and system settings")
        }
        if lastSearchFieldPlaceholder != placeholder {
            searchField.placeholderString = placeholder
            lastSearchFieldPlaceholder = placeholder
        }
        let accessibilityLabel = model.t("搜索", "Search")
        if lastSearchFieldAccessibilityLabel != accessibilityLabel {
            searchField.setAccessibilityLabel(accessibilityLabel)
            lastSearchFieldAccessibilityLabel = accessibilityLabel
        }
    }

    private func updateHeaderScopeUI() {
        updateSearchField()
        let breadcrumbs = model.activeScopeBreadcrumbs
        let hasScope = !breadcrumbs.isEmpty
        if let scopeChipHost {
            if hasScope {
                let nextState = (breadcrumbs: breadcrumbs, zh: model.zh)
                if lastHeaderScopeState?.breadcrumbs != nextState.breadcrumbs || lastHeaderScopeState?.zh != nextState.zh {
                    scopeChipHost.rootView = DirectoryScopeHeaderChip(breadcrumbs: breadcrumbs, chinese: model.zh) { [weak self] in
                        self?.clearDirectoryScopeFromChip()
                    }
                    scopeChipHost.invalidateIntrinsicContentSize()
                    lastHeaderScopeState = nextState
                }
                if scopeChipHost.isHidden { scopeChipHost.isHidden = false }
            } else {
                if !scopeChipHost.isHidden { scopeChipHost.isHidden = true }
                lastHeaderScopeState = nil
            }
            if searchFieldLeadingDefault?.isActive != !hasScope { searchFieldLeadingDefault?.isActive = !hasScope }
            if searchFieldLeadingAfterScope?.isActive != hasScope { searchFieldLeadingAfterScope?.isActive = hasScope }
        }
        let aliasFolder = hasScope ? nil : model.activeAliasFolder
        let hasAlias = aliasFolder != nil
        if let aliasPillHost {
            if let aliasFolder {
                let nextAlias = (title: aliasFolder.title, alias: aliasFolder.alias)
                if lastHeaderAliasState?.title != nextAlias.title || lastHeaderAliasState?.alias != nextAlias.alias {
                    aliasPillHost.rootView = FolderAliasHeaderPill(title: aliasFolder.title, alias: aliasFolder.alias)
                    aliasPillHost.invalidateIntrinsicContentSize()
                    lastHeaderAliasState = nextAlias
                }
                if aliasPillHost.isHidden { aliasPillHost.isHidden = false }
            } else {
                if !aliasPillHost.isHidden { aliasPillHost.isHidden = true }
                lastHeaderAliasState = nil
            }
            if searchFieldTrailingDefault?.isActive != !hasAlias { searchFieldTrailingDefault?.isActive = !hasAlias }
            if searchFieldTrailingBeforeAlias?.isActive != hasAlias { searchFieldTrailingBeforeAlias?.isActive = hasAlias }
        }
    }

    private func updateStatusMenu() {
        let menu = NSMenu()
        menu.addItem(withTitle: model.t("打开搜索", "Open Search"), action: #selector(showSearch), keyEquivalent: "").target = self
        buildIndexItem = menu.addItem(withTitle: model.t("在后台建立索引", "Build Index in Background"),
                                      action: #selector(startBackgroundIndex), keyEquivalent: "")
        buildIndexItem?.target = self
        menu.addItem(.separator())
        activityItem = menu.addItem(withTitle: "", action: nil, keyEquivalent: "")
        metricsItem = menu.addItem(withTitle: "", action: nil, keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: L10n.t("agent.menu_open"), action: #selector(showAgentWindow), keyEquivalent: "").target = self
        menu.addItem(withTitle: model.t("翻译…", "Translate…"), action: #selector(showTranslation), keyEquivalent: "").target = self
        menu.addItem(withTitle: model.t("设置…", "Settings…"), action: #selector(showSettings), keyEquivalent: "").target = self
        updateItem = menu.addItem(withTitle: model.t("检查更新…", "Check for Updates…"),
                                  action: #selector(checkForUpdatesFromMenu), keyEquivalent: "")
        updateItem?.target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: model.t("退出 Lumen", "Quit Lumen"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "").target = NSApp
        statusItem?.menu = menu
        statusMenu = menu
        updatePresentation()
    }

    var statusBarSymbol: String {
        if let silent = commands.visibleExecution == nil ? commands.execution : nil {
            if silent.running { return "terminal" }
            if case .finished(let result) = silent.phase, result.succeeded { return "checkmark.circle" }
            return "exclamationmark.circle"
        }
        return "magnifyingglass"
    }

    var statusBarTitle: String { "" }

    private func updateStatusMenuPresentation() {
        let activity = model.activityTitle
        let metrics = model.activityMetrics
        let metricsTitle = metrics ?? ""
        if activityItem?.title != activity { activityItem?.title = activity }
        if metricsItem?.title != metricsTitle { metricsItem?.title = metricsTitle }
        if metricsItem?.isHidden != (metrics == nil) { metricsItem?.isHidden = metrics == nil }
        let hidesBuild = !model.canStartIndexFromLauncher
        if buildIndexItem?.isHidden != hidesBuild { buildIndexItem?.isHidden = hidesBuild }
        #if LUMEN_SMOKE
        let availableRelease = smoke == nil ? updateSettings.release : nil
        #else
        let availableRelease = updateSettings.release
        #endif
        let updateTitle = availableRelease.map { model.t("发现新版本 \($0.version)…", "Update Available (\($0.version))…") }
            ?? model.t("检查更新…", "Check for Updates…")
        if updateItem?.title != updateTitle { updateItem?.title = updateTitle }
        if let button = statusItem?.button {
            let silent = commands.visibleExecution == nil ? commands.execution : nil
            let summary = ["Lumen", silent?.status(chinese: model.zh) ?? activity, metrics].compactMap { $0 }.joined(separator: " · ")
            applyStatusBarButtonPresentation(button, symbol: statusBarSymbol, title: statusBarTitle, summary: summary)
        }
        if model.scopePending, imageSearch.building { imageSearch.stop() }
    }

    func applyStatusBarButtonPresentation(_ button: NSButton, symbol: String, title: String, summary: String) {
        if statusSymbol != symbol {
            button.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            button.image?.isTemplate = true
            statusSymbol = symbol
        }
        if button.title != title { button.title = title }
        // Never assign NSStatusBarButton.toolTip: AppKit's NSToolTipManager can orphan a
        // floating tooltip pill on the desktop during background status updates, auto-hide
        // menu bar transitions, or multi-display switches. Keep status in the menu & AX label.
        if button.toolTip != nil { button.toolTip = nil }
        if button.accessibilityLabel() != summary {
            button.setAccessibilityLabel(summary)
        }
    }

    private var bothSemanticQueuesPending: Bool {
        model.gemmaCoverage?.pending == true && model.gemmaCoverage?.limited == false &&
            model.imageCoverage?.pending == true && model.imageCoverage?.limited == false &&
            imageSearch.canAutoBuild
    }

    private func applyPowerMonitorState() {
        let cadence = powerMonitor.clipboardCadence
        clipboard.updatePollingCadence(interval: cadence.interval, tolerance: cadence.tolerance)
        selectionContextBridge.updatePollingCadence(interval: cadence.interval, tolerance: cadence.tolerance)
        engine.setSemanticIdleTimeout(powerMonitor.semanticIdleTimeoutSeconds)
        let deferHeavy = powerMonitor.shouldDeferHeavyBackgroundWork
        model.applyPowerState(
            onBattery: powerMonitor.isOnBattery,
            lowPowerMode: powerMonitor.isLowPowerMode,
            deferHeavyWork: deferHeavy,
            pausedForBatteryOnly: powerMonitor.isPausedForBatteryOnly,
            allowHeavyWorkOnBattery: powerMonitor.allowHeavyWorkOnBattery
        )
        if deferHeavy {
            if imageSearch.building {
                imageSearch.stop(refreshStatus: false)
            }
        } else {
            scheduleAutomaticImageIndexingIfReady()
        }
    }

    private func scheduleAutomaticImageIndexingIfReady() {
        guard model.canSearch, !model.scopePending, model.indexWork == nil,
              !model.isPowerDeferred,
              model.localModelState == .available || model.localModelState == .ready,
              model.embeddingState != .running, model.embeddingState != .verifying, model.embeddingState != .pausing,
              !model.isEmbeddingIndexingPaused,
              model.imageCoverage?.pending == true, model.imageCoverage?.limited == false,
              imageSearch.canAutoBuild else { return }
        if bothSemanticQueuesPending, backgroundIndexTurn == .text, (model.imageCoverage?.vectors ?? 0) > 0 {
            return
        }
        let currentVectors = model.imageCoverage?.vectors
        if model.imageCoverage?.vectors == 0,
           model.gemmaCoverage?.pending == true,
           model.gemmaCoverage?.limited == false {
            imageSearch.build(maxBatches: 4, existingVectors: currentVectors)
        } else if bothSemanticQueuesPending {
            imageSearch.build(maxBatches: 16, existingVectors: currentVectors)
        } else {
            imageSearch.build(existingVectors: currentVectors)
        }
    }

    private func updateSearchPresentation() {
        searchPresentationScheduled = false
        guard searchPresented else { return }
        applyPanelLayoutConstraints()
        updateHeaderScopeUI()
        let layoutMetrics = model.panelLayoutMetrics
        let pinnedApps = model.visibleResults.prefix(layoutMetrics.max_visible_rows).compactMap { row -> ActionMatch? in
            guard case .shortcut(let shortcut) = row, let action = model.application(for: shortcut) else { return nil }
            return ActionMatch(action: action, score: 0)
        }
        applicationIcons.update(for: model.launchMatches + pinnedApps)
        refreshInlinePreview()
        let state = panelState
        let geometryRows: [LauncherResult]
        switch state.mode {
        case .window:
            geometryRows = commands.windowRows.map(LauncherResult.action)
        case .browserTabs:
            geometryRows = commands.browserTabRows.map(LauncherResult.browserTab)
        default:
            geometryRows = model.visibleResults
        }
        let hasFilterHintBar: Bool = {
            guard state.overlay == .none else { return false }
            if state.mode == .search {
                return !(QueryFilterHints.suggestions(for: model.query)?.isEmpty ?? true)
            }
            if state.mode == .clipboard && !commands.isEditingClipboard {
                return !activeClipboardFilterHints().isEmpty
            }
            return false
        }()
        let hasExpandedCommandCard = state.mode == .commandCard
            && (commands.resolution == .discovery || commands.answer != .idle || !commands.ragCitations.isEmpty || commands.ragEmptyNotice != nil)
        let hasContextQuickActions = state.mode == .search
            && state.overlay == .none
            && !model.hasQuery
            && model.activeContext != nil
        let hasMultiSelectBar = state.mode == .search
            && state.overlay == .none
            && !model.selectedFilePaths.isEmpty
        let target = PanelGeometry.size(
            for: state,
            rows: geometryRows,
            showsResults: model.showsResults,
            needsAccessibility: windowManagement.issue == .permissionRequired,
            hasFileDialogBanner: model.activeFileDialog != nil,
            hasContextBanner: model.activeContext != nil,
            hasContextQuickActions: hasContextQuickActions,
            hasMultiSelectBar: hasMultiSelectBar,
            hasFilterHintBar: hasFilterHintBar,
            hasExpandedCommandCard: hasExpandedCommandCard,
            density: model.panelDensity,
            customWidth: model.panelCustomWidth
        )
        geometryController.applyTargetSize(target, to: panel, instant: isSmokeRun)
    }

    private func applyPanelLayoutConstraints() {
        let metrics = model.panelLayoutMetrics
        let headerTopInset = max(4, (metrics.headerHeight - 32) / 2)
        if searchFieldTopConstraint?.constant != headerTopInset {
            searchFieldTopConstraint?.constant = headerTopInset
        }
        if resultsTopConstraint?.constant != metrics.headerHeight {
            resultsTopConstraint?.constant = metrics.headerHeight
        }
    }

    private func handlePanelLayoutConfigChanged() {
        applyPanelLayoutConstraints()
        if searchPresented {
            updateSearchPresentation()
        } else {
            let metrics = model.panelLayoutMetrics
            geometryController.resetHiddenPanelToCompactSize(
                CGSize(width: metrics.defaultWidth,
                       height: metrics.headerHeight + metrics.footerHeight),
                on: panel
            )
        }
    }

    private func updatePresentation() {
        updateStatusMenuPresentation()
        updateSearchPresentation()
    }

    private func installEditMenu() {
        let main = NSMenu()
        let application = NSMenuItem()
        let appMenu = NSMenu()
        let settingsItem = appMenu.addItem(withTitle: model.t("设置…", "Settings…"), action: #selector(showSettings),
                                           keyEquivalent: ",")
        settingsItem.target = self
        settingsMenuItem = settingsItem
        syncSettingsMenuKeyEquivalent()
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: model.t("退出 Lumen", "Quit Lumen"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        application.submenu = appMenu
        main.addItem(application)

        let edit = NSMenuItem()
        let commands = NSMenu(title: model.t("编辑", "Edit"))
        commands.addItem(withTitle: model.t("撤销", "Undo"), action: Selector(("undo:")), keyEquivalent: "z")
        let redo = commands.addItem(withTitle: model.t("重做", "Redo"), action: Selector(("redo:")), keyEquivalent: "z")
        redo.keyEquivalentModifierMask = [.command, .shift]
        commands.addItem(.separator())
        commands.addItem(withTitle: model.t("剪切", "Cut"), action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        commands.addItem(withTitle: model.t("复制", "Copy"), action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        commands.addItem(withTitle: model.t("粘贴", "Paste"), action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        commands.addItem(withTitle: model.t("全选", "Select All"), action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        edit.submenu = commands
        main.addItem(edit)
        NSApp.mainMenu = main
    }

    private func syncSettingsMenuKeyEquivalent() {
        guard let item = settingsMenuItem else { return }
        let spec = model.keybindings.canonical(for: .openSettings)
        let mapped = KeybindingEventCodec.menuKeyEquivalent(for: spec)
        item.keyEquivalent = mapped.key
        item.keyEquivalentModifierMask = mapped.modifiers
    }
}

@MainActor
final class SearchField: NSTextField {
    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshTextColor()
    }

    func refreshTextColor() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let color = NSColor(cgColor: NSColor.labelColor.cgColor) ?? .labelColor
            textColor = color
            if let editor = currentEditor() as? NSTextView {
                editor.textColor = color
                editor.insertionPointColor = color
            }
        }
    }
}

@MainActor
final class SearchBackdrop: NSView {
    static let cornerRadius: CGFloat = 16
    let effect = NSVisualEffectView()
    private let specularRimLayer = CALayer()
    private var lastLayoutBounds: NSRect = .zero
    private var transparencyChange: AnyCancellable?
    var appearanceChanged: (() -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.cornerRadius = Self.cornerRadius
        layer?.cornerCurve = .continuous
        layer?.masksToBounds = true
        effect.material = .popover
        effect.blendingMode = .behindWindow
        effect.state = .active
        effect.maskImage = Self.roundedMask(radius: Self.cornerRadius)
        effect.autoresizingMask = [.width, .height]
        effect.frame = bounds
        addSubview(effect)

        specularRimLayer.backgroundColor = nil
        specularRimLayer.cornerRadius = Self.cornerRadius
        specularRimLayer.cornerCurve = .continuous
        specularRimLayer.borderWidth = 0.5
        specularRimLayer.zPosition = 100
        layer?.addSublayer(specularRimLayer)
        updateSpecularRimColor()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func layout() {
        super.layout()
        guard bounds != lastLayoutBounds else { return }
        lastLayoutBounds = bounds
        effect.frame = bounds
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        specularRimLayer.frame = bounds
        CATransaction.commit()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        appearanceChanged?()
        updateSpecularRimColor()
        transparencyChange = NSWorkspace.shared.notificationCenter
            .publisher(for: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.refreshTransparency() }
        refreshTransparency()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        appearanceChanged?()
        updateSpecularRimColor()
        refreshTransparency()
    }

    private func updateSpecularRimColor() {
        let isDark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let highContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
        specularRimLayer.borderWidth = highContrast ? 1.0 : 0.5
        if isDark {
            specularRimLayer.borderColor = NSColor(srgbRed: 1, green: 1, blue: 1, alpha: highContrast ? 0.34 : 0.18).cgColor
        } else {
            specularRimLayer.borderColor = NSColor(srgbRed: 0.11, green: 0.10, blue: 0.09, alpha: highContrast ? 0.28 : 0.12).cgColor
        }
    }

    func refreshTransparency() {
        updateSpecularRimColor()
        let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency
        let material: NSVisualEffectView.Material = reduced ? .windowBackground : .popover
        let blending: NSVisualEffectView.BlendingMode = reduced ? .withinWindow : .behindWindow
        guard effect.material != material || effect.blendingMode != blending else { return }
        effect.material = material
        effect.blendingMode = blending
        effect.maskImage = Self.roundedMask(radius: Self.cornerRadius)
        window?.invalidateShadow()
    }

    private static func roundedMask(radius: CGFloat) -> NSImage {
        let side = radius * 2 + 2
        let image = NSImage(size: NSSize(width: side, height: side), flipped: false) { rect in
            NSColor.black.setFill()
            NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
            return true
        }
        image.capInsets = NSEdgeInsets(top: radius, left: radius, bottom: radius, right: radius)
        image.resizingMode = .stretch
        return image
    }
}

enum PanelListNavigation {
    case step(Int)
    case page(Int)
    case home
    case end
}

@MainActor
final class SearchPanel: NSPanel {
    var browsing = false
    var isSearchFieldClick: ((NSPoint) -> Bool)?
    var isHeaderResetClick: ((NSPoint) -> Bool)?
    var onResetPosition: (() -> Void)?
    var onTab: (() -> Bool)?
    var onShiftTab: (() -> Bool)?
    var onClipboardDeleteKey: ((NSEvent) -> Bool)?
    var onSpace: (() -> Bool)?
    var onCancel: (() -> Void)?
    var onFileAction: ((FileAction) -> Void)?
    var onContextActions: (() -> Void)?
    var onClipboardActions: (() -> Bool)?
    var onAnswerPage: ((Int) -> Bool)?
    var onNavigate: ((PanelListNavigation) -> Bool)?
    var onLeftArrow: (() -> Bool)?
    var onRightArrow: (() -> Bool)?
    var onSettings: (() -> Void)?
    var onPasteAndReturn: ((Bool) -> Bool)?
    var onCommandReturn: (() -> Bool)?
    var onDismissContext: (() -> Bool)?
    var onContextQuickAction: ((Int) -> Bool)?
    var onShiftNavigate: ((Int) -> Bool)?
    var onAskAIWithSelectedFiles: (() -> Bool)?
    var onFocusSearch: (() -> Void)?
    var onFloatingPreview: (() -> Bool)?
    var isTextEditingActive: (() -> Bool)?
    var resolveKeybinding: ((NSEvent) -> PanelShortcutAction?)?
    override var canBecomeKey: Bool { true }

    private func handleCommand(_ event: NSEvent) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
        guard event.type == .keyDown, (firstResponder as? NSTextView)?.hasMarkedText() != true else { return false }
        if isTextEditingActive?() == true {
            if modifiers == [.command],
               event.keyCode == kVK_Return || event.keyCode == kVK_ANSI_KeypadEnter {
                return onCommandReturn?() ?? false
            }
            if let action = resolveKeybinding?(event), action == .alternateAction {
                return onCommandReturn?() ?? false
            }
            return false
        }
        if onClipboardDeleteKey?(event) == true { return true }
        if (modifiers == [.command] || modifiers == [.control]),
           (event.keyCode == kVK_Return || event.keyCode == kVK_ANSI_KeypadEnter),
           onPasteAndReturn?(event.isARepeat) == true { return true }
        if modifiers == [.shift] {
            if event.keyCode == kVK_Tab, onShiftTab?() == true { return true }
            if event.keyCode == kVK_DownArrow, onShiftNavigate?(1) == true { return true }
            if event.keyCode == kVK_UpArrow, onShiftNavigate?(-1) == true { return true }
        }
        guard let action = resolveKeybinding?(event) else { return false }
        switch action {
        case .openSettings:
            onSettings?()
            return true
        case .focusSearch:
            onFocusSearch?()
            return true
        case .toggleInlinePreview:
            if !event.isARepeat { onFileAction?(.preview) }
            return true
        case .toggleFloatingPreview:
            if !event.isARepeat { return onFloatingPreview?() ?? false }
            return true
        case .toggleContextMenu:
            onContextActions?()
            return true
        case .alternateAction:
            if onCommandReturn?() != true { onFileAction?(.reveal) }
            return true
        case .copyName:
            onFileAction?(.copyName)
            return true
        case .copyPath:
            onFileAction?(.copyPath)
            return true
        case .clipboardQuickAction:
            return onClipboardActions?() ?? false
        case .askAiSelected:
            return onAskAIWithSelectedFiles?() ?? false
        case .stripContext:
            return onDismissContext?() ?? false
        case .quickAction1, .quickAction2, .quickAction3, .quickAction4:
            if let slot = action.quickActionSlot {
                return onContextQuickAction?(slot) ?? false
            }
            return false
        }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        handleCommand(event) || super.performKeyEquivalent(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        if event.type == .leftMouseDown, isSearchFieldClick?(event.locationInWindow) == true { browsing = false }
        if event.type == .leftMouseUp, event.clickCount == 2,
           isHeaderResetClick?(event.locationInWindow) == true {
            onResetPosition?()
            return
        }
        if event.type == .leftMouseDown || event.type == .leftMouseDragged || event.type == .leftMouseUp {
            if FileDragEventTracker.shared.handleWindowEvent(event, in: self) { return }
        }
        if handleCommand(event) { return }
        let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
        if event.type == .keyDown, modifiers.isEmpty,
           (firstResponder as? NSTextView)?.hasMarkedText() != true {
            if event.keyCode == kVK_Escape { onCancel?(); return }
            if isTextEditingActive?() != true {
                if event.keyCode == kVK_Tab, onTab?() == true { return }
                if event.keyCode == kVK_Space, browsing, event.isARepeat || onSpace?() == true { return }
                if event.keyCode == kVK_DownArrow, onNavigate?(.step(1)) == true { return }
                if event.keyCode == kVK_UpArrow, onNavigate?(.step(-1)) == true { return }
                if event.keyCode == kVK_LeftArrow, onLeftArrow?() == true { return }
                if event.keyCode == kVK_RightArrow, onRightArrow?() == true { return }
                if event.keyCode == kVK_PageDown, onAnswerPage?(1) == true || onNavigate?(.page(1)) == true { return }
                if event.keyCode == kVK_PageUp, onAnswerPage?(-1) == true || onNavigate?(.page(-1)) == true { return }
                if event.keyCode == kVK_Home, onNavigate?(.home) == true { return }
                if event.keyCode == kVK_End, onNavigate?(.end) == true { return }
            }
        }
        super.sendEvent(event)
    }
}
