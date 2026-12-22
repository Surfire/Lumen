(() => {
  "use strict";

  const VALID_TABS = ["general", "index", "ai", "quicklinks", "snippets", "scripts", "about"];
  const TAB_ALIASES = {
    translation: "ai",
    advanced: "about",
  };

  const MOD_ALT = 0x0001;
  const MOD_CONTROL = 0x0002;
  const MOD_SHIFT = 0x0004;
  const MOD_WIN = 0x0008;

  const MODIFIER_CODES = new Set([
    "ControlLeft",
    "ControlRight",
    "ShiftLeft",
    "ShiftRight",
    "AltLeft",
    "AltRight",
    "MetaLeft",
    "MetaRight",
    "OSLeft",
    "OSRight",
  ]);

  const OEM_VK_MAP = {
    Semicolon: 0xba,
    Equal: 0xbb,
    Comma: 0xbc,
    Minus: 0xbd,
    Period: 0xbe,
    Slash: 0xbf,
    Backquote: 0xc0,
    BracketLeft: 0xdb,
    Backslash: 0xdc,
    BracketRight: 0xdd,
    Quote: 0xde,
  };

  const VK_LWIN = 0x5b;
  const VK_RWIN = 0x5c;

  const VK_LABELS = {
    0x20: "Space",
    0x0d: "Enter",
    0x09: "Tab",
    0x1b: "Esc",
    0x08: "Backspace",
    0x5b: "Win",
    0x5c: "RWin",
    0xba: ";",
    0xbb: "=",
    0xbc: ",",
    0xbd: "-",
    0xbe: ".",
    0xbf: "/",
    0xc0: "`",
    0xdb: "[",
    0xdc: "\\",
    0xdd: "]",
    0xde: "'",
  };

  const TARGET_LANG_ALIASES = {
    "zh-cn": "simplified_chinese",
    "zh-hans": "simplified_chinese",
    zh: "simplified_chinese",
    simplifiedchinese: "simplified_chinese",
    simplified_chinese: "simplified_chinese",
    "zh-tw": "traditional_chinese",
    "zh-hant": "traditional_chinese",
    traditionalchinese: "traditional_chinese",
    traditional_chinese: "traditional_chinese",
    en: "english",
    "en-us": "english",
    "en-gb": "english",
    english: "english",
    ja: "japanese",
    jp: "japanese",
    japanese: "japanese",
    ko: "korean",
    kr: "korean",
    korean: "korean",
    fr: "french",
    french: "french",
    de: "german",
    german: "german",
    es: "spanish",
    spanish: "spanish",
    it: "italian",
    italian: "italian",
    pt: "portuguese",
    portuguese: "portuguese",
    ru: "russian",
    russian: "russian",
    ar: "arabic",
    arabic: "arabic",
  };

  const dom = {
    root: document.documentElement,
    sidebarHeading: document.getElementById("sidebar-heading"),
    sidebarNav: document.getElementById("sidebar-nav"),
    sidebarStatusDot: document.getElementById("sidebar-status-dot"),
    sidebarVersion: document.getElementById("sidebar-version"),
    launchAtLoginToggle: document.getElementById("launch-at-login-toggle"),
    hotkeyKeycaps: document.getElementById("hotkey-keycaps"),
    hotkeyRecordBtn: document.getElementById("hotkey-record-btn"),
    hotkeyResetBtn: document.getElementById("hotkey-reset-btn"),
    hotkeyDoubleTapLabel: document.getElementById("hotkey-double-tap-label"),
    hotkeyDoubleTapChips: document.getElementById("hotkey-double-tap-chips"),
    hotkeyConflictBanner: document.getElementById("hotkey-conflict-banner"),
    panelKeybindingsDetails: document.getElementById("panel-keybindings-details"),
    panelKeybindingsSummaryMeta: document.getElementById("panel-keybindings-summary-meta"),
    keybindingsResetAllBtn: document.getElementById("keybindings-reset-all-btn"),
    keybindingConflictBanner: document.getElementById("keybinding-conflict-banner"),
    keybindingsExternalStatus: document.getElementById("keybindings-external-status"),
    panelKeybindingsList: document.getElementById("panel-keybindings-list"),
    panelQuickKeybindingsDetails: document.getElementById("panel-quick-keybindings-details"),
    panelQuickKeybindingsMeta: document.getElementById("panel-quick-keybindings-meta"),
    panelQuickKeybindingsList: document.getElementById("panel-quick-keybindings-list"),
    fileActionHelpNote: document.getElementById("file-action-help-note"),
    aboutKeybindingsSummary: document.getElementById("about-keybindings-summary"),
    aboutOpenKeybindingsBtn: document.getElementById("about-open-keybindings-btn"),
    themeSegmented: document.getElementById("theme-segmented"),
    localeSelect: document.getElementById("locale-select"),
    fileActionSegmented: document.getElementById("file-action-segmented"),
    explorerQuicklookToggle: document.getElementById("explorer-quicklook-toggle"),
    showRecentFilesToggle: document.getElementById("show-recent-files-toggle"),
    migrationImportBtn: document.getElementById("migration-import-btn"),
    migrationExportBtn: document.getElementById("migration-export-btn"),
    migrationImportBundleBtn: document.getElementById("migration-import-bundle-btn"),
    selectionEnabledToggle: document.getElementById("selection-enabled-toggle"),
    clipboardMigrationBanner: document.getElementById("clipboard-migration-banner"),
    clipboardMigrationText: document.getElementById("clipboard-migration-text"),
    clipboardMigrationKeepBtn: document.getElementById("clipboard-migration-keep-btn"),
    clipboardMigrationClearBtn: document.getElementById("clipboard-migration-clear-btn"),
    clipboardMigrationDismissBtn: document.getElementById("clipboard-migration-dismiss-btn"),
    clipboardEnabledToggle: document.getElementById("clipboard-enabled-toggle"),
    clipboardHotkeyKeycaps: document.getElementById("clipboard-hotkey-keycaps"),
    clipboardHotkeyRecordBtn: document.getElementById("clipboard-hotkey-record-btn"),
    clipboardHotkeyClearBtn: document.getElementById("clipboard-hotkey-clear-btn"),
    clipboardHotkeyConflictBanner: document.getElementById("clipboard-hotkey-conflict-banner"),
    clipboardLimitRange: document.getElementById("clipboard-limit-range"),
    clipboardLimitInput: document.getElementById("clipboard-limit-input"),
    clipDeleteConfirm: document.getElementById("clip-delete-confirm"),
    clipAge: document.getElementById("clip-age"),
    clipKind: document.getElementById("clip-kind"),
    clipboardCountLabel: document.getElementById("clipboard-count-label"),
    clipboardClearBtn: document.getElementById("clipboard-clear-btn"),
    clipboardClearConfirmBtn: document.getElementById("clipboard-clear-confirm-btn"),
    clipboardClearCancelBtn: document.getElementById("clipboard-clear-cancel-btn"),
    clipboardItemsSummary: document.getElementById("clipboard-items-summary"),
    clipboardItemsList: document.getElementById("clipboard-items-list"),
    bookmarksEnabledToggle: document.getElementById("bookmarks-enabled-toggle"),
    currencyAutoToggle: document.getElementById("currency-auto-toggle"),
    currencyRefreshBtn: document.getElementById("currency-refresh-btn"),
    currencyUpdatedLabel: document.getElementById("currency-updated-label"),
    fileIndexingEnabledToggle: document.getElementById("file-indexing-enabled-toggle"),
    fileIndexingOffBanner: document.getElementById("file-indexing-off-banner"),
    settingsSecContentIndex: document.getElementById("settings-sec-content-index"),
    settingsSecVolumes: document.getElementById("settings-sec-volumes"),
    settingsSecIndexStatus: document.getElementById("settings-sec-index-status"),
    indexSemanticBadge: document.getElementById("index-semantic-badge"),
    indexReindexBtn: document.getElementById("index-reindex-btn"),
    indexStatusDot: document.getElementById("index-status-dot"),
    indexStatusSummary: document.getElementById("index-status-summary"),
    indexTotalPill: document.getElementById("index-total-pill"),
    indexStatusMsg: document.getElementById("index-status-msg"),
    indexPipelineProgress: document.getElementById("index-pipeline-progress"),
    indexBatteryOverrideBadge: document.getElementById("index-battery-override-badge"),
    indexBatteryBanner: document.getElementById("index-battery-banner"),
    indexBatteryBannerText: document.getElementById("index-battery-banner-text"),
    indexBatteryContinueBtn: document.getElementById("index-battery-continue-btn"),
    indexPauseResumeBtn: document.getElementById("index-pause-resume-btn"),
    pipelineScanRow: document.getElementById("pipeline-scan-row"),
    pipelineScanLabel: document.getElementById("pipeline-scan-label"),
    pipelineScanText: document.getElementById("pipeline-scan-text"),
    pipelineScanBar: document.getElementById("pipeline-scan-bar"),
    pipelineContentRow: document.getElementById("pipeline-content-row"),
    pipelineContentText: document.getElementById("pipeline-content-text"),
    pipelineContentBar: document.getElementById("pipeline-content-bar"),
    pipelineContentErr: document.getElementById("pipeline-content-err"),
    pipelineSemanticRow: document.getElementById("pipeline-semantic-row"),
    pipelineSemanticLabel: document.getElementById("pipeline-semantic-label"),
    pipelineSemanticText: document.getElementById("pipeline-semantic-text"),
    pipelineSemanticBar: document.getElementById("pipeline-semantic-bar"),
    pipelineSemanticErr: document.getElementById("pipeline-semantic-err"),
    pipelineImageRow: document.getElementById("pipeline-image-row"),
    pipelineImageText: document.getElementById("pipeline-image-text"),
    scopeDocumentsToggle: document.getElementById("scope-documents-toggle"),
    scopeEnableImagesToggle: document.getElementById("scope-enable-images-toggle"),
    scopeImageOcrToggle: document.getElementById("scope-image-ocr-toggle"),
    scopeEnableCodeToggle: document.getElementById("scope-enable-code-toggle"),
    ocrLanguagesList: document.getElementById("ocr-languages-list"),
    addScopeContentBtn: document.getElementById("add-scope-content-btn"),
    addScopeRootsBtn: document.getElementById("add-scope-roots-btn"),
    addScopeAllowBtn: document.getElementById("add-scope-allow-btn"),
    addScopeDenyBtn: document.getElementById("add-scope-deny-btn"),
    scopeContentList: document.getElementById("scope-content-list"),
    scopePreviewWrap: document.getElementById("scope-preview-wrap"),
    scopePreviewTotal: document.getElementById("scope-preview-total"),
    scopePreviewSummary: document.getElementById("scope-preview-summary"),
    scopeNoiseWrap: document.getElementById("scope-noise-wrap"),
    scopeNoiseList: document.getElementById("scope-noise-list"),
    scopeAdvancedFilters: document.getElementById("scope-advanced-filters"),
    scopeFilterPdf: document.getElementById("scope-filter-pdf"),
    scopeFilterDocx: document.getElementById("scope-filter-docx"),
    scopeFilterText: document.getElementById("scope-filter-text"),
    scopeFilterImages: document.getElementById("scope-filter-images"),
    scopeAllowExt: document.getElementById("scope-allow-ext"),
    scopeDenyExt: document.getElementById("scope-deny-ext"),
    scopeDenyFolders: document.getElementById("scope-deny-folders"),
    scopeFilenameAdvanced: document.getElementById("scope-filename-advanced"),
    scopeFilenameFilterBadge: document.getElementById("scope-filename-filter-badge"),
    scopeFilenameDenyExt: document.getElementById("scope-filename-deny-ext"),
    scopeFilenameDenyFolders: document.getElementById("scope-filename-deny-folders"),
    scopeAllowList: document.getElementById("scope-allow-list"),
    scopeDenyList: document.getElementById("scope-deny-list"),
    scopeRootsWrap: document.getElementById("scope-roots-wrap"),
    scopeRootsList: document.getElementById("scope-roots-list"),
    scopeLocalDrivesWrap: document.getElementById("scope-local-drives-wrap"),
    scopeLocalDrivesList: document.getElementById("scope-local-drives-list"),
    scopeDirtyPill: document.getElementById("scope-dirty-pill"),
    scopeRevertBtn: document.getElementById("scope-revert-btn"),
    scopeApplyBtn: document.getElementById("scope-apply-btn"),
    externalVolumesList: document.getElementById("external-volumes-list"),
    mftDisclosure: document.getElementById("mft-disclosure"),
    mftAccelerationToggle: document.getElementById("mft-acceleration-toggle"),
    mftVolumesList: document.getElementById("mft-volumes-list"),
    gemmaBackendBadge: document.getElementById("gemma-backend-badge"),
    gemmaVramBadge: document.getElementById("gemma-vram-badge"),
    gemmaAdviceBanner: document.getElementById("gemma-advice-banner"),
    gemmaSemanticToggle: document.getElementById("gemma-semantic-toggle"),
    gemmaAssetModel: document.getElementById("gemma-asset-model"),
    gemmaAssetProjector: document.getElementById("gemma-asset-projector"),
    gemmaAssetRuntime: document.getElementById("gemma-asset-runtime"),
    gemmaChunksCount: document.getElementById("gemma-chunks-count"),
    gemmaImagesCount: document.getElementById("gemma-images-count"),
    gemmaHomeDir: document.getElementById("gemma-home-dir"),
    gemmaMirrorSelect: document.getElementById("gemma-mirror-select"),
    gemmaProgressWrap: document.getElementById("gemma-progress-wrap"),
    gemmaStatusMsg: document.getElementById("gemma-status-msg"),
    gemmaProgressPct: document.getElementById("gemma-progress-pct"),
    gemmaProgressBar: document.getElementById("gemma-progress-bar"),
    gemmaDownloadConfirm: document.getElementById("gemma-download-confirm"),
    gemmaDownloadConfirmText: document.getElementById("gemma-download-confirm-text"),
    gemmaDownloadConfirmBtn: document.getElementById("gemma-download-confirm-btn"),
    gemmaDownloadCancelConfirmBtn: document.getElementById("gemma-download-cancel-confirm-btn"),
    gemmaInstalledWell: document.getElementById("gemma-installed-well"),
    gemmaInstalledTextRow: document.getElementById("gemma-installed-text-row"),
    gemmaInstalledTextSize: document.getElementById("gemma-installed-text-size"),
    gemmaDeleteTextBtn: document.getElementById("gemma-delete-text-btn"),
    gemmaInstalledDivider: document.getElementById("gemma-installed-divider"),
    gemmaInstalledImageRow: document.getElementById("gemma-installed-image-row"),
    gemmaInstalledImageSize: document.getElementById("gemma-installed-image-size"),
    gemmaDeleteImageBtn: document.getElementById("gemma-delete-image-btn"),
    gemmaInstalledRuntimeRow: document.getElementById("gemma-installed-runtime-row"),
    gemmaInstalledRuntimeSize: document.getElementById("gemma-installed-runtime-size"),
    gemmaDeleteRuntimeBtn: document.getElementById("gemma-delete-runtime-btn"),
    gemmaDeleteConfirm: document.getElementById("gemma-delete-confirm"),
    gemmaDeleteConfirmText: document.getElementById("gemma-delete-confirm-text"),
    gemmaDeleteConfirmBtn: document.getElementById("gemma-delete-confirm-btn"),
    gemmaDeleteCancelBtn: document.getElementById("gemma-delete-cancel-btn"),
    gemmaIndexBtn: document.getElementById("gemma-index-btn"),
    gemmaDownloadBtn: document.getElementById("gemma-download-btn"),
    gemmaImportBtn: document.getElementById("gemma-import-btn"),
    gemmaOpenDirBtn: document.getElementById("gemma-open-dir-btn"),
    gemmaRefreshBtn: document.getElementById("gemma-refresh-btn"),
    localOpenAiDisclosure: document.getElementById("local-openai-disclosure"),
    allowLanHttpTitle: document.getElementById("allow-lan-http-title"),
    allowLanHttpDesc: document.getElementById("allow-lan-http-desc"),
    allowLanHttpToggle: document.getElementById("allow-lan-http-toggle"),
    embeddingBackendSelect: document.getElementById("embedding-backend-select"),
    localOpenAiUrlInput: document.getElementById("local-openai-url-input"),
    localOpenAiModelInput: document.getElementById("local-openai-model-input"),
    localOpenAiStatus: document.getElementById("local-openai-status"),
    localOpenAiSaveBtn: document.getElementById("local-openai-save-btn"),
    localOpenAiTestBtn: document.getElementById("local-openai-test-btn"),
    aiDefaultTargetLang: document.getElementById("ai-default-target-lang"),
    aiNewProviderBtn: document.getElementById("ai-new-provider-btn"),
    aiProvidersList: document.getElementById("ai-providers-list"),
    aiFormHeading: document.getElementById("ai-form-heading"),
    aiProviderForm: document.getElementById("ai-provider-form"),
    aiNameInput: document.getElementById("ai-name-input"),
    aiModelInput: document.getElementById("ai-model-input"),
    aiModelsDatalist: document.getElementById("ai-models-datalist"),
    aiBaseurlInput: document.getElementById("ai-baseurl-input"),
    aiApiFormatSelect: document.getElementById("ai-apiformat-select"),
    aiDiscoveredWrap: document.getElementById("ai-discovered-wrap"),
    aiDiscoveredSelect: document.getElementById("ai-discovered-select"),
    aiApikeyInput: document.getElementById("ai-apikey-input"),
    aiSetActiveCheck: document.getElementById("ai-set-active-check"),
    aiClearKeyWrap: document.getElementById("ai-clear-key-wrap"),
    aiClearKeyCheck: document.getElementById("ai-clear-key-check"),
    aiModelsStatus: document.getElementById("ai-models-status"),
    aiFetchModelsBtn: document.getElementById("ai-fetch-models-btn"),
    aiTestBtn: document.getElementById("ai-test-btn"),
    aiCancelEditBtn: document.getElementById("ai-cancel-edit-btn"),
    aiSaveBtn: document.getElementById("ai-save-btn"),
    aliasForm: document.getElementById("alias-form"),
    aliasNameInput: document.getElementById("alias-name-input"),
    aliasPathInput: document.getElementById("alias-path-input"),
    aliasBrowseBtn: document.getElementById("alias-browse-btn"),
    folderAliasesList: document.getElementById("folder-aliases-list"),
    qsPickPinBtn: document.getElementById("qs-pick-pin-btn"),
    quickSwitchList: document.getElementById("quick-switch-list"),
    customQuicklinkForm: document.getElementById("custom-quicklink-form"),
    qlNameInput: document.getElementById("ql-name-input"),
    qlKeywordInput: document.getElementById("ql-keyword-input"),
    qlUrlInput: document.getElementById("ql-url-input"),
    qlPinCheck: document.getElementById("ql-pin-check"),
    qlCancelBtn: document.getElementById("ql-cancel-btn"),
    customQuicklinksList: document.getElementById("custom-quicklinks-list"),
    pinnedAppsList: document.getElementById("pinned-apps-list"),
    snippetFormHeading: document.getElementById("snippet-form-heading"),
    snippetForm: document.getElementById("snippet-form"),
    snippetAliasInput: document.getElementById("snippet-alias-input"),
    snippetTitleInput: document.getElementById("snippet-title-input"),
    snippetContentInput: document.getElementById("snippet-content-input"),
    snippetLivePreview: document.getElementById("snippet-live-preview"),
    snippetPinCheck: document.getElementById("snippet-pin-check"),
    snippetCancelBtn: document.getElementById("snippet-cancel-btn"),
    snippetsCountBadge: document.getElementById("snippets-count-badge"),
    snippetsList: document.getElementById("snippets-list"),
    scriptsEnabledToggle: document.getElementById("scripts-enabled-toggle"),
    scriptsFolderPath: document.getElementById("scripts-folder-path"),
    scriptsBrowseBtn: document.getElementById("scripts-browse-btn"),
    scriptsRefreshBtn: document.getElementById("scripts-refresh-btn"),
    scriptsCountBadge: document.getElementById("scripts-count-badge"),
    scriptsList: document.getElementById("scripts-list"),
    aboutReindexBtn: document.getElementById("about-reindex-btn"),
    aboutIndexState: document.getElementById("about-index-state"),
    aboutIndexCount: document.getElementById("about-index-count"),
    aboutDocsCount: document.getElementById("about-docs-count"),
    aboutSemanticCount: document.getElementById("about-semantic-count"),
    aboutSemanticSub: document.getElementById("about-semantic-sub"),
    aboutPlaceholdersCount: document.getElementById("about-placeholders-count"),
    aboutImagesSub: document.getElementById("about-images-sub"),
    aboutWarningsWell: document.getElementById("about-warnings-well"),
    aboutWarnUnreadableRow: document.getElementById("about-warn-unreadable-row"),
    aboutWarnUnreadableVal: document.getElementById("about-warn-unreadable-val"),
    aboutWarnUnverifiedRow: document.getElementById("about-warn-unverified-row"),
    aboutWarnUnverifiedVal: document.getElementById("about-warn-unverified-val"),
    aboutWarnDocsRow: document.getElementById("about-warn-docs-row"),
    aboutWarnDocsVal: document.getElementById("about-warn-docs-val"),
    aboutWatcherPill: document.getElementById("about-watcher-pill"),
    aboutRestartWatcherBtn: document.getElementById("about-restart-watcher-btn"),
    aboutWatcherError: document.getElementById("about-watcher-error"),
    aboutScanProgressWrap: document.getElementById("about-scan-progress-wrap"),
    aboutScanPhase: document.getElementById("about-scan-phase"),
    aboutScanMeta: document.getElementById("about-scan-meta"),
    aboutScanBar: document.getElementById("about-scan-bar"),
    aboutIndexMsgWrap: document.getElementById("about-index-msg-wrap"),
    aboutIndexMsg: document.getElementById("about-index-msg"),
    aboutAdvancedMaintenance: document.getElementById("about-advanced-maintenance"),
    diagnosisPickBtn: document.getElementById("diagnosis-pick-btn"),
    diagnosisResultWell: document.getElementById("diagnosis-result-well"),
    diagnosisPath: document.getElementById("diagnosis-path"),
    diagnosisNameVal: document.getElementById("diagnosis-name-val"),
    diagnosisTextVal: document.getElementById("diagnosis-text-val"),
    diagnosisSemanticVal: document.getElementById("diagnosis-semantic-val"),
    diagnosisErrorBanner: document.getElementById("diagnosis-error-banner"),
    diagnosticsExportBtn: document.getElementById("diagnostics-export-btn"),
    updateStatusBadge: document.getElementById("update-status-badge"),
    updateCurrentVersion: document.getElementById("update-current-version"),
    autoCheckUpdatesToggle: document.getElementById("auto-check-updates-toggle"),
    updateChannelSelect: document.getElementById("update-channel-select"),
    updateLastCheckRow: document.getElementById("update-last-check-row"),
    updateLastCheckVal: document.getElementById("update-last-check-val"),
    updateNotesWrap: document.getElementById("update-notes-wrap"),
    updateNotesBody: document.getElementById("update-notes-body"),
    updateShaWrap: document.getElementById("update-sha-wrap"),
    updateShaText: document.getElementById("update-sha-text"),
    updateErrorBanner: document.getElementById("update-error-banner"),
    updateErrorActions: document.getElementById("update-error-actions"),
    updateCopyErrorBtn: document.getElementById("update-copy-error-btn"),
    updateCheckBtn: document.getElementById("update-check-btn"),
    updateDownloadBtn: document.getElementById("update-download-btn"),
    updateInstallBtn: document.getElementById("update-install-btn"),
    updateReleasesBtn: document.getElementById("update-releases-btn"),
    openDataDirBtn: document.getElementById("open-data-dir-btn"),
    aboutMeta: document.getElementById("about-meta"),
    aboutColophon: document.getElementById("about-colophon"),
    aboutColophonPrefix: document.getElementById("about-colophon-prefix"),
    aboutColophonSuffix: document.getElementById("about-colophon-suffix"),
    aboutDataDir: document.getElementById("about-data-dir"),
    aboutPortableBadge: document.getElementById("about-portable-badge"),
    cheatGlobalHotkey: document.getElementById("cheat-global-hotkey"),
    toast: document.getElementById("settings-toast"),
  };

  let activeTab = "general";
  let snapshot = {
    app_version: "1.0.0",
    app_build: "",
    theme_mode: "system",
    dark_mode: null,
    locale: null,
    launch_at_login: false,
    default_file_action: "open",
    hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    clipboard_hotkey_status: null,
    hotkey_modifiers: MOD_ALT,
    hotkey_vk: 0x20,
    hotkey_double_tap: null,
    folder_aliases: {},
    quick_switch_folders: [],
    custom_quicklinks: [],
    pinned_apps: [],
    backdrop_active: false,
    clipboard_enabled: false,
    clipboard_migration_pending: false,
    clipboard_limit: 200,
    clipboard_items: [],
    selection_enabled: true,
    bookmarks_enabled: true,
    currency_auto_refresh: true,
    currency_updated_at: null,
    explorer_quicklook_enabled: true,
    snippets: [],
    pending_snippet_prefill: null,
    index_scope: {
      roots: [],
      allow: [],
      deny: [],
      documents: true,
      content_roots: [],
      image_ocr: false,
      enable_images: true,
      enable_code: false,
      enable_pdf: true,
      enable_docx: true,
      enable_text: true,
      allow_extensions: [],
      deny_extensions: [],
      deny_folders: [],
    },
    content_scope_preview: null,
    index_status: null,
    file_diagnosis: null,
    external_volumes: [],
    ocr_status: { available: false, languages: [] },
    mft_status: { enabled: false, volumes: [], telemetry: [] },
    mft_acceleration_enabled: false,
    file_indexing_enabled: true,
    gemma_semantic_enabled: false,
    auto_check_updates: true,
    update_channel: "stable",
    last_update_check_at: null,
    gemma_status: {
      vulkan_available: false,
      gpu_name: null,
      vram_mb: 0,
      avx2_available: false,
      recommended_backend: "cpu_avx2",
      home_dir: "",
      has_model: false,
      has_projector: false,
      has_runtime: false,
      model_size_bytes: 0,
      projector_size_bytes: 0,
      runtime_size_bytes: 0,
      semantic_chunks: 0,
      image_vectors: 0,
      downloading: false,
      uninstalling: false,
      indexing: false,
      download_progress_pct: null,
      status_message: null,
    },
    update_status: {
      state: "idle",
      latest_version: null,
      notes: null,
      download_url: null,
      expected_sha256: null,
      installer_path: null,
      sha256_verified: false,
      error: null,
      artifact_kind: null,
    },
    ai_providers: [],
    translation_target_lang: "simplified_chinese",
    scripts_enabled: false,
    scripts_folder: null,
    scripts: [],
    data_dir: "",
    is_portable: false,
    embedding_backend: "gemma",
    local_openai_url: "",
    local_openai_model: "",
    allow_lan_http: false,
    gemma_mirror: "huggingface",
    local_openai_test_result: null,
    keybindings: [],
    keybinding_conflict: null,
  };

  const kbRegistry = window.LumenKeybindings
    ? window.LumenKeybindings.createRegistry()
    : null;
  let recordingPanelActionId = null;

  let scopeDraft = cloneScope(snapshot.index_scope);
  let scopeDirty = false;
  let scopeApplyPending = false;
  let scopeApplySawIndexing = false;
  let scopeSubmittedKey = "";
  let recordingHotkey = false;
  let recordingClipboardHotkey = false;
  let pendingStandaloneWinVk = null;
  let pendingDoubleTapMod = null;
  let lastStandardHotkey = { modifiers: MOD_ALT, vk: 0x20 };
  let isComposing = false;
  let confirmClearClipboard = false;
  let countRequest = 0;
  let pendingItemDeleteId = null;

  function cleanupFilter() {
    const cutoff = new Date();
    const age = dom.clipAge ? dom.clipAge.value : "all";
    if (age === "month") {
      const day = cutoff.getDate();
      cutoff.setDate(0);
      cutoff.setDate(Math.min(day, cutoff.getDate()));
    } else if (age !== "all") {
      cutoff.setDate(cutoff.getDate() - Number(age));
    }
    return {
      kind: dom.clipKind ? dom.clipKind.value : "all",
      before_ms: age === "all" ? Number.MAX_SAFE_INTEGER : cutoff.getTime(),
    };
  }

  function showCleanupCount(count) {
    if (dom.clipboardCountLabel) {
      dom.clipboardCountLabel.textContent =
        count == null
          ? tKey("clipboard.cleanup_counting")
          : tKey("clipboard.cleanup_matching_count", { count });
    }
    if (dom.clipboardClearBtn) dom.clipboardClearBtn.disabled = !count;
    if (dom.clipboardClearConfirmBtn) dom.clipboardClearConfirmBtn.disabled = !count;
  }

  function refreshCleanupCount() {
    countRequest++;
    if (!snapshot.clipboard_items || !snapshot.clipboard_items.some((item) => item && !item.pinned)) {
      showCleanupCount(0);
      return;
    }
    showCleanupCount(null);
    postToHost({ type: "count_clips", request_id: countRequest, ...cleanupFilter() });
  }
  let editingProviderId = null;
  let editingSnippetId = null;
  let editingQuicklinkId = null;
  let localOpenAiDisclosureTouched = false;
  let pendingGemmaDeleteTarget = null;
  let clipboardDebounceTimer = null;
  let toastTimer = null;
  let lastAppliedSnippetPrefill = null;
  let scopePreviewDebounceTimer = null;
  let lastScopePreviewRequestKey = "";

  function hasWebViewBridge() {
    return Boolean(
      window.chrome &&
      window.chrome.webview &&
      typeof window.chrome.webview.postMessage === "function"
    );
  }

  function postToHost(msg) {
    if (hasWebViewBridge()) {
      window.chrome.webview.postMessage(msg);
    }
  }

  function isZh() {
    const loc = snapshot.locale || navigator.language || "en";
    if (window.LumenI18n) {
      return window.LumenI18n.resolveLocale(loc) === "zh-Hans";
    }
    return /^zh/i.test(loc);
  }

  function tKey(key, vars, fallback) {
    const val = window.LumenI18n ? window.LumenI18n.tKey(key, vars) : key;
    if (fallback && val === key) {
      return fallback;
    }
    return val;
  }

  const DOUBLE_TAP_CANONICAL_SPECS = new Set([
    "Double+Ctrl",
    "Double+Alt",
    "Double+Shift",
    "Double+Win",
  ]);

  function normalizeDoubleTapSpec(raw) {
    const text = String(raw || "").trim();
    if (!text) return "";
    if (DOUBLE_TAP_CANONICAL_SPECS.has(text)) return text;
    const lower = text.toLowerCase().replace(/[\s_-]+/g, "+");
    if (lower === "double+ctrl" || lower === "double+control" || lower === "ctrl+ctrl" || lower === "control") {
      return "Double+Ctrl";
    }
    if (lower === "double+alt" || lower === "double+option" || lower === "alt+alt" || lower === "alt") {
      return "Double+Alt";
    }
    if (lower === "double+shift" || lower === "shift+shift" || lower === "shift") {
      return "Double+Shift";
    }
    if (lower === "double+win" || lower === "double+super" || lower === "double+meta" || lower === "win+win" || lower === "super") {
      return "Double+Win";
    }
    return "";
  }

  function domEventToDoubleTapSpec(e) {
    const code = String(e.code || "");
    const key = String(e.key || "");
    if (code === "ControlLeft" || code === "ControlRight" || key === "Control") {
      return "Double+Ctrl";
    }
    if (code === "AltLeft" || code === "AltRight" || key === "Alt") {
      return "Double+Alt";
    }
    if (code === "ShiftLeft" || code === "ShiftRight" || key === "Shift") {
      return "Double+Shift";
    }
    return "";
  }

  function parseStrictIpv4(host) {
    const parts = host.split(".");
    if (parts.length !== 4) return null;
    const octets = [];
    for (const part of parts) {
      if (!/^(?:0|[1-9]\d{0,2})$/.test(part)) return null;
      const num = Number(part);
      if (!Number.isInteger(num) || num < 0 || num > 255) return null;
      octets.push(num);
    }
    return octets;
  }

  function isRfc1918Octets(octets) {
    if (!octets || octets.length !== 4) return false;
    if (octets[0] === 10) return true;
    if (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31) return true;
    if (octets[0] === 192 && octets[1] === 168) return true;
    return false;
  }

  function parseIpv6Groups(raw) {
    let text = String(raw || "").trim().toLowerCase();
    if (!text || text.includes("%")) return null;
    // Handle trailing embedded IPv4 (e.g. ::ffff:192.168.1.5)
    const lastColon = text.lastIndexOf(":");
    if (lastColon >= 0 && text.slice(lastColon + 1).includes(".")) {
      const v4 = parseStrictIpv4(text.slice(lastColon + 1));
      if (!v4) return null;
      const hi = ((v4[0] << 8) | v4[1]).toString(16);
      const lo = ((v4[2] << 8) | v4[3]).toString(16);
      text = `${text.slice(0, lastColon + 1)}${hi}:${lo}`;
    }
    const halves = text.split("::");
    if (halves.length > 2) return null;
    const parseSide = (side) => {
      if (!side) return [];
      const parts = side.split(":");
      const out = [];
      for (const p of parts) {
        if (!/^[0-9a-f]{1,4}$/.test(p)) return null;
        out.push(parseInt(p, 16));
      }
      return out;
    };
    const left = parseSide(halves[0]);
    if (!left) return null;
    if (halves.length === 1) {
      return left.length === 8 ? left : null;
    }
    const right = parseSide(halves[1]);
    if (!right) return null;
    const missing = 8 - (left.length + right.length);
    if (missing < 1) return null;
    return [...left, ...new Array(missing).fill(0), ...right];
  }

  function isIpv6Loopback(groups) {
    return (
      groups.length === 8 &&
      groups[0] === 0 &&
      groups[1] === 0 &&
      groups[2] === 0 &&
      groups[3] === 0 &&
      groups[4] === 0 &&
      groups[5] === 0 &&
      groups[6] === 0 &&
      groups[7] === 1
    );
  }

  function isIpv6PrivateLan(groups) {
    if (!groups || groups.length !== 8) return false;
    // IPv6 ULA fc00::/7
    if ((groups[0] & 0xfe00) === 0xfc00) return true;
    // IPv4-mapped ::ffff:a.b.c.d
    if (
      groups[0] === 0 &&
      groups[1] === 0 &&
      groups[2] === 0 &&
      groups[3] === 0 &&
      groups[4] === 0 &&
      groups[5] === 0xffff
    ) {
      const octets = [
        (groups[6] >> 8) & 0xff,
        groups[6] & 0xff,
        (groups[7] >> 8) & 0xff,
        groups[7] & 0xff,
      ];
      return isRfc1918Octets(octets);
    }
    return false;
  }

  function isValidMdnsLocalHost(host) {
    if (!host || host.length > 253 || host.startsWith(".") || host.endsWith(".")) {
      return false;
    }
    const labels = host.split(".");
    if (labels.length < 2) return false;
    if (labels[labels.length - 1].toLowerCase() !== "local") return false;
    for (const label of labels) {
      if (!label || label.length > 63) return false;
      if (!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label)) return false;
    }
    return true;
  }

  function isValidPortTail(tail) {
    if (!tail) return true;
    if (!tail.startsWith(":")) return false;
    const digits = tail.slice(1);
    if (!/^\d{1,5}$/.test(digits)) return false;
    const port = Number(digits);
    return Number.isInteger(port) && port >= 1 && port <= 65535;
  }

  function effectiveAllowLanHttp() {
    if (dom.allowLanHttpToggle) {
      return Boolean(dom.allowLanHttpToggle.checked);
    }
    return Boolean(snapshot.allow_lan_http);
  }

  function validateEndpointUrlClient(rawUrl, allowLanHttp, options) {
    const allowHttps = Boolean(options && options.allowHttps);
    const trimmed = String(rawUrl || "").trim();
    if (!trimmed) {
      return { ok: false, error: tKey("url.enter_base_url") };
    }
    if (trimmed.length > 1024 || /[\x00-\x20\x7f\\]/.test(trimmed)) {
      return { ok: false, error: tKey("url.disallowed_chars") };
    }
    if (trimmed.includes("?") || trimmed.includes("#")) {
      return { ok: false, error: tKey("url.no_query_fragment") };
    }
    const sep = trimmed.indexOf("://");
    if (sep <= 0) {
      return {
        ok: false,
        error: allowHttps
          ? tKey("url.must_be_http_https")
          : tKey("url.local_embedding_http"),
      };
    }
    const scheme = trimmed.slice(0, sep).toLowerCase();
    const rest = trimmed.slice(sep + 3);
    const slash = rest.indexOf("/");
    const authority = slash >= 0 ? rest.slice(0, slash) : rest;
    const rawPath = slash >= 0 ? rest.slice(slash) : "";

    if (!authority || authority.includes("@")) {
      return { ok: false, error: tKey("url.invalid_host_userinfo") };
    }
    if (rawPath.split("/").some((seg) => seg === "..")) {
      return { ok: false, error: tKey("url.no_parent_path") };
    }

    if (scheme === "https") {
      if (!allowHttps) {
        return {
          ok: false,
          error: tKey("url.local_embedding_only_http"),
        };
      }
      if (authority.startsWith("[")) {
        const close = authority.indexOf("]");
        if (close <= 1 || !isValidPortTail(authority.slice(close + 1))) {
          return { ok: false, error: tKey("url.invalid_https_ipv6") };
        }
      } else {
        if (authority.includes("[") || authority.includes("]")) {
          return { ok: false, error: tKey("url.malformed_https_host") };
        }
        const colon = authority.indexOf(":");
        const host = colon >= 0 ? authority.slice(0, colon) : authority;
        const tail = colon >= 0 ? authority.slice(colon) : "";
        if (!host || !isValidPortTail(tail)) {
          return { ok: false, error: tKey("url.invalid_https_host_port") };
        }
      }
      return { ok: true };
    }

    if (scheme !== "http") {
      return {
        ok: false,
        error: allowHttps
          ? tKey("url.only_https_or_lan")
          : tKey("url.only_local_or_lan"),
      };
    }

    const lanDisabledHint = tKey("url.lan_http_requires_opt_in");
    const publicHttpRejectedHint = allowHttps
      ? tKey("url.plaintext_http_rejected")
      : tKey("url.plaintext_http_rejected_embedding");

    if (authority.startsWith("[")) {
      const close = authority.indexOf("]");
      if (close <= 1) {
        return { ok: false, error: tKey("url.unclosed_ipv6_bracket") };
      }
      const inner = authority.slice(1, close);
      const tail = authority.slice(close + 1);
      if (!isValidPortTail(tail)) {
        return { ok: false, error: tKey("url.invalid_port") };
      }
      const groups = parseIpv6Groups(inner);
      if (!groups) {
        return { ok: false, error: tKey("url.invalid_ipv6_literal") };
      }
      if (isIpv6Loopback(groups)) {
        return { ok: true };
      }
      if (isIpv6PrivateLan(groups)) {
        return allowLanHttp ? { ok: true } : { ok: false, error: lanDisabledHint };
      }
      return { ok: false, error: publicHttpRejectedHint };
    }

    if (authority.includes("[") || authority.includes("]")) {
      return { ok: false, error: tKey("url.malformed_brackets") };
    }
    const colon = authority.indexOf(":");
    const host = (colon >= 0 ? authority.slice(0, colon) : authority).toLowerCase();
    const tail = colon >= 0 ? authority.slice(colon) : "";
    if (!host || !isValidPortTail(tail)) {
      return { ok: false, error: tKey("url.invalid_host_port") };
    }

    if (host === "127.0.0.1" || host === "localhost") {
      return { ok: true };
    }
    const v4 = parseStrictIpv4(host);
    if (v4) {
      if (isRfc1918Octets(v4)) {
        return allowLanHttp ? { ok: true } : { ok: false, error: lanDisabledHint };
      }
      return { ok: false, error: publicHttpRejectedHint };
    }
    if (isValidMdnsLocalHost(host)) {
      return allowLanHttp ? { ok: true } : { ok: false, error: lanDisabledHint };
    }
    return { ok: false, error: publicHttpRejectedHint };
  }

  function isImeActive(e) {
    return (
      isComposing ||
      Boolean(e && (e.isComposing || e.key === "Process" || e.keyCode === 229 || e.which === 229))
    );
  }

  function normalizeExtensionToken(raw) {
    return String(raw || "")
      .trim()
      .toLowerCase()
      .replace(/^\.+/, "")
      .replace(/[^a-z0-9_+-]/g, "");
  }

  function parseExtensionList(raw) {
    const out = [];
    const seen = new Set();
    for (const part of String(raw || "").split(/[,，;\s]+/)) {
      const ext = normalizeExtensionToken(part);
      if (ext && !seen.has(ext)) {
        seen.add(ext);
        out.push(ext);
      }
    }
    return out;
  }

  function parseFolderNameList(raw) {
    const out = [];
    const seen = new Set();
    for (const part of String(raw || "").split(/[,，;\n]+/)) {
      const name = part.trim();
      const key = name.toLowerCase();
      if (name && !seen.has(key)) {
        seen.add(key);
        out.push(name);
      }
    }
    return out;
  }

  function cloneScope(scope) {
    const s = scope || {};
    return {
      roots: Array.isArray(s.roots) ? [...s.roots] : [],
      allow: Array.isArray(s.allow) ? [...s.allow] : [],
      deny: Array.isArray(s.deny) ? [...s.deny] : [],
      documents: Boolean(s.documents),
      content_roots: Array.isArray(s.content_roots) ? [...s.content_roots] : [],
      image_ocr: Boolean(s.image_ocr),
      enable_images: s.enable_images === undefined ? true : Boolean(s.enable_images),
      enable_code: Boolean(s.enable_code),
      enable_pdf: s.enable_pdf === undefined ? true : Boolean(s.enable_pdf),
      enable_docx: s.enable_docx === undefined ? true : Boolean(s.enable_docx),
      enable_text: s.enable_text === undefined ? true : Boolean(s.enable_text),
      allow_extensions: Array.isArray(s.allow_extensions) ? [...s.allow_extensions] : [],
      deny_extensions: Array.isArray(s.deny_extensions) ? [...s.deny_extensions] : [],
      deny_folders: Array.isArray(s.deny_folders) ? [...s.deny_folders] : [],
      filename_deny_extensions: Array.isArray(s.filename_deny_extensions)
        ? [...s.filename_deny_extensions]
        : [],
      filename_deny_folders: Array.isArray(s.filename_deny_folders)
        ? [...s.filename_deny_folders]
        : [],
    };
  }

  function normalizeWinDriveRoot(raw) {
    const trimmed = String(raw || "")
      .trim()
      .replace(/^\\\\\?\\([a-zA-Z]:)/, "$1")
      .replace(/\//g, "\\")
      .replace(/\\+$/, "")
      .toLowerCase();
    return trimmed;
  }

  function isWindowsVolumeRoot(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return false;
    return (
      /^[a-zA-Z]:[\\/]*$/.test(trimmed) ||
      /^\\\\\?\\[a-zA-Z]:[\\/]*$/.test(trimmed) ||
      /^[/\\]+$/.test(trimmed)
    );
  }

  function localizeIndexErrorClient(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return "";
    const lower = trimmed.toLowerCase();
    if (
      lower.includes("choose a document folder below the volume root") ||
      lower.includes("content folders cannot be a whole drive root")
    ) {
      return tKey("index.content_root_no_drive_root");
    }
    if (
      lower.includes("document indexing requires an explicit folder") ||
      lower.includes("--content-root") ||
      lower.includes("when document content indexing is enabled with a whole drive root")
    ) {
      return tKey("index.docs_drive_root_requires_content_folder");
    }
    if (
      lower.includes("image ocr requires an explicit content folder") ||
      lower.includes("offline image ocr requires at least one specific subfolder")
    ) {
      return tKey("index.ocr_requires_content_folder");
    }
    if (
      lower.includes("external volumes require the explicit index-volume command") ||
      lower.includes("cannot be added to primary scan roots")
    ) {
      return tKey("index.external_volumes_rejected");
    }
    return trimmed
      .replace(/;\s*pass --content-root/gi, "")
      .replace(/pass --content-root/gi, "add a Content Folder")
      .replace(/--content-root/gi, "Content Folders");
  }

  function knownExternalRootsSet() {
    const set = new Set();
    const extVols = Array.isArray(snapshot.external_volumes) ? snapshot.external_volumes : [];
    for (const vol of extVols) {
      const norm = normalizeWinDriveRoot(vol && vol.path);
      if (norm) set.add(norm);
    }
    const mftVols =
      snapshot.mft_status && Array.isArray(snapshot.mft_status.volumes)
        ? snapshot.mft_status.volumes
        : [];
    for (const vol of mftVols) {
      if (vol && vol.is_external) {
        const norm = normalizeWinDriveRoot(vol.root_path);
        if (norm) set.add(norm);
      }
    }
    return set;
  }

  function validateIndexScopeDraft(draft) {
    const s = draft || {};
    const roots = Array.isArray(s.roots) ? s.roots : [];
    const allow = Array.isArray(s.allow) ? s.allow : [];
    const contentRoots = Array.isArray(s.content_roots) ? s.content_roots : [];

    if (contentRoots.some(isWindowsVolumeRoot)) {
      return {
        ok: false,
        error: tKey("index.content_root_no_drive_root"),
      };
    }

    const containsVolume =
      roots.some(isWindowsVolumeRoot) && (allow.length === 0 || allow.some(isWindowsVolumeRoot));
    if (Boolean(s.documents) && contentRoots.length === 0 && containsVolume) {
      return {
        ok: false,
        error: tKey("index.docs_drive_root_requires_content_folder"),
      };
    }

    const effectiveDocuments = Boolean(s.documents) || contentRoots.length > 0;
    if (Boolean(s.image_ocr) && (!effectiveDocuments || contentRoots.length === 0)) {
      return {
        ok: false,
        error: tKey("index.ocr_requires_content_folder"),
      };
    }

    const externalRoots = knownExternalRootsSet();
    if (externalRoots.size > 0) {
      for (const rawPath of [...roots, ...allow, ...contentRoots]) {
        const norm = normalizeWinDriveRoot(rawPath);
        if (!norm) continue;
        for (const extRoot of externalRoots) {
          if (norm === extRoot || norm.startsWith(extRoot + "\\")) {
            return {
              ok: false,
              error: tKey("index.external_path_rejected", { path: rawPath }),
            };
          }
        }
      }
    }

    return { ok: true, error: null };
  }

  function submitScopeApply() {
    if (dom.scopeAllowExt) {
      scopeDraft.allow_extensions = parseExtensionList(dom.scopeAllowExt.value);
    }
    if (dom.scopeDenyExt) {
      scopeDraft.deny_extensions = parseExtensionList(dom.scopeDenyExt.value);
    }
    if (dom.scopeDenyFolders) {
      scopeDraft.deny_folders = parseFolderNameList(dom.scopeDenyFolders.value);
    }
    if (dom.scopeFilenameDenyExt) {
      scopeDraft.filename_deny_extensions = parseExtensionList(dom.scopeFilenameDenyExt.value);
    }
    if (dom.scopeFilenameDenyFolders) {
      scopeDraft.filename_deny_folders = parseFolderNameList(dom.scopeFilenameDenyFolders.value);
    }
    const check = validateIndexScopeDraft(scopeDraft);
    if (!check.ok) {
      showToast(check.error, true);
      renderIndexTab();
      return false;
    }
    const payload = cloneScope(scopeDraft);
    scopeSubmittedKey = JSON.stringify(payload);
    scopeApplyPending = true;
    scopeApplySawIndexing = false;
    renderIndexTab();
    postToHost({ type: "apply_index_scope", scope: payload });
    return true;
  }

  function requestContentScopePreview(force) {
    if (!Array.isArray(scopeDraft.content_roots) || scopeDraft.content_roots.length === 0) {
      lastScopePreviewRequestKey = "";
      return;
    }
    const payload = cloneScope(scopeDraft);
    const key = JSON.stringify([
      payload.content_roots,
      payload.enable_code,
      payload.enable_pdf,
      payload.enable_docx,
      payload.enable_text,
      payload.enable_images,
      payload.allow_extensions,
      payload.deny_extensions,
      payload.deny_folders,
    ]);
    if (!force && key === lastScopePreviewRequestKey) return;
    lastScopePreviewRequestKey = key;
    postToHost({ type: "request_content_scope_preview", scope: payload });
  }

  function scheduleContentScopePreview(force) {
    if (scopePreviewDebounceTimer) {
      clearTimeout(scopePreviewDebounceTimer);
    }
    scopePreviewDebounceTimer = setTimeout(() => {
      scopePreviewDebounceTimer = null;
      requestContentScopePreview(force);
    }, 240);
  }

  function normalizedAppVersion() {
    const raw = String(snapshot.app_version || "1.0.0").trim().replace(/^v/i, "");
    return raw || "1.0.0";
  }

  function formattedAppVersionWithBuild() {
    const ver = normalizedAppVersion();
    const build = String(snapshot.app_build || "").trim();
    return /^\d+$/.test(build) ? `v${ver} (${build})` : `v${ver}`;
  }

  function formatDurationMs(rawMs) {
    const ms = Number(rawMs);
    if (!Number.isFinite(ms) || ms < 0) return "";
    const totalSec = Math.round(ms / 1000);
    if (totalSec < 1) return tKey("settings.1s_5741f9");
    if (totalSec < 60) return tKey("common.duration_sec", { sec: totalSec });
    const mins = Math.floor(totalSec / 60);
    const secs = totalSec % 60;
    if (mins < 60) {
      return secs > 0 ? tKey("common.duration_min_sec", { min: mins, sec: secs }) : tKey("common.duration_min", { min: mins });
    }
    const hrs = Math.floor(mins / 60);
    const remMins = mins % 60;
    return tKey("common.duration_hr_min", { hr: hrs, min: remMins });
  }

  function normalizeTab(rawHash) {
    const cleaned = String(rawHash || "").replace(/^#/, "").trim().toLowerCase();
    const mapped = TAB_ALIASES[cleaned] || cleaned;
    return VALID_TABS.includes(mapped) ? mapped : "general";
  }

  function setHotkeyRecording(active, notifyHost = true) {
    const next = Boolean(active);
    if (next && recordingPanelActionId) {
      stopPanelKeybindingRecording(true);
    }
    if (next && recordingClipboardHotkey) {
      stopClipboardHotkeyRecording(true);
    }
    const changed = recordingHotkey !== next;
    recordingHotkey = next;
    pendingStandaloneWinVk = null;
    pendingDoubleTapMod = null;
    renderHotkeySection();
    if (notifyHost && changed) {
      postToHost({ type: "set_hotkey_recording", active: recordingHotkey });
    }
  }

  function stopHotkeyRecording(notifyHost = true) {
    if (!recordingHotkey) return;
    setHotkeyRecording(false, notifyHost);
  }

  function setClipboardHotkeyRecording(active, notifyHost = true) {
    const next = Boolean(active);
    if (next && recordingHotkey) {
      stopHotkeyRecording(true);
    }
    if (next && recordingPanelActionId) {
      stopPanelKeybindingRecording(true);
    }
    const changed = recordingClipboardHotkey !== next;
    recordingClipboardHotkey = next;
    renderClipboardHotkeySection();
    if (notifyHost && changed) {
      postToHost({ type: "set_panel_keybinding_recording", active: recordingClipboardHotkey });
    }
  }

  function stopClipboardHotkeyRecording(notifyHost = true) {
    if (!recordingClipboardHotkey) return;
    setClipboardHotkeyRecording(false, notifyHost);
  }

  function setPanelKeybindingRecording(actionId, notifyHost = true) {
    const next = actionId || null;
    if (next && recordingHotkey) {
      stopHotkeyRecording(true);
    }
    if (next && recordingClipboardHotkey) {
      stopClipboardHotkeyRecording(true);
    }
    const wasActive = Boolean(recordingPanelActionId);
    const isActive = Boolean(next);
    recordingPanelActionId = next;
    renderPanelKeybindingsSection();
    if (notifyHost && wasActive !== isActive) {
      postToHost({ type: "set_panel_keybinding_recording", active: isActive });
    }
  }

  function stopPanelKeybindingRecording(notifyHost = true) {
    if (!recordingPanelActionId) return;
    setPanelKeybindingRecording(null, notifyHost);
  }

  function setActiveTab(tabName, updateHash) {
    stopHotkeyRecording();
    stopClipboardHotkeyRecording();
    stopPanelKeybindingRecording();
    if (window.LumenSettingsAssist && typeof window.LumenSettingsAssist.closeHelpPopover === "function") {
      window.LumenSettingsAssist.closeHelpPopover();
    }
    const tab = normalizeTab(tabName);
    activeTab = tab;

    dom.sidebarNav.querySelectorAll(".nav-pill").forEach((btn) => {
      const selected = btn.dataset.tab === tab;
      btn.classList.toggle("is-active", selected);
      btn.setAttribute("aria-selected", selected ? "true" : "false");
    });

    VALID_TABS.forEach((id) => {
      const panel = document.getElementById("tab-" + id);
      if (panel) {
        panel.hidden = id !== tab;
      }
    });

    if (updateHash && window.location.hash !== "#" + tab) {
      try {
        history.replaceState(null, "", "#" + tab);
      } catch {
        window.location.hash = tab;
      }
    }

    renderTabIfDirty(tab);

    if (tab === "index" && Array.isArray(scopeDraft.content_roots) && scopeDraft.content_roots.length > 0) {
      requestContentScopePreview(false);
    }
  }

  function parseSettingsTarget(rawHash) {
    const cleaned = String(rawHash || "").replace(/^#/, "").trim().toLowerCase();
    if (cleaned === "general-hotkey" || cleaned === "hotkey") {
      return { tab: "general", focusHotkey: true, expandKeybindings: false };
    }
    if (cleaned === "general-keybindings" || cleaned === "keybindings" || cleaned === "shortcuts") {
      return { tab: "general", focusHotkey: false, expandKeybindings: true };
    }
    return { tab: normalizeTab(cleaned), focusHotkey: false, expandKeybindings: false };
  }

  function applySettingsTarget(rawHash, updateHash) {
    const target = parseSettingsTarget(rawHash);
    setActiveTab(target.tab, updateHash);
    if (target.focusHotkey && dom.hotkeyRecordBtn) {
      const focusBtn = () => {
        if (typeof dom.hotkeyRecordBtn.scrollIntoView === "function") {
          dom.hotkeyRecordBtn.scrollIntoView({ block: "center", behavior: "smooth" });
        }
        if (typeof dom.hotkeyRecordBtn.focus === "function") {
          dom.hotkeyRecordBtn.focus();
        }
      };
      if (typeof window.requestAnimationFrame === "function") {
        window.requestAnimationFrame(focusBtn);
      } else {
        focusBtn();
      }
    } else if (target.expandKeybindings && dom.panelKeybindingsDetails) {
      dom.panelKeybindingsDetails.open = true;
      const revealSection = () => {
        if (typeof dom.panelKeybindingsDetails.scrollIntoView === "function") {
          dom.panelKeybindingsDetails.scrollIntoView({ block: "start", behavior: "smooth" });
        }
      };
      if (typeof window.requestAnimationFrame === "function") {
        window.requestAnimationFrame(revealSection);
      } else {
        revealSection();
      }
    }
  }

  function switchTab(tabName) {
    applySettingsTarget(tabName, true);
  }

  let lastSettingsLocaleTag = "";

  function applyLocale() {
    const raw = snapshot.locale || navigator.language || "en";
    if (window.LumenI18n) {
      const resolved = window.LumenI18n.resolveLocale(raw);
      const localeChanged = lastSettingsLocaleTag !== resolved;
      dom.root.lang = resolved;
      if (localeChanged) {
        lastSettingsLocaleTag = resolved;
        window.LumenI18n.setLocale(raw, () => {
          applyLocale();
          renderAll();
        });
        window.LumenI18n.applyToDocument(document);
      }
    } else {
      const fallbackLang = isZh() ? "zh-CN" : "en";
      if (lastSettingsLocaleTag !== fallbackLang) {
        lastSettingsLocaleTag = fallbackLang;
        dom.root.lang = fallbackLang;
      }
    }
    document.title = tKey("tray.lumen_settings_cf194e");
    dom.sidebarHeading.textContent = tKey("settings.preferences_9dfd34");
    if (window.LumenSettingsAssist && typeof window.LumenSettingsAssist.updateLocale === "function") {
      window.LumenSettingsAssist.updateLocale();
    }

    const verWithBuild = formattedAppVersionWithBuild();
    const verPlain = verWithBuild.replace(/^v/i, "");
    if (dom.sidebarVersion) {
      dom.sidebarVersion.textContent = verWithBuild;
    }
    if (dom.aboutMeta) {
      dom.aboutMeta.textContent = tKey("about.version_meta_win", { version: verPlain });
    }

    const colophonParts = tKey("about.colophon_template", { brand: "\0" }).split("\0");
    if (dom.aboutColophonPrefix) {
      dom.aboutColophonPrefix.textContent = (colophonParts[0] || "").trim();
    }
    if (dom.aboutColophonSuffix) {
      const suffix = (colophonParts[1] || "").trim();
      dom.aboutColophonSuffix.textContent = suffix;
      dom.aboutColophonSuffix.hidden = !suffix;
    }
    if (dom.aboutColophon) {
      dom.aboutColophon.setAttribute("aria-label", tKey("settings.built_with_love_and_gemini_c13c2c"));
    }

    dom.aiApikeyInput.placeholder = tKey("settings.leave_blank_to_keep_saved_7e43b6");
    dom.snippetTitleInput.placeholder = tKey("snippets.optional_defaults_to_first_line_727a87");
    dom.snippetContentInput.placeholder = tKey("settings.enter_snippet_body_click_variable_0da4d8");
  }

  function applyThemeAndLocale() {
    const mode = String(snapshot.theme_mode || "system").toLowerCase();
    let effectiveDark = null;
    if (mode === "dark") {
      effectiveDark = true;
    } else if (mode === "light") {
      effectiveDark = false;
    } else if (typeof snapshot.dark_mode === "boolean") {
      effectiveDark = snapshot.dark_mode;
    }

    if (effectiveDark === true) {
      dom.root.classList.add("dark");
      dom.root.classList.remove("theme-light");
    } else if (effectiveDark === false) {
      dom.root.classList.remove("dark");
      dom.root.classList.add("theme-light");
    } else {
      dom.root.classList.remove("dark", "theme-light");
    }
    dom.root.classList.toggle("backdrop-active", Boolean(snapshot.backdrop_active));

    applyLocale();
  }

  function showToast(message, isError) {
    if (!message) return;
    dom.toast.textContent = message;
    dom.toast.classList.toggle("is-error", Boolean(isError));
    dom.toast.hidden = false;
    if (toastTimer) {
      clearTimeout(toastTimer);
    }
    toastTimer = setTimeout(() => {
      dom.toast.hidden = true;
      toastTimer = null;
    }, 2800);
  }

  function formatHotkeyString(modifiers, vk) {
    if ((modifiers & 0x000f) === 0 && (vk === VK_LWIN || vk === VK_RWIN)) {
      return vk === VK_RWIN ? "RWin" : "Win";
    }
    const parts = [];
    if (modifiers & MOD_CONTROL) parts.push("Ctrl");
    if (modifiers & MOD_ALT) parts.push("Alt");
    if (modifiers & MOD_SHIFT) parts.push("Shift");
    if (modifiers & MOD_WIN) parts.push("Win");
    let keyName = VK_LABELS[vk];
    if (!keyName) {
      if (vk >= 0x70 && vk <= 0x87) {
        keyName = "F" + (vk - 0x70 + 1);
      } else if ((vk >= 0x41 && vk <= 0x5a) || (vk >= 0x30 && vk <= 0x39)) {
        keyName = String.fromCharCode(vk);
      } else {
        keyName = "VK_" + vk.toString(16).toUpperCase();
      }
    }
    parts.push(keyName);
    return parts.join("+");
  }

  function domEventToVk(e) {
    const code = e.code || "";
    if (code === "Space") return 0x20;
    if (code === "Enter" || code === "NumpadEnter") return 0x0d;
    if (code === "Tab") return 0x09;
    if (code === "Backspace") return 0x08;
    if (code === "Escape") return 0x1b;
    if (code.startsWith("Key") && code.length === 4) {
      return code.charCodeAt(3);
    }
    if (code.startsWith("Digit") && code.length === 6) {
      return code.charCodeAt(5);
    }
    if (code.startsWith("F")) {
      const fn = Number(code.slice(1));
      if (Number.isInteger(fn) && fn >= 1 && fn <= 24) {
        return 0x70 + fn - 1;
      }
    }
    if (OEM_VK_MAP[code]) {
      return OEM_VK_MAP[code];
    }
    const key = String(e.key || "");
    if (key === " ") return 0x20;
    if (key.length === 1 && /^[a-z0-9]$/i.test(key)) {
      return key.toUpperCase().charCodeAt(0);
    }
    return null;
  }

  function renderHotkeySection() {
    const resolvedMods =
      typeof snapshot.hotkey_modifiers === "number" ? snapshot.hotkey_modifiers : MOD_ALT;
    const resolvedVk =
      typeof snapshot.hotkey_vk === "number" && snapshot.hotkey_vk > 0 ? snapshot.hotkey_vk : 0x20;
    const activeDoubleTap =
      normalizeDoubleTapSpec(snapshot.hotkey_double_tap) ||
      normalizeDoubleTapSpec(snapshot.hotkey_status && snapshot.hotkey_status.shortcut);
    if (!activeDoubleTap && resolvedVk > 0) {
      lastStandardHotkey = { modifiers: resolvedMods, vk: resolvedVk };
    }
    const shortcutText =
      activeDoubleTap ||
      (snapshot.hotkey_status && snapshot.hotkey_status.shortcut) ||
      formatHotkeyString(resolvedMods, resolvedVk);

    dom.hotkeyKeycaps.textContent = "";
    if (recordingHotkey) {
      dom.hotkeyKeycaps.classList.add("is-recording");
      dom.hotkeyKeycaps.textContent = tKey("keybindings.press_combo_global_win");
      dom.hotkeyRecordBtn.textContent = tKey("common.cancel");
    } else {
      dom.hotkeyKeycaps.classList.remove("is-recording");
      const tokens = shortcutText.split("+").filter(Boolean);
      for (const tok of tokens) {
        const kbd = document.createElement("kbd");
        kbd.textContent = tok;
        dom.hotkeyKeycaps.appendChild(kbd);
      }
      dom.hotkeyRecordBtn.textContent = tKey("settings.record_c52d7a");
    }

    if (dom.hotkeyDoubleTapLabel) {
      dom.hotkeyDoubleTapLabel.textContent = tKey(
        "settings.hotkey.double_tap_label",
        null,
        "Double-Tap Trigger"
      );
    }
    if (dom.hotkeyDoubleTapChips) {
      dom.hotkeyDoubleTapChips.setAttribute(
        "aria-label",
        tKey("settings.hotkey.double_tap_label", null, "Double-Tap Trigger")
      );
      const chipLabels = {
        "": tKey("settings.hotkey.double_tap_none", null, "Standard shortcut"),
        "Double+Ctrl": tKey("settings.hotkey.double_tap_ctrl", null, "Double-Ctrl"),
        "Double+Alt": tKey("settings.hotkey.double_tap_alt", null, "Double-Alt"),
        "Double+Shift": tKey("settings.hotkey.double_tap_shift", null, "Double-Shift"),
        "Double+Win": tKey("settings.hotkey.double_tap_win", null, "Double-Win"),
      };
      dom.hotkeyDoubleTapChips.querySelectorAll(".seg-btn").forEach((btn) => {
        const val = btn.dataset.doubleTap || "";
        if (Object.prototype.hasOwnProperty.call(chipLabels, val)) {
          btn.textContent = chipLabels[val];
        }
        const selected = val === activeDoubleTap;
        btn.classList.toggle("is-active", selected);
        btn.setAttribute("aria-pressed", selected ? "true" : "false");
      });
    }

    const conflict = snapshot.hotkey_status && snapshot.hotkey_status.conflict;
    if (conflict) {
      dom.hotkeyConflictBanner.hidden = false;
      dom.hotkeyConflictBanner.textContent = `${tKey("settings.shortcut_conflict_aae8e1")}${conflict}`;
    } else {
      dom.hotkeyConflictBanner.hidden = true;
      dom.hotkeyConflictBanner.textContent = "";
    }

    if (dom.cheatGlobalHotkey) {
      dom.cheatGlobalHotkey.textContent = shortcutText;
    }
  }

  function renderClipboardHotkeySection() {
    if (!dom.clipboardHotkeyKeycaps || !dom.clipboardHotkeyRecordBtn) return;
    const status = snapshot.clipboard_hotkey_status || null;
    const shortcutText = (status && status.shortcut) || "";

    dom.clipboardHotkeyKeycaps.textContent = "";
    if (recordingClipboardHotkey) {
      dom.clipboardHotkeyKeycaps.classList.add("is-recording");
      dom.clipboardHotkeyKeycaps.textContent = tKey("keybindings.press_combo_fkey_win");
      dom.clipboardHotkeyRecordBtn.textContent = tKey("common.cancel");
    } else {
      dom.clipboardHotkeyKeycaps.classList.remove("is-recording");
      if (shortcutText) {
        const tokens = shortcutText.split("+").filter(Boolean);
        for (const tok of tokens) {
          const kbd = document.createElement("kbd");
          kbd.textContent = tok;
          dom.clipboardHotkeyKeycaps.appendChild(kbd);
        }
      } else {
        const unset = document.createElement("span");
        unset.className = "hotkey-unset-label";
        unset.textContent = tKey("common.not_set");
        dom.clipboardHotkeyKeycaps.appendChild(unset);
      }
      dom.clipboardHotkeyRecordBtn.textContent = tKey("settings.record_c52d7a");
    }

    if (dom.clipboardHotkeyClearBtn) {
      dom.clipboardHotkeyClearBtn.textContent = tKey("settings.clear_719ea3");
      dom.clipboardHotkeyClearBtn.disabled = !shortcutText && !(status && status.conflict);
    }

    if (dom.clipboardHotkeyConflictBanner) {
      const conflict = status && status.conflict;
      if (conflict) {
        dom.clipboardHotkeyConflictBanner.hidden = false;
        dom.clipboardHotkeyConflictBanner.textContent = `${tKey("settings.shortcut_conflict_aae8e1")}${conflict}`;
      } else {
        dom.clipboardHotkeyConflictBanner.hidden = true;
        dom.clipboardHotkeyConflictBanner.textContent = "";
      }
    }
  }

  function buildPanelKeybindingRow(item) {
    const KB = window.LumenKeybindings;
    const isRecordingThis = recordingPanelActionId === item.action_id;
    const row = document.createElement("div");
    row.className = "kb-row";
    row.dataset.actionId = item.action_id;

    const labelWrap = document.createElement("div");
    labelWrap.className = "kb-row-label";
    const nameSpan = document.createElement("span");
    nameSpan.textContent = KB ? KB.actionLabel(item.action_id, tKey) : item.action_id;
    labelWrap.appendChild(nameSpan);
    if (item.is_customized) {
      const dot = document.createElement("span");
      dot.className = "kb-dot";
      dot.title = tKey("keybindings.customized");
      labelWrap.appendChild(dot);
    }
    const extConflicts = snapshot.keybinding_external_conflicts || {};
    if (extConflicts[item.action_id]) {
      const extBadge = document.createElement("span");
      extBadge.className = "kb-ext-badge";
      extBadge.textContent = tKey("keybindings.in_use");
      extBadge.title = tKey("keybindings.in_use_tooltip");
      labelWrap.appendChild(extBadge);
    }
    row.appendChild(labelWrap);

    const controls = document.createElement("div");
    controls.className = "kb-row-controls";

    const caps = document.createElement("div");
    caps.className = "keycaps" + (isRecordingThis ? " is-recording" : "");
    if (isRecordingThis) {
      caps.textContent = tKey("keybindings.press_key_esc");
    } else if (Array.isArray(item.current_keycaps) && item.current_keycaps.length > 0) {
      for (const tok of item.current_keycaps) {
        const kbd = document.createElement("kbd");
        kbd.textContent = tok;
        caps.appendChild(kbd);
      }
      if (item.action_id === "panel.toggle_floating_preview") {
        const hint = document.createElement("span");
        hint.className = "kb-space-hint";
        hint.textContent = tKey("keybindings.plus_space");
        hint.title = tKey("keybindings.space_floating_hint");
        caps.appendChild(hint);
      }
    } else if (item.action_id === "panel.toggle_floating_preview") {
      const kbd = document.createElement("kbd");
      kbd.textContent = "Space";
      const browsePill = document.createElement("span");
      browsePill.className = "kb-browse-pill";
      browsePill.textContent = tKey("keybindings.browse");
      caps.appendChild(kbd);
      caps.appendChild(browsePill);
      caps.title = tKey("keybindings.space_floating_record_hint");
    } else {
      const unbound = document.createElement("span");
      unbound.className = "kb-unbound";
      unbound.textContent = tKey("keybindings.unbound");
      caps.appendChild(unbound);
    }
    controls.appendChild(caps);

    const recBtn = document.createElement("button");
    recBtn.type = "button";
    recBtn.className = "btn btn-secondary btn-sm";
    recBtn.textContent = isRecordingThis ? tKey("common.cancel") : tKey("keybindings.record");
    recBtn.addEventListener("click", () => {
      if (recordingPanelActionId === item.action_id) {
        stopPanelKeybindingRecording(true);
      } else {
        setPanelKeybindingRecording(item.action_id, true);
      }
    });
    controls.appendChild(recBtn);

    if (item.current_canonical) {
      const clearBtn = document.createElement("button");
      clearBtn.type = "button";
      clearBtn.className = "btn btn-secondary btn-sm";
      clearBtn.textContent = tKey("settings.clear_719ea3");
      clearBtn.addEventListener("click", () => {
        stopPanelKeybindingRecording(true);
        postToHost({ type: "set_keybinding", action_id: item.action_id, chord: null, conflict_mode: "reject" });
      });
      controls.appendChild(clearBtn);
    }

    if (item.is_customized) {
      const resetBtn = document.createElement("button");
      resetBtn.type = "button";
      resetBtn.className = "btn btn-secondary btn-sm";
      resetBtn.textContent = tKey("common.reset");
      resetBtn.addEventListener("click", () => {
        stopPanelKeybindingRecording(true);
        postToHost({ type: "reset_keybinding", action_id: item.action_id });
      });
      controls.appendChild(resetBtn);
    }

    row.appendChild(controls);
    return row;
  }

  function renderPanelKeybindingsSection() {
    if (!kbRegistry || !dom.panelKeybindingsList) return;
    const KB = window.LumenKeybindings;
    const list = Array.isArray(snapshot.keybindings) && snapshot.keybindings.length > 0
      ? snapshot.keybindings
      : KB.DEFAULT_WINDOWS_ENTRIES;
    kbRegistry.update(list);

    const entries = kbRegistry.all();
    const customCount = kbRegistry.customizedCount();
    const extConflictCount = Object.keys(snapshot.keybinding_external_conflicts || {}).length;

    if (dom.panelKeybindingsSummaryMeta) {
      dom.panelKeybindingsSummaryMeta.classList.toggle("is-customized", customCount > 0 || extConflictCount > 0);
      const conflictPrefix = extConflictCount > 0
        ? tKey("keybindings.os_conflict_prefix", { count: extConflictCount })
        : "";
      dom.panelKeybindingsSummaryMeta.textContent = customCount > 0
        ? conflictPrefix + tKey("keybindings.customized_count", { count: customCount })
        : conflictPrefix + tKey("keybindings.actions_summary", { count: entries.length });
    }
    if (dom.keybindingsExternalStatus) {
      dom.keybindingsExternalStatus.classList.toggle("is-warn", extConflictCount > 0);
      dom.keybindingsExternalStatus.textContent = extConflictCount > 0
        ? tKey("keybindings.os_conflict_notice", { count: extConflictCount })
        : tKey("keybindings.zero_conflicts_notice");
    }
    if (dom.keybindingsResetAllBtn) {
      dom.keybindingsResetAllBtn.disabled = customCount === 0;
    }

    if (dom.keybindingConflictBanner) {
      const conflict = snapshot.keybinding_conflict;
      if (conflict && conflict.target_action_id && conflict.existing_action_id) {
        dom.keybindingConflictBanner.hidden = false;
        dom.keybindingConflictBanner.textContent = "";
        const existingName = KB.actionLabel(conflict.existing_action_id, tKey);
        const msg = document.createElement("div");
        msg.className = "kb-conflict-text";
        msg.textContent = tKey("keybindings.conflict_assigned_to", { shortcut: conflict.candidate_label, action: existingName });
        dom.keybindingConflictBanner.appendChild(msg);

        const actions = document.createElement("div");
        actions.className = "kb-conflict-actions";
        if (conflict.can_swap) {
          const swapBtn = document.createElement("button");
          swapBtn.type = "button";
          swapBtn.className = "btn btn-primary btn-sm";
          swapBtn.textContent = tKey("keybindings.swap");
          swapBtn.addEventListener("click", () => {
            postToHost({
              type: "set_keybinding",
              action_id: conflict.target_action_id,
              chord: conflict.candidate_canonical,
              conflict_mode: "swap",
            });
          });
          actions.appendChild(swapBtn);
        }
        const replaceBtn = document.createElement("button");
        replaceBtn.type = "button";
        replaceBtn.className = "btn btn-secondary btn-sm";
        replaceBtn.textContent = tKey("keybindings.replace_unbind");
        replaceBtn.addEventListener("click", () => {
          postToHost({
            type: "set_keybinding",
            action_id: conflict.target_action_id,
            chord: conflict.candidate_canonical,
            conflict_mode: "replace",
          });
        });
        actions.appendChild(replaceBtn);

        const cancelBtn = document.createElement("button");
        cancelBtn.type = "button";
        cancelBtn.className = "btn btn-secondary btn-sm";
        cancelBtn.textContent = tKey("common.cancel");
        cancelBtn.addEventListener("click", () => {
          postToHost({ type: "dismiss_keybinding_conflict" });
        });
        actions.appendChild(cancelBtn);

        dom.keybindingConflictBanner.appendChild(actions);
      } else {
        dom.keybindingConflictBanner.hidden = true;
        dom.keybindingConflictBanner.textContent = "";
      }
    }

    dom.panelKeybindingsList.textContent = "";
    for (const cat of KB.PRIMARY_CATEGORIES) {
      const groupItems = entries.filter((item) => item.category === cat);
      if (groupItems.length === 0) continue;
      const groupEl = document.createElement("div");
      groupEl.className = "kb-group";
      const titleEl = document.createElement("div");
      titleEl.className = "kb-group-title";
      titleEl.textContent = KB.categoryLabel(cat, tKey);
      groupEl.appendChild(titleEl);

      const well = document.createElement("div");
      well.className = "well kb-well";
      for (const item of groupItems) {
        well.appendChild(buildPanelKeybindingRow(item));
      }
      groupEl.appendChild(well);
      dom.panelKeybindingsList.appendChild(groupEl);
    }

    if (dom.panelQuickKeybindingsList) {
      const quickItems = entries.filter((item) => item.category === KB.QUICK_ACTIONS_CATEGORY);
      const quickCustom = quickItems.filter((item) => item.is_customized).length;
      if (dom.panelQuickKeybindingsMeta) {
        dom.panelQuickKeybindingsMeta.textContent = quickCustom > 0
          ? tKey("keybindings.customized_count", { count: quickCustom })
          : "";
      }
      dom.panelQuickKeybindingsList.textContent = "";
      for (const item of quickItems) {
        dom.panelQuickKeybindingsList.appendChild(buildPanelKeybindingRow(item));
      }
    }

    if (dom.fileActionHelpNote) {
      const altKey = kbRegistry.label("panel.alternate_action") || tKey("keybindings.alternate_shortcut_noun");
      dom.fileActionHelpNote.textContent = tKey("keybindings.enter_alt_swap_desc", { key: altKey });
    }

    if (dom.aboutKeybindingsSummary) {
      dom.aboutKeybindingsSummary.textContent = customCount > 0
        ? tKey("keybindings.panel_customized_desc", { count: customCount })
        : tKey("keybindings.all_panel_shortcuts_desc");
    }
  }

  function formatTimestamp(rawTs) {
    if (!rawTs) return tKey("settings.built_in_baseline_rates_02e7e9");
    const ms = rawTs > 1e12 ? rawTs : rawTs * 1000;
    try {
      const dateLocale = (dom.root && dom.root.lang) || (isZh() ? "zh-CN" : "en-US");
      return new Date(ms).toLocaleString(dateLocale, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return String(rawTs);
    }
  }

  function renderGeneralTab() {
    dom.launchAtLoginToggle.checked = Boolean(snapshot.launch_at_login);
    renderHotkeySection();
    renderPanelKeybindingsSection();

    const activeTheme = String(snapshot.theme_mode || "system").toLowerCase();
    dom.themeSegmented.querySelectorAll(".seg-btn").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.theme === activeTheme);
    });

    dom.localeSelect.value =
      (window.LumenI18n && snapshot.locale && window.LumenI18n.parseTag(snapshot.locale)) ||
      "";

    const activeFileAction = String(snapshot.default_file_action || "open").toLowerCase();
    dom.fileActionSegmented.querySelectorAll(".seg-btn").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.fileAction === activeFileAction);
    });

    if (dom.explorerQuicklookToggle) {
      dom.explorerQuicklookToggle.checked = snapshot.explorer_quicklook_enabled !== false;
    }
    if (dom.showRecentFilesToggle) {
      dom.showRecentFilesToggle.checked = Boolean(snapshot.show_recent_files);
    }

    dom.selectionEnabledToggle.checked = Boolean(snapshot.selection_enabled);
    dom.clipboardEnabledToggle.checked = Boolean(snapshot.clipboard_enabled);
    if (dom.clipDeleteConfirm) {
      dom.clipDeleteConfirm.checked = !snapshot.skip_clip_delete_confirmation;
    }
    renderClipboardHotkeySection();

    if (dom.clipboardMigrationBanner) {
      const migrationPending = Boolean(snapshot.clipboard_migration_pending);
      dom.clipboardMigrationBanner.hidden = !migrationPending;
      if (migrationPending && dom.clipboardMigrationText) {
        dom.clipboardMigrationText.textContent = tKey("clipboard.off_by_default_desc");
      }
    }

    const limit = Math.max(20, Math.min(1000, Number(snapshot.clipboard_limit) || 200));
    if (document.activeElement !== dom.clipboardLimitRange && document.activeElement !== dom.clipboardLimitInput) {
      dom.clipboardLimitRange.value = String(limit);
      dom.clipboardLimitInput.value = String(limit);
    }

    const clipItems = Array.isArray(snapshot.clipboard_items) ? snapshot.clipboard_items : [];
    if (!confirmClearClipboard) refreshCleanupCount();
    dom.clipboardItemsSummary.textContent = `${tKey("settings.inspect_recent_clipboard_entries_f82d04")} (${clipItems.length})`;

    dom.clipboardClearBtn.hidden = confirmClearClipboard;
    if (dom.clipAge) dom.clipAge.disabled = confirmClearClipboard;
    if (dom.clipKind) dom.clipKind.disabled = confirmClearClipboard;
    dom.clipboardClearConfirmBtn.hidden = !confirmClearClipboard;
    dom.clipboardClearCancelBtn.hidden = !confirmClearClipboard;

    dom.clipboardItemsList.textContent = "";
    if (clipItems.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_clipboard_history_yet_da472e");
      dom.clipboardItemsList.appendChild(empty);
    } else {
      for (const item of clipItems.slice(0, 30)) {
        const row = document.createElement("div");
        row.className = "list-item";

        const kindLower = String(item.kind || "").toLowerCase();
        const paths = Array.isArray(item.paths)
          ? item.paths.map((p) => String(p || "").trim()).filter(Boolean)
          : [];
        const isFiles = kindLower === "files" || paths.length > 0;
        const imageUri = typeof item.image_data_uri === "string" ? item.image_data_uri.trim() : "";
        const hasImageThumb =
          imageUri.startsWith("data:image/") || imageUri.startsWith("https://lumen-local.invalid/");

        if (hasImageThumb) {
          const thumb = document.createElement("img");
          thumb.className = "clip-item-thumb";
          thumb.src = imageUri;
          thumb.alt = tKey("settings.clipboard_image_thumbnail_2dff8b");
          row.appendChild(thumb);
        }

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";

        if (isFiles) {
          const filesBadge = document.createElement("span");
          filesBadge.className = "badge";
          filesBadge.textContent = tKey("settings.files_9fb4f1");
          top.appendChild(filesBadge);
        } else if (hasImageThumb || kindLower === "image") {
          const imgBadge = document.createElement("span");
          imgBadge.className = "badge";
          imgBadge.textContent = tKey("settings.image_e1003c");
          top.appendChild(imgBadge);
        }

        const title = document.createElement("span");
        title.className = "list-item-title";
        if (isFiles) {
          const firstPath = paths[0] || String(item.file_path || "").trim();
          const firstName = firstPath ? firstPath.split(/[\\/]/).filter(Boolean).pop() || firstPath : "";
          if (paths.length > 1 && firstName) {
            title.textContent = tKey("index.files_summary_more", { first: firstName, rest: paths.length - 1 });
          } else {
            title.textContent = item.preview || firstName || item.file_path || tKey("settings.files_6ce6c5");
          }
        } else {
          title.textContent = item.preview || item.text || item.file_path || item.kind;
        }
        top.appendChild(title);
        if (item.pinned) {
          const pin = document.createElement("span");
          pin.className = "badge badge-accent";
          pin.textContent = tKey("apps.pinned_badge");
          top.appendChild(pin);
        }
        main.appendChild(top);

        const subParts = [];
        if (isFiles) {
          const summaryPaths = paths.length > 0 ? paths : (item.file_path ? [item.file_path] : []);
          if (summaryPaths.length > 0) {
            const shown = summaryPaths.slice(0, 2).join(" · ");
            const suffix = summaryPaths.length > 2 ? ` (+${summaryPaths.length - 2})` : "";
            subParts.push(shown + suffix);
          }
        }
        if (item.source_app) {
          subParts.push(item.source_app);
        }
        if (subParts.length > 0) {
          const sub = document.createElement("div");
          sub.className = isFiles ? "list-item-sub clip-files-path" : "list-item-sub";
          sub.textContent = subParts.join(" · ");
          sub.title = isFiles && paths.length > 0 ? paths.join("\n") : sub.textContent;
          main.appendChild(sub);
        }
        row.appendChild(main);

        const actions = document.createElement("div");
        actions.className = "btn-row";
        const pinBtn = document.createElement("button");
        pinBtn.type = "button";
        pinBtn.className = "btn btn-secondary btn-sm";
        pinBtn.textContent = item.pinned ? tKey("agent.unpin") : tKey("agent.pin");
        pinBtn.addEventListener("click", () => {
          postToHost({
            type: "clipboard_action",
            action: item.pinned ? "unpin" : "pin",
            id: item.id,
          });
        });

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        const isConfirming = pendingItemDeleteId === item.id;
        delBtn.className = isConfirming ? "btn btn-danger btn-sm" : "btn btn-secondary btn-sm";
        delBtn.textContent = isConfirming ? tKey("common.confirm_delete") : tKey("clipboard.delete_f6fdbe");
        delBtn.addEventListener("click", () => {
          if (snapshot.skip_clip_delete_confirmation || pendingItemDeleteId === item.id) {
            pendingItemDeleteId = null;
            postToHost({ type: "clipboard_action", action: "delete", id: item.id });
          } else {
            pendingItemDeleteId = item.id;
            renderGeneralTab();
          }
        });

        actions.appendChild(pinBtn);
        actions.appendChild(delBtn);
        row.appendChild(actions);
        dom.clipboardItemsList.appendChild(row);
      }
    }

    dom.bookmarksEnabledToggle.checked = Boolean(snapshot.bookmarks_enabled);
    dom.currencyAutoToggle.checked = Boolean(snapshot.currency_auto_refresh);
    const formattedTime = formatTimestamp(snapshot.currency_updated_at);
    dom.currencyUpdatedLabel.textContent = window.LumenI18n
      ? window.LumenI18n.tKey("currency.last_updated", { time: formattedTime })
      : tKey("currency.last_updated", { time: formattedTime });
  }

  function isFileIndexingEnabled() {
    if (typeof snapshot.file_indexing_enabled === "boolean") {
      return snapshot.file_indexing_enabled;
    }
    if (snapshot.index_status && typeof snapshot.index_status.file_indexing_enabled === "boolean") {
      return snapshot.index_status.file_indexing_enabled;
    }
    return true;
  }

  function tKeyWithFallback(key) {
    return tKey(key);
  }

  function renderSidebarStatusDot() {
    const idx = snapshot.index_status || { ready: true, indexing: false };
    if (!isFileIndexingEnabled() || idx.file_indexing_enabled === false) {
      if (dom.sidebarStatusDot) {
        dom.sidebarStatusDot.className = "status-dot";
      }
      return "";
    }
    const contentCov = idx.content_coverage || null;
    const semCov = idx.semantic_coverage || null;
    const isPaused = Boolean(
      idx.indexing_paused ||
      (contentCov && contentCov.paused) ||
      (semCov && semCov.paused)
    );
    const dotClass = isPaused
      ? "is-pending"
      : idx.indexing
        ? "is-indexing"
        : idx.ready
          ? ""
          : "is-pending";
    if (dom.sidebarStatusDot) {
      dom.sidebarStatusDot.className = "status-dot " + dotClass;
    }
    return dotClass;
  }

  function renderIndexStatusUI() {
    const idx = snapshot.index_status || { ready: true, indexing: false, total_items: 0, message: null };
    const fileIndexingEnabled = isFileIndexingEnabled() && idx.file_indexing_enabled !== false;
    const contentCov = idx.content_coverage || null;
    const semCov = idx.semantic_coverage || null;
    const imgCov = idx.image_coverage || null;
    const isPaused = Boolean(
      idx.indexing_paused ||
      (contentCov && contentCov.paused) ||
      (semCov && semCov.paused)
    );

    if (dom.fileIndexingEnabledToggle) {
      dom.fileIndexingEnabledToggle.checked = fileIndexingEnabled;
    }
    if (dom.fileIndexingOffBanner) {
      dom.fileIndexingOffBanner.hidden = fileIndexingEnabled;
      dom.fileIndexingOffBanner.textContent = tKeyWithFallback(
        "settings.file_indexing.off_banner",
        "文件索引已关闭，本地文件搜索已停用并已释放内存。您的目录规则与索引库已安全保留，随时可重新开启。",
        "File indexing is turned off and index memory has been released. Your saved folder rules and database remain intact and can be re-enabled anytime."
      );
    }

    const dotClass = renderSidebarStatusDot();
    const summaryText = !fileIndexingEnabled
      ? tKeyWithFallback("status.file_indexing_off", "文件索引已关闭", "File indexing off")
      : isPaused
        ? tKey("settings.indexing_paused_aedd69")
        : idx.indexing
          ? tKey("settings.indexing_in_progress_447744")
          : idx.ready
            ? tKey("ui.index_ready_5207f2")
            : tKey("settings.preparing_index_e23764");

    dom.indexStatusDot.className = dotClass ? "status-dot " + dotClass : "status-dot";
    dom.indexStatusSummary.textContent = summaryText;
    dom.indexTotalPill.textContent = !fileIndexingEnabled
      ? tKeyWithFallback("status.file_indexing_off", "文件索引已关闭", "File indexing off")
      : tKey("index.items_count", { count: idx.total_items || 0 });

    if (dom.indexReindexBtn) {
      dom.indexReindexBtn.disabled = Boolean(!fileIndexingEnabled || idx.indexing || scopeApplyPending);
      if (scopeApplyPending) {
        dom.indexReindexBtn.className = "btn btn-secondary";
        dom.indexReindexBtn.textContent = tKey("index.applying_scope");
      } else if (idx.indexing) {
        dom.indexReindexBtn.className = "btn btn-secondary";
        dom.indexReindexBtn.textContent = tKey("settings.reindexing_6d4416");
      } else if (scopeDirty) {
        dom.indexReindexBtn.className = "btn btn-primary";
        dom.indexReindexBtn.textContent = tKey("index.apply_scope_reindex");
      } else {
        dom.indexReindexBtn.className = "btn btn-secondary";
        dom.indexReindexBtn.textContent = tKey("tray.reindex");
      }
    }
    if (dom.scopeApplyBtn) {
      dom.scopeApplyBtn.disabled = Boolean(!fileIndexingEnabled || idx.indexing || scopeApplyPending);
      dom.scopeApplyBtn.textContent = scopeApplyPending
        ? tKey("common.applying")
        : tKey("settings.apply_scope_fc7e6f");
    }
    if (dom.aboutReindexBtn) {
      dom.aboutReindexBtn.disabled = Boolean(!fileIndexingEnabled || idx.indexing);
      dom.aboutReindexBtn.textContent = idx.indexing
        ? tKey("settings.reindexing_6d4416")
        : tKey("tray.reindex");
    }

    if (fileIndexingEnabled && idx.message) {
      dom.indexStatusMsg.hidden = false;
      dom.indexStatusMsg.textContent = localizeIndexErrorClient(idx.message);
    } else {
      dom.indexStatusMsg.hidden = true;
      dom.indexStatusMsg.textContent = "";
    }

    // Clickable semantic engine status badge in #tab-index header
    if (dom.indexSemanticBadge) {
      const g = snapshot.gemma_status || {};
      const backendLabel =
        (semCov && semCov.backend_label) ||
        (String(snapshot.embedding_backend || "gemma").toLowerCase() === "local_openai"
          ? tKey("settings.local_openai_73063e")
          : "Gemma 2");
      const semChunks = semCov ? Number(semCov.embedded_chunks) || 0 : Number(g.semantic_chunks) || 0;
      let semCls = "badge badge-btn";
      let semText = "";
      if (semCov && semCov.error) {
        semCls += " badge-err";
        semText = tKey("index.semantic_error_backend", { backend: backendLabel });
      } else if (semCov && semCov.running) {
        semCls += " badge-warn";
        semText = tKey("index.semantic_indexing_backend", { backend: backendLabel });
      } else if (snapshot.gemma_semantic_enabled || semChunks > 0) {
        semCls += " badge-ok";
        semText = `${backendLabel} · ${semChunks}`;
      } else {
        semText = tKey("settings.semantic_off_240aed");
      }
      dom.indexSemanticBadge.className = semCls;
      dom.indexSemanticBadge.textContent = semText;
    }

    const formatScanPhaseLabel = (rawPhase) => {
      const norm = String(rawPhase || "").trim().toLowerCase();
      if (norm === "preparing") return tKey("settings.preparing_96a9b7");
      if (norm === "scanning" || norm === "scan") return tKey("window.scanning_e230f6");
      if (norm === "finalizing") return tKey("settings.finalizing_d42837");
      if (norm === "done") return tKey("common.done");
      return rawPhase ? String(rawPhase) : tKey("window.scanning_e230f6");
    };
    const sp = idx.scan_progress || null;
    const spPhaseNorm = sp ? String(sp.phase || "").trim().toLowerCase() : "";
    const showScan = Boolean(idx.indexing || (sp && spPhaseNorm !== "done"));

    // Live Indexing Pipeline Progress Well (#index-pipeline-progress)
    if (dom.indexPipelineProgress) {
      const showContent = Boolean(
        contentCov &&
        (contentCov.total > 0 || contentCov.running || contentCov.paused || contentCov.failed > 0 || contentCov.error)
      );
      const showSemantic = Boolean(
        semCov &&
        (semCov.documents_enabled || semCov.embedded_chunks > 0 || semCov.running || semCov.paused || semCov.error)
      );
      const showImage = Boolean(
        imgCov &&
        (imgCov.vectors > 0 || imgCov.vector_limit > 0 || imgCov.running || imgCov.pending || imgCov.limited)
      );
      const batteryPaused = Boolean(idx.battery_paused) && !isPaused;
      const allowHeavyOnBattery = Boolean(idx.allow_heavy_on_battery) && !isPaused;
      const showBatteryOverrideBadge = !batteryPaused && allowHeavyOnBattery;
      const showPipeline =
        fileIndexingEnabled &&
        (showScan ||
          showContent ||
          showSemantic ||
          showImage ||
          Boolean(idx.indexing) ||
          isPaused ||
          batteryPaused ||
          showBatteryOverrideBadge);
      dom.indexPipelineProgress.hidden = !showPipeline;

      if (dom.indexBatteryBanner) {
        dom.indexBatteryBanner.hidden = !batteryPaused;
        if (batteryPaused) {
          if (dom.indexBatteryBannerText) {
            dom.indexBatteryBannerText.textContent = tKey(
              "settings.battery.paused_notice",
              null,
              "Semantic & image indexing paused on battery to save power."
            );
          }
          if (dom.indexBatteryContinueBtn) {
            dom.indexBatteryContinueBtn.textContent = tKey(
              "settings.battery.continue_button",
              null,
              "Continue on Battery"
            );
          }
        }
      }

      if (dom.indexBatteryOverrideBadge) {
        dom.indexBatteryOverrideBadge.hidden = !showBatteryOverrideBadge;
        if (showBatteryOverrideBadge) {
          dom.indexBatteryOverrideBadge.textContent = tKey(
            "settings.battery.continuing_notice",
            null,
            "Continuing on battery (resets on AC)"
          );
        }
      }

      if (dom.pipelineScanRow) {
        dom.pipelineScanRow.hidden = !showScan;
        if (showScan) {
          const processed = sp ? Number(sp.processed) || 0 : 0;
          const total = sp && typeof sp.total === "number" && Number.isFinite(sp.total) && sp.total > 0 ? sp.total : null;
          if (dom.pipelineScanLabel) {
            dom.pipelineScanLabel.textContent = sp
              ? tKey("index.file_scan_phase", { phase: formatScanPhaseLabel(sp.phase) })
              : tKey("settings.file_scan_preparing_91ed3f");
          }
          const parts = [
            total !== null
              ? `${processed} / ${total}`
              : processed > 0
                ? tKey("index.scanned_count", { count: processed })
                : tKey("settings.scanning_36c4a0"),
          ];
          if (total !== null) {
            const pct = Math.max(0, Math.min(100, Math.round((processed / total) * 100)));
            parts.push(`${pct}%`);
            dom.pipelineScanBar.value = pct;
          } else {
            dom.pipelineScanBar.removeAttribute("value");
          }
          if (sp && typeof sp.eta_ms === "number" && Number.isFinite(sp.eta_ms)) {
            parts.push(tKey("index.eta", { duration: formatDurationMs(sp.eta_ms) }));
          }
          dom.pipelineScanText.textContent = parts.join(" · ");
        }
      }

      if (dom.indexPauseResumeBtn) {
        dom.indexPauseResumeBtn.textContent = isPaused
          ? tKey("settings.resume_indexing_83138d")
          : tKey("settings.pause_indexing_071cac");
      }

      if (dom.pipelineContentRow) {
        dom.pipelineContentRow.hidden = !showContent;
        if (showContent) {
          const checked = Number(contentCov.checked) || 0;
          const total = Number(contentCov.total) || 0;
          const pct = total > 0 ? Math.max(0, Math.min(100, Math.round((checked / total) * 100))) : 0;
          dom.pipelineContentBar.value = pct;
          const parts = [`${checked} / ${total}`];
          if (contentCov.paused) parts.push(tKey("settings.paused_c7dfb6"));
          else if (contentCov.running) parts.push(`${pct}%`);
          if (contentCov.failed > 0) {
            parts.push(tKey("index.failed_count", { count: contentCov.failed }));
          }
          dom.pipelineContentText.textContent = parts.join(" · ");
          if (contentCov.error) {
            dom.pipelineContentErr.hidden = false;
            dom.pipelineContentErr.textContent = contentCov.error;
          } else {
            dom.pipelineContentErr.hidden = true;
            dom.pipelineContentErr.textContent = "";
          }
        }
      }

      if (dom.pipelineSemanticRow) {
        dom.pipelineSemanticRow.hidden = !showSemantic;
        if (showSemantic) {
          const embedded = Number(semCov.embedded_chunks) || 0;
          const limit = Number(semCov.chunk_limit) || 0;
          const pct = limit > 0 ? Math.max(0, Math.min(100, Math.round((embedded / limit) * 100))) : 0;
          dom.pipelineSemanticBar.value = pct;
          dom.pipelineSemanticLabel.textContent = semCov.backend_label
            ? `${tKey("settings.semantic_vectors_c259fb")} (${semCov.backend_label})`
            : tKey("settings.semantic_vectors_c259fb");
          const parts = [limit > 0 ? `${embedded} / ${limit}` : String(embedded)];
          if (semCov.paused) parts.push(tKey("settings.paused_c7dfb6"));
          else if (semCov.limited) parts.push(tKey("settings.limit_reached_068bb7"));
          else if (semCov.running) parts.push(tKey("settings.running_73989d"));
          dom.pipelineSemanticText.textContent = parts.join(" · ");
          if (semCov.error) {
            dom.pipelineSemanticErr.hidden = false;
            dom.pipelineSemanticErr.textContent = semCov.error;
          } else {
            dom.pipelineSemanticErr.hidden = true;
            dom.pipelineSemanticErr.textContent = "";
          }
        }
      }

      if (dom.pipelineImageRow) {
        dom.pipelineImageRow.hidden = !showImage;
        if (showImage) {
          const vecs = Number(imgCov.vectors) || 0;
          const vLimit = Number(imgCov.vector_limit) || 0;
          const parts = [vLimit > 0 ? `${vecs} / ${vLimit}` : String(vecs)];
          if (imgCov.limited) parts.push(tKey("settings.limit_reached_068bb7"));
          else if (imgCov.running) parts.push(tKey("settings.running_73989d"));
          else if (imgCov.pending) parts.push(tKey("settings.pending_96f608"));
          dom.pipelineImageText.textContent = parts.join(" · ");
        }
      }
    }

    // Status & About Tab: 4-Card Metric Grid, Warnings, Watcher, Scan Progress
    dom.aboutIndexState.className = "badge " + (isPaused ? "badge-warn" : idx.indexing ? "badge-warn" : idx.ready ? "badge-ok" : "");
    dom.aboutIndexState.textContent = summaryText;
    dom.aboutIndexCount.textContent = String(idx.total_items || 0);

    if (dom.aboutDocsCount) {
      dom.aboutDocsCount.textContent = String(idx.documents || 0);
    }
    if (dom.aboutSemanticCount) {
      const semCount = semCov
        ? Number(semCov.embedded_chunks) || 0
        : Number((snapshot.gemma_status && snapshot.gemma_status.semantic_chunks) || 0);
      dom.aboutSemanticCount.textContent = String(semCount);
    }
    if (dom.aboutSemanticSub) {
      const label = (semCov && semCov.backend_label) || "";
      if (label) {
        dom.aboutSemanticSub.hidden = false;
        dom.aboutSemanticSub.textContent = label;
      } else {
        dom.aboutSemanticSub.hidden = true;
        dom.aboutSemanticSub.textContent = "";
      }
    }
    if (dom.aboutPlaceholdersCount) {
      dom.aboutPlaceholdersCount.textContent = String(idx.placeholders || 0);
    }
    if (dom.aboutImagesSub) {
      const imgCount = imgCov
        ? Number(imgCov.vectors) || 0
        : Number((snapshot.gemma_status && snapshot.gemma_status.image_vectors) || 0);
      if (imgCount > 0 || (imgCov && imgCov.vector_limit > 0)) {
        dom.aboutImagesSub.hidden = false;
        dom.aboutImagesSub.textContent = tKey("index.image_vectors_count", { count: imgCount });
      } else {
        dom.aboutImagesSub.hidden = true;
        dom.aboutImagesSub.textContent = "";
      }
    }

    if (dom.aboutWarningsWell) {
      const unreadable = Number(idx.entries_unreadable) || 0;
      const unverified = Number(idx.unverified) || 0;
      const docsNotRead = Number(idx.documents_not_read) || 0;
      const anyWarn = unreadable > 0 || unverified > 0 || docsNotRead > 0;
      dom.aboutWarningsWell.hidden = !anyWarn;
      if (dom.aboutWarnUnreadableRow) {
        dom.aboutWarnUnreadableRow.hidden = unreadable === 0;
        dom.aboutWarnUnreadableVal.textContent = String(unreadable);
      }
      if (dom.aboutWarnUnverifiedRow) {
        dom.aboutWarnUnverifiedRow.hidden = unverified === 0;
        dom.aboutWarnUnverifiedVal.textContent = String(unverified);
      }
      if (dom.aboutWarnDocsRow) {
        dom.aboutWarnDocsRow.hidden = docsNotRead === 0;
        dom.aboutWarnDocsVal.textContent = String(docsNotRead);
      }
    }

    if (dom.aboutWatcherPill) {
      const ws = String(idx.watcher_state || "idle").toLowerCase();
      let wCls = "badge";
      let wText = tKey("settings.idle_cc1ebd");
      if (ws === "watching") {
        wCls = "badge badge-ok";
        wText = tKey("settings.watching_96d9e0");
      } else if (ws === "scanning") {
        wCls = "badge badge-warn";
        wText = tKey("window.scanning_e230f6");
      } else if (ws === "paused") {
        wCls = "badge badge-warn";
        wText = tKey("settings.paused_c7dfb6");
      } else if (ws === "failed" || ws === "error") {
        wCls = "badge badge-err";
        wText = tKey("settings.failed_09fef5");
      }
      dom.aboutWatcherPill.className = wCls;
      dom.aboutWatcherPill.textContent = wText;

      if (dom.aboutRestartWatcherBtn) {
        dom.aboutRestartWatcherBtn.hidden = !(ws === "failed" || ws === "error");
      }
      if (dom.aboutWatcherError) {
        if (idx.watcher_error) {
          dom.aboutWatcherError.hidden = false;
          dom.aboutWatcherError.textContent = idx.watcher_error;
        } else {
          dom.aboutWatcherError.hidden = true;
          dom.aboutWatcherError.textContent = "";
        }
      }
    }

    if (dom.aboutScanProgressWrap) {
      if (showScan) {
        dom.aboutScanProgressWrap.hidden = false;
        const phaseLabel = sp ? formatScanPhaseLabel(sp.phase) : tKey("settings.preparing_96a9b7");
        dom.aboutScanPhase.textContent = tKey("index.scanning_phase", { phase: phaseLabel });
        const processed = sp ? Number(sp.processed) || 0 : 0;
        const total = sp && typeof sp.total === "number" && Number.isFinite(sp.total) && sp.total > 0 ? sp.total : null;
        const metaParts = [total !== null ? `${processed} / ${total}` : tKey("index.processed_count", { count: processed })];
        if (sp && typeof sp.eta_ms === "number" && Number.isFinite(sp.eta_ms)) {
          metaParts.push(tKey("index.eta", { duration: formatDurationMs(sp.eta_ms) }));
        }
        dom.aboutScanMeta.textContent = metaParts.join(" · ");
        if (total !== null) {
          dom.aboutScanBar.value = Math.max(0, Math.min(100, Math.round((processed / total) * 100)));
        } else {
          dom.aboutScanBar.removeAttribute("value");
        }
      } else {
        dom.aboutScanProgressWrap.hidden = true;
      }
    }

    if (idx.message) {
      dom.aboutIndexMsgWrap.hidden = false;
      dom.aboutIndexMsg.textContent = idx.message;
    } else {
      dom.aboutIndexMsgWrap.hidden = true;
      dom.aboutIndexMsg.textContent = "";
    }
  }

  function renderScopeFolderList(container, paths, groupKey, emptyText) {
    container.textContent = "";
    if (!paths || paths.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = emptyText;
      container.appendChild(empty);
      return;
    }
    for (const p of paths) {
      const row = document.createElement("div");
      row.className = "list-item";
      const pathSpan = document.createElement("span");
      pathSpan.className = "mono-path";
      pathSpan.textContent = p;
      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "btn btn-secondary btn-sm";
      removeBtn.textContent = tKey("ui.remove_e96390");
      removeBtn.addEventListener("click", () => {
        scopeDraft[groupKey] = scopeDraft[groupKey].filter((item) => item !== p);
        scopeDirty = true;
        renderIndexTab();
        if (groupKey === "content_roots") {
          requestContentScopePreview(true);
        }
      });
      row.appendChild(pathSpan);
      row.appendChild(removeBtn);
      container.appendChild(row);
    }
  }

  function renderIndexTab() {
    renderIndexStatusUI();
    const fileIndexingEnabled = isFileIndexingEnabled();
    const indexCards = [
      dom.settingsSecContentIndex,
      dom.settingsSecVolumes,
      dom.settingsSecIndexStatus,
    ];
    for (const card of indexCards) {
      if (!card) continue;
      if (card.classList) {
        card.classList.toggle("is-disabled-section", !fileIndexingEnabled);
      }
      card.setAttribute("aria-disabled", fileIndexingEnabled ? "false" : "true");
      if (card.style) {
        card.style.opacity = fileIndexingEnabled ? "" : "0.52";
        card.style.pointerEvents = fileIndexingEnabled ? "" : "none";
      }
    }
    const indexControls = [
      dom.scopeDocumentsToggle,
      dom.scopeEnableImagesToggle,
      dom.scopeImageOcrToggle,
      dom.scopeEnableCodeToggle,
      dom.scopeFilterPdf,
      dom.scopeFilterDocx,
      dom.scopeFilterText,
      dom.scopeFilterImages,
      dom.scopeAllowExt,
      dom.scopeDenyExt,
      dom.scopeDenyFolders,
      dom.scopeFilenameDenyExt,
      dom.scopeFilenameDenyFolders,
      dom.addScopeRootsBtn,
      dom.addScopeContentBtn,
      dom.addScopeAllowBtn,
      dom.addScopeDenyBtn,
      dom.scopeRevertBtn,
      dom.mftAccelerationToggle,
    ];
    for (const ctrl of indexControls) {
      if (ctrl) {
        ctrl.disabled = !fileIndexingEnabled;
      }
    }
    dom.scopeDocumentsToggle.checked = Boolean(scopeDraft.documents);
    dom.scopeEnableImagesToggle.checked = scopeDraft.enable_images !== false;
    dom.scopeImageOcrToggle.checked = Boolean(scopeDraft.image_ocr);
    if (dom.scopeEnableCodeToggle) {
      dom.scopeEnableCodeToggle.checked = Boolean(scopeDraft.enable_code);
    }
    if (dom.scopeFilterPdf) {
      dom.scopeFilterPdf.checked = scopeDraft.enable_pdf !== false;
    }
    if (dom.scopeFilterDocx) {
      dom.scopeFilterDocx.checked = scopeDraft.enable_docx !== false;
    }
    if (dom.scopeFilterText) {
      dom.scopeFilterText.checked = scopeDraft.enable_text !== false;
    }
    if (dom.scopeFilterImages) {
      dom.scopeFilterImages.checked = scopeDraft.enable_images !== false;
    }
    if (dom.scopeAllowExt && document.activeElement !== dom.scopeAllowExt) {
      dom.scopeAllowExt.value = (scopeDraft.allow_extensions || []).join(", ");
    }
    if (dom.scopeDenyExt && document.activeElement !== dom.scopeDenyExt) {
      dom.scopeDenyExt.value = (scopeDraft.deny_extensions || []).join(", ");
    }
    if (dom.scopeDenyFolders && document.activeElement !== dom.scopeDenyFolders) {
      dom.scopeDenyFolders.value = (scopeDraft.deny_folders || []).join(", ");
    }
    if (dom.scopeFilenameDenyExt && document.activeElement !== dom.scopeFilenameDenyExt) {
      dom.scopeFilenameDenyExt.value = (scopeDraft.filename_deny_extensions || []).join(", ");
    }
    if (dom.scopeFilenameDenyFolders && document.activeElement !== dom.scopeFilenameDenyFolders) {
      dom.scopeFilenameDenyFolders.value = (scopeDraft.filename_deny_folders || []).join(", ");
    }
    if (dom.scopeFilenameFilterBadge) {
      const fnRuleCount =
        (scopeDraft.filename_deny_extensions || []).length +
        (scopeDraft.filename_deny_folders || []).length;
      dom.scopeFilenameFilterBadge.hidden = fnRuleCount === 0;
      dom.scopeFilenameFilterBadge.textContent =
        fnRuleCount > 0 ? tKey("index.active_rules_count", { count: fnRuleCount }) : "";
    }

    const ocr = snapshot.ocr_status || {};
    const ocrLangs = Array.isArray(ocr.languages) ? ocr.languages : [];
    dom.ocrLanguagesList.textContent = "";
    if (ocrLangs.length > 0) {
      for (const lang of ocrLangs) {
        const pill = document.createElement("span");
        pill.className = "badge badge-accent";
        pill.textContent = lang;
        dom.ocrLanguagesList.appendChild(pill);
      }
    } else {
      const fallback = document.createElement("span");
      fallback.className = "empty-note";
      fallback.textContent = ocr.available
        ? tKey("settings.system_ocr_available_no_languages_514439")
        : tKey("settings.no_windows_ocr_language_packs_6653f2");
      dom.ocrLanguagesList.appendChild(fallback);
    }

    renderScopeFolderList(
      dom.scopeRootsList,
      scopeDraft.roots,
      "roots",
      tKey("settings.no_scan_roots_added_default_121f42")
    );

    if (dom.scopeLocalDrivesWrap && dom.scopeLocalDrivesList) {
      const existingRootsNorm = (scopeDraft.roots || []).map(normalizeWinDriveRoot).filter(Boolean);
      const isPathCoveredByRoots = (candidate) => {
        const cand = normalizeWinDriveRoot(candidate);
        return existingRootsNorm.some((root) => root === cand || cand.startsWith(root + "\\"));
      };
      const externalRootsNorm = knownExternalRootsSet();
      const fixedVols = (snapshot.mft_status && Array.isArray(snapshot.mft_status.volumes))
        ? snapshot.mft_status.volumes
        : [];
      const externalFixedVols = [];
      const candidates = fixedVols.filter((vol) => {
        const rp = String(vol && vol.root_path || "").trim();
        if (!rp) return false;
        const rpNorm = normalizeWinDriveRoot(rp);
        if (Boolean(vol && vol.is_external) || externalRootsNorm.has(rpNorm)) {
          externalFixedVols.push(vol);
          return false;
        }
        if (isPathCoveredByRoots(rpNorm)) return false;
        if (rpNorm === "c:" && existingRootsNorm.some((r) => r.startsWith("c:\\users\\"))) {
          return false;
        }
        return true;
      });
      dom.scopeLocalDrivesList.textContent = "";
      if (candidates.length > 0 || externalFixedVols.length > 0) {
        dom.scopeLocalDrivesWrap.hidden = false;
        for (const vol of candidates) {
          const rootPath = String(vol.root_path || "").trim();
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "noise-pill";
          const fsPart = vol.filesystem ? ` (${vol.filesystem})` : "";
          btn.textContent = `+ ${rootPath}${fsPart}`;
          btn.addEventListener("click", () => {
            if (!isPathCoveredByRoots(rootPath)) {
              scopeDraft.roots = [...(scopeDraft.roots || []), rootPath];
              scopeDirty = true;
              renderIndexTab();
            }
          });
          dom.scopeLocalDrivesList.appendChild(btn);
        }
        if (externalFixedVols.length > 0) {
          const names = externalFixedVols
            .map((v) => String(v.root_path || v.drive_letter || "").trim())
            .filter(Boolean)
            .join(", ");
          const note = document.createElement("div");
          note.className = "empty-note";
          note.style.flexBasis = "100%";
          note.textContent = tKey("index.external_fixed_drives_detected", { names });
          dom.scopeLocalDrivesList.appendChild(note);
        }
      } else {
        dom.scopeLocalDrivesWrap.hidden = true;
      }
    }

    renderScopeFolderList(
      dom.scopeContentList,
      scopeDraft.content_roots,
      "content_roots",
      tKey("settings.no_content_folders_selected_796d7b")
    );

    if (dom.scopePreviewWrap) {
      const hasContentRoots = Array.isArray(scopeDraft.content_roots) && scopeDraft.content_roots.length > 0;
      const preview = snapshot.content_scope_preview || null;
      if (hasContentRoots && preview) {
        dom.scopePreviewWrap.hidden = false;
        const total = Number(preview.total_files) || 0;
        dom.scopePreviewTotal.textContent = tKey("index.files_count", { count: total });
        dom.scopePreviewSummary.textContent =
          `PDF ${Number(preview.pdf) || 0} · ` +
          `Office ${Number(preview.docx) || 0} · ` +
          `${tKey("clipboard.text_c3328c")} ${Number(preview.text) || 0} · ` +
          `${tKey("settings.images_09e871")} ${Number(preview.images) || 0} · ` +
          `${tKey("settings.code_adac69")} ${Number(preview.code) || 0}`;

        const subfolders = Array.isArray(preview.top_subfolders) ? preview.top_subfolders : [];
        const deniedSet = new Set((scopeDraft.deny_folders || []).map((f) => String(f).trim().toLowerCase()));
        const visibleSubfolders = subfolders.filter((sf) => {
          const nm = String((sf && sf.name) || "").trim().toLowerCase();
          return nm && !deniedSet.has(nm);
        });
        dom.scopeNoiseList.textContent = "";
        if (visibleSubfolders.length > 0) {
          dom.scopeNoiseWrap.hidden = false;
          for (const sf of visibleSubfolders.slice(0, 10)) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "noise-pill" + (sf.suggested_noise ? " is-suggested" : "");
            btn.textContent = `× ${sf.name} (${Number(sf.count) || 0})`;
            btn.title = sf.noise_reason
              ? `${sf.path || sf.name} — ${sf.noise_reason}`
              : (sf.path || sf.name);
            btn.addEventListener("click", () => {
              const name = String(sf.name || "").trim();
              if (!name) return;
              const exists = (scopeDraft.deny_folders || []).some(
                (item) => String(item).trim().toLowerCase() === name.toLowerCase()
              );
              if (!exists) {
                scopeDraft.deny_folders = [...(scopeDraft.deny_folders || []), name];
                scopeDirty = true;
                renderIndexTab();
                requestContentScopePreview(true);
              }
            });
            dom.scopeNoiseList.appendChild(btn);
          }
        } else {
          dom.scopeNoiseWrap.hidden = true;
        }
      } else {
        dom.scopePreviewWrap.hidden = true;
      }
    }
    renderScopeFolderList(
      dom.scopeAllowList,
      scopeDraft.allow,
      "allow",
      tKey("settings.leave_empty_to_scan_default_0e3b89")
    );
    renderScopeFolderList(
      dom.scopeDenyList,
      scopeDraft.deny,
      "deny",
      tKey("settings.no_excluded_folders_added_3fe33e")
    );

    dom.scopeDirtyPill.hidden = !scopeDirty;
    dom.scopeRevertBtn.hidden = !scopeDirty;

    // External Volumes
    const vols = Array.isArray(snapshot.external_volumes) ? snapshot.external_volumes : [];
    dom.externalVolumesList.textContent = "";
    if (vols.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_external_or_network_volumes_07dd39");
      dom.externalVolumesList.appendChild(empty);
    } else {
      for (const vol of vols) {
        const row = document.createElement("div");
        row.className = "list-item";

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";

        const title = document.createElement("span");
        title.className = "list-item-title";
        title.textContent = vol.name || vol.path;
        top.appendChild(title);

        if (vol.protocol_badge || vol.kind) {
          const proto = document.createElement("span");
          proto.className = "badge";
          proto.textContent = vol.protocol_badge || vol.kind;
          top.appendChild(proto);
        }

        const mountBadge = document.createElement("span");
        mountBadge.className = "badge " + (vol.available ? "badge-ok" : "badge-warn");
        mountBadge.textContent = vol.available ? tKey("settings.mounted_44042a") : tKey("settings.offline_e01fa7");
        top.appendChild(mountBadge);

        const idxBadge = document.createElement("span");
        idxBadge.className = "badge " + (vol.indexed ? "badge-accent" : "");
        idxBadge.textContent = vol.indexed ? tKey("settings.indexed_ec8be4") : tKey("settings.not_indexed_abb400");
        top.appendChild(idxBadge);

        if (vol.needs_refresh) {
          const refBadge = document.createElement("span");
          refBadge.className = "badge badge-warn";
          refBadge.textContent = tKey("settings.needs_refresh_868dc3");
          top.appendChild(refBadge);
        }

        main.appendChild(top);
        const sub = document.createElement("div");
        sub.className = "mono-path";
        sub.textContent = vol.path;
        main.appendChild(sub);
        row.appendChild(main);

        const btns = document.createElement("div");
        btns.className = "btn-row";
        const indexBtn = document.createElement("button");
        indexBtn.type = "button";
        indexBtn.className = "btn btn-secondary btn-sm";
        indexBtn.disabled = !vol.available;
        indexBtn.textContent = vol.indexed ? tKey("settings.reindex_247a3d") : tKey("settings.index_c2df9b");
        indexBtn.addEventListener("click", () => {
          postToHost({ type: "volume_action", action: "index", path: vol.path });
        });
        btns.appendChild(indexBtn);

        if (vol.indexed) {
          const forgetBtn = document.createElement("button");
          forgetBtn.type = "button";
          forgetBtn.className = "btn btn-danger btn-sm";
          forgetBtn.textContent = tKey("settings.forget_03d5d8");
          forgetBtn.addEventListener("click", () => {
            postToHost({ type: "volume_action", action: "forget", path: vol.path });
          });
          btns.appendChild(forgetBtn);
        }

        row.appendChild(btns);
        dom.externalVolumesList.appendChild(row);
      }
    }

    // Read-only NTFS MFT / USN Journal diagnostics & per-volume telemetry
    const mft = snapshot.mft_status || {};
    if (dom.mftAccelerationToggle) {
      dom.mftAccelerationToggle.checked = Boolean(
        typeof snapshot.mft_acceleration_enabled === "boolean"
          ? snapshot.mft_acceleration_enabled
          : mft.enabled
      );
    }
    const mftVols = Array.isArray(mft.volumes) ? mft.volumes : [];
    const mftTelemetry = Array.isArray(mft.telemetry) ? mft.telemetry : [];
    const telemetryByDrive = new Map();
    for (const item of mftTelemetry) {
      if (item && item.drive) {
        telemetryByDrive.set(String(item.drive).toUpperCase(), item);
      }
    }
    dom.mftVolumesList.textContent = "";
    if (mftVols.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_fixed_ntfs_drives_detected_7c520d");
      dom.mftVolumesList.appendChild(empty);
    } else {
      for (const vol of mftVols) {
        const row = document.createElement("div");
        row.className = "list-item";

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";

        const title = document.createElement("span");
        title.className = "list-item-title";
        const label = vol.volume_label ? ` (${vol.volume_label})` : "";
        title.textContent = `${vol.drive_letter || vol.root_path || ""}${label}`;
        top.appendChild(title);

        if (vol.filesystem) {
          const fsBadge = document.createElement("span");
          fsBadge.className = "badge";
          fsBadge.textContent = vol.filesystem;
          top.appendChild(fsBadge);
        }

        const accessBadge = document.createElement("span");
        if (vol.mft_accessible) {
          accessBadge.className = "badge badge-ok";
          accessBadge.textContent = tKey("settings.mft.ready_no_uac");
        } else if (vol.usn_journal_readable) {
          accessBadge.className = "badge badge-warn";
          accessBadge.textContent = tKey("settings.mft.standard_usn");
        } else if (vol.access_state === "not_ntfs") {
          accessBadge.className = "badge";
          accessBadge.textContent = tKey("settings.mft.non_ntfs");
        } else {
          accessBadge.className = "badge badge-warn";
          accessBadge.textContent = tKey("settings.standard_watcher_no_uac_e4f448");
        }
        top.appendChild(accessBadge);

        const driveKey = String(vol.drive_letter || "").toUpperCase();
        const tel = telemetryByDrive.get(driveKey);
        if (tel && tel.effective_engine) {
          const engBadge = document.createElement("span");
          engBadge.className = "badge " + (tel.effective_engine === "mft" ? "badge-ok" : "");
          engBadge.textContent = `${tel.effective_engine}${tel.phase ? ` · ${tel.phase}` : ""}`;
          top.appendChild(engBadge);
        }

        main.appendChild(top);
        const sub = document.createElement("div");
        sub.className = "mono-path";
        const parts = [vol.root_path || ""];
        if (!vol.mft_accessible && vol.fallback_reason) {
          parts.push(vol.fallback_reason);
        }
        if (tel) {
          parts.push(
            tKey("settings.mft.telemetry_summary", { indexed: tel.indexed || 0, enumerated: tel.enumerated || 0, replayed: tel.replayed_changes || 0, elapsed: tel.elapsed_ms || 0 })
          );
          if (tel.recovery_reason) {
            parts.push(tel.recovery_reason);
          }
        }
        sub.textContent = parts.filter(Boolean).join(" · ");
        main.appendChild(sub);

        row.appendChild(main);
        dom.mftVolumesList.appendChild(row);
      }
    }
  }

  function normalizeTargetLang(raw) {
    const key = String(raw || "").trim().toLowerCase();
    return TARGET_LANG_ALIASES[key] || "simplified_chinese";
  }

  function loadProviderIntoForm(prov) {
    editingProviderId = prov ? prov.id : null;
    dom.aiFormHeading.textContent = prov
      ? tKey("settings.edit_provider_35c3de")
      : tKey("settings.add_provider_eb3851");
    dom.aiNameInput.value = prov ? prov.name || "" : "";
    dom.aiBaseurlInput.value = prov ? prov.base_url || "" : "";
    if (dom.aiApiFormatSelect) {
      dom.aiApiFormatSelect.value = prov && prov.api_format === "anthropic_messages"
        ? "anthropic_messages"
        : "openai_chat";
    }
    dom.aiModelInput.value = prov ? prov.model || "" : "";
    dom.aiApikeyInput.value = "";
    dom.aiSetActiveCheck.checked = prov ? Boolean(prov.active) : true;
    dom.aiClearKeyWrap.hidden = !(prov && prov.has_api_key);
    dom.aiClearKeyCheck.checked = false;
    dom.aiTestBtn.disabled = !editingProviderId;
    dom.aiCancelEditBtn.hidden = !editingProviderId;
  }

  function setGemmaAssetBadge(el, ready, label) {
    el.className = "badge " + (ready ? "badge-ok" : "");
    el.textContent = `${label} · ${ready ? tKey("settings.ready_20c7c5") : tKey("settings.missing_92185d")}`;
  }

  function formatGemmaBytes(bytes) {
    const n = Math.max(0, Number(bytes) || 0);
    if (n >= 1000 * 1000 * 1000) return `${(n / (1000 * 1000 * 1000)).toFixed(2)} GB`;
    if (n >= 1000 * 1000) return `${Math.round(n / (1000 * 1000))} MB`;
    if (n >= 1000) return `${Math.round(n / 1000)} KB`;
    return `${n} B`;
  }

  function gemmaAssetSizes(g) {
    const hasModel = Boolean(g.has_model);
    const hasProjector = Boolean(g.has_projector);
    const hasRuntime = Boolean(g.has_runtime);
    const modelBytes = Number(g.model_size_bytes) || (hasModel ? 309855456 : 0);
    const projectorBytes = Number(g.projector_size_bytes) || (hasProjector ? 554821056 : 0);
    const runtimeBytes = Number(g.runtime_size_bytes) || 0;
    return { hasModel, hasProjector, hasRuntime, modelBytes, projectorBytes, runtimeBytes };
  }

  function updateGemmaDeleteConfirmCopy(target, g) {
    if (!dom.gemmaDeleteConfirmText) return;
    const { hasModel, hasProjector, hasRuntime, modelBytes, projectorBytes, runtimeBytes } = gemmaAssetSizes(g);
    let key = "gemma.confirm_uninstall_all_body";
    let bytes = modelBytes + projectorBytes + runtimeBytes;
    if (target === "text") {
      if (hasProjector) {
        key = "gemma.confirm_uninstall_text_cascade_body";
        bytes = modelBytes + runtimeBytes + projectorBytes;
      } else {
        key = "gemma.confirm_uninstall_text_body";
        bytes = modelBytes + runtimeBytes;
      }
    } else if (target === "image") {
      if (!hasModel && hasRuntime) {
        key = "gemma.confirm_uninstall_image_orphan_body";
        bytes = projectorBytes + runtimeBytes;
      } else {
        key = "gemma.confirm_uninstall_image_body";
        bytes = projectorBytes;
      }
    }
    const size = formatGemmaBytes(bytes);
    dom.gemmaDeleteConfirmText.textContent = tKey(key, { size }, `Remove local model files to free ${size}?`);
  }

  function openGemmaDeleteConfirm(target) {
    const g = snapshot.gemma_status || {};
    pendingGemmaDeleteTarget = target;
    if (dom.gemmaDownloadConfirm) dom.gemmaDownloadConfirm.hidden = true;
    updateGemmaDeleteConfirmCopy(target, g);
    if (dom.gemmaDeleteConfirm) dom.gemmaDeleteConfirm.hidden = false;
  }

  function renderGemmaSection() {
    const g = snapshot.gemma_status || {};
    const isVulkan = Boolean(g.vulkan_available) || String(g.recommended_backend || "").toLowerCase() === "vulkan";
    if (isVulkan) {
      dom.gemmaBackendBadge.className = "badge badge-ok";
      dom.gemmaBackendBadge.textContent = g.gpu_name ? `Vulkan · ${g.gpu_name}` : "Vulkan GPU";
    } else {
      dom.gemmaBackendBadge.className = "badge";
      dom.gemmaBackendBadge.textContent = g.avx2_available ? "CPU AVX2" : "CPU AVX2 (Fallback)";
    }

    const vramMb = Number(g.vram_mb) || 0;
    if (vramMb > 0) {
      dom.gemmaVramBadge.hidden = false;
      dom.gemmaVramBadge.className = "badge badge-accent";
      dom.gemmaVramBadge.textContent = vramMb >= 1024
        ? `${(vramMb / 1024).toFixed(1).replace(/\.0$/, "")} GB VRAM`
        : `${vramMb} MB VRAM`;
    } else {
      dom.gemmaVramBadge.hidden = true;
      dom.gemmaVramBadge.textContent = "";
    }

    if (dom.gemmaAdviceBanner) {
      const advice = String(g.hardware_advice || "").toLowerCase();
      const vramLabel = vramMb >= 1024
        ? `${(vramMb / 1024).toFixed(1).replace(/\.0$/, "")} GB`
        : `${vramMb} MB`;
      const ramGb = Number(g.total_ram_gb) || 0;
      const gpuLabel = g.gpu_name ? `${vramLabel} (${g.gpu_name})` : vramLabel;
      if (advice === "recommended") {
        dom.gemmaAdviceBanner.hidden = false;
        dom.gemmaAdviceBanner.className = "advice-banner advice-banner--ok";
        dom.gemmaAdviceBanner.textContent = window.LumenI18n
          ? window.LumenI18n.tKey("gemma.advice_recommended", { gpu: gpuLabel })
          : tKey("gemma.advice_recommended", { gpu: gpuLabel });
      } else if (advice === "caution") {
        dom.gemmaAdviceBanner.hidden = false;
        dom.gemmaAdviceBanner.className = "advice-banner advice-banner--warn";
        dom.gemmaAdviceBanner.textContent = window.LumenI18n
          ? window.LumenI18n.tKey("gemma.advice_caution", { gpu: gpuLabel })
          : tKey("gemma.advice_caution_win", { gpu: gpuLabel });
      } else if (advice === "not_recommended") {
        dom.gemmaAdviceBanner.hidden = false;
        dom.gemmaAdviceBanner.className = "advice-banner advice-banner--warn";
        dom.gemmaAdviceBanner.textContent = window.LumenI18n
          ? window.LumenI18n.tKey("gemma.advice_not_recommended", { ram: String(ramGb || 8) })
          : tKey("gemma.advice_not_recommended_win");
      } else {
        dom.gemmaAdviceBanner.hidden = true;
      }
    }

    dom.gemmaSemanticToggle.checked = Boolean(snapshot.gemma_semantic_enabled);
    if (dom.allowLanHttpTitle) {
      dom.allowLanHttpTitle.textContent = tKey(
        "settings.network.allow_lan_http_title",
        null,
        "Allow LAN / Private-Network HTTP"
      );
    }
    if (dom.allowLanHttpDesc) {
      dom.allowLanHttpDesc.textContent = tKey(
        "settings.network.allow_lan_http_desc",
        null,
        "Allow plaintext HTTP endpoints on private LANs (RFC 1918, IPv6 ULA, or .local) for local AI and embeddings. Loopback-only by default."
      );
    }
    if (dom.allowLanHttpToggle) {
      dom.allowLanHttpToggle.checked = Boolean(snapshot.allow_lan_http);
    }
    setGemmaAssetBadge(dom.gemmaAssetModel, Boolean(g.has_model), tKey("settings.text_model_309_mb_b69492"));
    setGemmaAssetBadge(dom.gemmaAssetProjector, Boolean(g.has_projector), tKey("settings.image_projector_555_mb_062d62"));
    setGemmaAssetBadge(dom.gemmaAssetRuntime, Boolean(g.has_runtime), "llama-server.exe");

    const idxStatus = snapshot.index_status || {};
    const semCov = idxStatus.semantic_coverage || null;
    const imgCov = idxStatus.image_coverage || null;
    const liveChunks = semCov ? Number(semCov.embedded_chunks) || 0 : Number(g.semantic_chunks) || 0;
    const liveImages = imgCov ? Number(imgCov.vectors) || 0 : Number(g.image_vectors) || 0;
    const chunkLimit = semCov ? Number(semCov.chunk_limit) || 0 : 0;
    const vectorLimit = imgCov ? Number(imgCov.vector_limit) || 0 : 0;

    dom.gemmaChunksCount.textContent = chunkLimit > 0 ? `${liveChunks} / ${chunkLimit}` : String(liveChunks);
    dom.gemmaImagesCount.textContent = vectorLimit > 0 ? `${liveImages} / ${vectorLimit}` : String(liveImages);
    dom.gemmaHomeDir.textContent = g.home_dir || "%LOCALAPPDATA%\\Lumen\\Gemma2";

    const rawMirror = String(snapshot.gemma_mirror || "auto").toLowerCase();
    const gemmaMirror = rawMirror === "hf_mirror"
      ? "hf_mirror"
      : (rawMirror === "huggingface" ? "huggingface" : "auto");
    if (dom.gemmaMirrorSelect && document.activeElement !== dom.gemmaMirrorSelect) {
      dom.gemmaMirrorSelect.value = gemmaMirror;
    }

    const embeddingBackend = String(snapshot.embedding_backend || "gemma").toLowerCase() === "local_openai"
      ? "local_openai"
      : "gemma";
    if (dom.embeddingBackendSelect && document.activeElement !== dom.embeddingBackendSelect) {
      dom.embeddingBackendSelect.value = embeddingBackend;
    }
    if (dom.localOpenAiUrlInput && document.activeElement !== dom.localOpenAiUrlInput) {
      dom.localOpenAiUrlInput.value = snapshot.local_openai_url || "";
    }
    if (dom.localOpenAiModelInput && document.activeElement !== dom.localOpenAiModelInput) {
      dom.localOpenAiModelInput.value = snapshot.local_openai_model || "";
    }
    if (dom.localOpenAiDisclosure && !localOpenAiDisclosureTouched) {
      dom.localOpenAiDisclosure.open = embeddingBackend === "local_openai";
    }
    if (dom.localOpenAiStatus) {
      const testResult = typeof snapshot.local_openai_test_result === "string"
        ? snapshot.local_openai_test_result.trim()
        : "";
      if (testResult) {
        dom.localOpenAiStatus.hidden = false;
        dom.localOpenAiStatus.textContent = testResult;
      } else {
        dom.localOpenAiStatus.hidden = true;
        dom.localOpenAiStatus.textContent = "";
      }
    }

    const downloading = Boolean(g.downloading);
    const uninstalling = Boolean(g.uninstalling);
    const semRunning = Boolean(semCov && (semCov.running || (semCov.pending && !semCov.paused)));
    const imgRunning = Boolean(imgCov && imgCov.running);
    const indexing = Boolean(g.indexing) || semRunning || imgRunning;
    const hasDownloadPct = typeof g.download_progress_pct === "number" && Number.isFinite(g.download_progress_pct);

    const { hasModel, hasProjector, hasRuntime, modelBytes, projectorBytes, runtimeBytes } = gemmaAssetSizes(g);
    const anyInstalled = hasModel || hasProjector || hasRuntime;
    const showOrphanRuntime = !hasModel && !hasProjector && hasRuntime;
    if (dom.gemmaInstalledWell) {
      dom.gemmaInstalledWell.hidden = !anyInstalled;
    }
    if (dom.gemmaInstalledTextRow) {
      dom.gemmaInstalledTextRow.hidden = !hasModel;
      if (hasModel && dom.gemmaInstalledTextSize) {
        dom.gemmaInstalledTextSize.textContent = `~${formatGemmaBytes(modelBytes + runtimeBytes)}`;
      }
    }
    if (dom.gemmaInstalledDivider) {
      dom.gemmaInstalledDivider.hidden = !(hasModel && hasProjector);
    }
    if (dom.gemmaInstalledImageRow) {
      dom.gemmaInstalledImageRow.hidden = !hasProjector;
      if (hasProjector && dom.gemmaInstalledImageSize) {
        dom.gemmaInstalledImageSize.textContent = `~${formatGemmaBytes(projectorBytes + (!hasModel ? runtimeBytes : 0))}`;
      }
    }
    if (dom.gemmaInstalledRuntimeRow) {
      dom.gemmaInstalledRuntimeRow.hidden = !showOrphanRuntime;
      if (showOrphanRuntime && dom.gemmaInstalledRuntimeSize) {
        dom.gemmaInstalledRuntimeSize.textContent = runtimeBytes > 0 ? `~${formatGemmaBytes(runtimeBytes)}` : "llama-server.exe";
      }
    }
    if (dom.gemmaDeleteTextBtn) dom.gemmaDeleteTextBtn.disabled = downloading || uninstalling;
    if (dom.gemmaDeleteImageBtn) dom.gemmaDeleteImageBtn.disabled = downloading || uninstalling;
    if (dom.gemmaDeleteRuntimeBtn) dom.gemmaDeleteRuntimeBtn.disabled = downloading || uninstalling;
    if (dom.gemmaDeleteConfirmBtn) dom.gemmaDeleteConfirmBtn.disabled = downloading || uninstalling;
    if (uninstalling || downloading || !anyInstalled) {
      pendingGemmaDeleteTarget = null;
      if (dom.gemmaDeleteConfirm) dom.gemmaDeleteConfirm.hidden = true;
    } else if (pendingGemmaDeleteTarget && dom.gemmaDeleteConfirm && !dom.gemmaDeleteConfirm.hidden) {
      updateGemmaDeleteConfirmCopy(pendingGemmaDeleteTarget, g);
    }

    let pct = null;
    if (downloading) {
      pct = hasDownloadPct ? Math.max(0, Math.min(100, Math.round(g.download_progress_pct))) : null;
    } else if (!uninstalling && (semRunning || indexing || embeddingBackend === "local_openai") && chunkLimit > 0) {
      pct = Math.max(0, Math.min(100, Math.round((liveChunks / chunkLimit) * 100)));
    } else if (!uninstalling && imgRunning && vectorLimit > 0) {
      pct = Math.max(0, Math.min(100, Math.round((liveImages / vectorLimit) * 100)));
    }

    let statusText = g.status_message || "";
    if (uninstalling && !statusText) {
      statusText = tKey("gemma.uninstalling_status", null, "Stopping local model runtime and removing files…");
    }
    if (!statusText) {
      if (downloading) {
        statusText = tKey("settings.downloading_and_verifying_gemma_2_1ac9f8");
      } else if (semCov && semCov.error) {
        statusText = semCov.error;
      } else if (semRunning || indexing) {
        const backendName = (semCov && semCov.backend_label) || (embeddingBackend === "local_openai" ? "Local OpenAI" : "Gemma 2");
        statusText = chunkLimit > 0
          ? tKey("gemma.building_vectors", { backend: backendName, current: liveChunks, limit: chunkLimit })
          : tKey("settings.building_local_semantic_and_image_b01ebe");
      } else if (semCov && semCov.paused) {
        statusText = tKey("settings.semantic_indexing_paused_b7db87");
      } else if (embeddingBackend === "local_openai" && chunkLimit > 0) {
        const backendName = (semCov && semCov.backend_label) || snapshot.local_openai_model || "Local OpenAI";
        statusText = tKey("gemma.local_openai_vectors", { backend: backendName, current: liveChunks, limit: chunkLimit });
      }
    }

    const showBar = downloading || uninstalling || indexing || (embeddingBackend === "local_openai" && chunkLimit > 0 && liveChunks > 0);
    const showProgress = showBar || Boolean(statusText);
    dom.gemmaProgressWrap.hidden = !showProgress;
    if (showProgress) {
      dom.gemmaStatusMsg.textContent = statusText;
      dom.gemmaProgressBar.hidden = !showBar;
      if (showBar && pct !== null) {
        dom.gemmaProgressBar.value = pct;
        dom.gemmaProgressPct.hidden = false;
        dom.gemmaProgressPct.textContent = `${pct}%`;
      } else {
        dom.gemmaProgressBar.removeAttribute("value");
        dom.gemmaProgressPct.hidden = true;
      }
    }

    const assetsReady = Boolean(g.has_model && g.has_projector && g.has_runtime);
    dom.gemmaSemanticToggle.disabled = uninstalling;
    dom.gemmaIndexBtn.disabled = downloading || uninstalling || indexing;
    dom.gemmaIndexBtn.hidden = !assetsReady && !indexing;
    dom.gemmaDownloadBtn.disabled = uninstalling || indexing;
    if (dom.gemmaImportBtn) {
      dom.gemmaImportBtn.disabled = downloading || uninstalling || indexing;
    }
    if (downloading) {
      if (dom.gemmaDownloadConfirm) dom.gemmaDownloadConfirm.hidden = true;
      dom.gemmaDownloadBtn.hidden = false;
      dom.gemmaDownloadBtn.className = "btn btn-danger";
      dom.gemmaDownloadBtn.textContent = tKey("settings.cancel_download_00e0fd");
    } else if (!assetsReady) {
      dom.gemmaDownloadBtn.hidden = false;
      dom.gemmaDownloadBtn.className = "btn btn-primary";
      dom.gemmaDownloadBtn.textContent = window.LumenI18n
        ? window.LumenI18n.tKey("gemma.one_click_setup")
        : tKey("gemma.one_click_setup");
    } else {
      if (dom.gemmaDownloadConfirm) dom.gemmaDownloadConfirm.hidden = true;
      dom.gemmaDownloadBtn.hidden = true;
      dom.gemmaIndexBtn.className = "btn btn-primary";
    }
  }

  function renderAiTab() {
    renderGemmaSection();
    dom.aiDefaultTargetLang.value = normalizeTargetLang(snapshot.translation_target_lang);

    const providers = Array.isArray(snapshot.ai_providers) ? snapshot.ai_providers : [];
    dom.aiProvidersList.textContent = "";
    if (providers.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_ai_providers_configured_yet_a17a43");
      dom.aiProvidersList.appendChild(empty);
    } else {
      for (const p of providers) {
        const row = document.createElement("div");
        row.className = "list-item";

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";

        const name = document.createElement("span");
        name.className = "list-item-title";
        name.textContent = p.name;
        top.appendChild(name);

        if (p.active) {
          const activeBadge = document.createElement("span");
          activeBadge.className = "badge badge-ok";
          activeBadge.textContent = tKey("settings.active_a733b8");
          top.appendChild(activeBadge);
        }

        if (p.model) {
          const modelBadge = document.createElement("span");
          modelBadge.className = "badge";
          modelBadge.textContent = p.model;
          top.appendChild(modelBadge);
        }

        const keyBadge = document.createElement("span");
        keyBadge.className = "badge " + (p.has_api_key ? "badge-accent" : "");
        keyBadge.textContent = p.has_api_key ? tKey("settings.key_saved_a7e158") : tKey("settings.no_key_d5b4cf");
        top.appendChild(keyBadge);

        main.appendChild(top);
        const urlSub = document.createElement("div");
        urlSub.className = "mono-path";
        urlSub.textContent = p.base_url;
        main.appendChild(urlSub);
        row.appendChild(main);

        const btns = document.createElement("div");
        btns.className = "btn-row";
        if (!p.active) {
          const useBtn = document.createElement("button");
          useBtn.type = "button";
          useBtn.className = "btn btn-secondary btn-sm";
          useBtn.textContent = tKey("settings.use_1d4d43");
          useBtn.addEventListener("click", () => {
            postToHost({
              type: "save_ai_provider",
              id: p.id,
              name: p.name,
              base_url: p.base_url,
              model: p.model,
              api_format: p.api_format || "openai_chat",
              api_key: null,
              clear_api_key: false,
              set_active: true,
            });
          });
          btns.appendChild(useBtn);
        }

        const testBtn = document.createElement("button");
        testBtn.type = "button";
        testBtn.className = "btn btn-secondary btn-sm";
        testBtn.textContent = tKey("settings.test_640ab2");
        testBtn.addEventListener("click", () => {
          postToHost({ type: "test_ai_provider", id: p.id });
        });
        btns.appendChild(testBtn);

        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "btn btn-secondary btn-sm";
        editBtn.textContent = tKey("ui.edit_530164");
        editBtn.addEventListener("click", () => loadProviderIntoForm(p));
        btns.appendChild(editBtn);

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "btn btn-danger btn-sm";
        delBtn.textContent = tKey("clipboard.delete_f6fdbe");
        delBtn.addEventListener("click", () => {
          postToHost({ type: "delete_ai_provider", id: p.id });
          if (editingProviderId === p.id) {
            loadProviderIntoForm(null);
          }
        });
        btns.appendChild(delBtn);

        row.appendChild(btns);
        dom.aiProvidersList.appendChild(row);
      }
    }

    dom.aiTestBtn.disabled = !editingProviderId;
    dom.aiCancelEditBtn.hidden = !editingProviderId;
  }

  function renderQuicklinksTab() {
    const aliases = snapshot.folder_aliases && typeof snapshot.folder_aliases === "object"
      ? Object.entries(snapshot.folder_aliases)
      : [];

    dom.folderAliasesList.textContent = "";
    if (aliases.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_folder_aliases_yet_enter_c46a01");
      dom.folderAliasesList.appendChild(empty);
    } else {
      aliases.sort((a, b) => a[0].localeCompare(b[0]));
      for (const [alias, path] of aliases) {
        const row = document.createElement("div");
        row.className = "list-item";

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";
        const badge = document.createElement("span");
        badge.className = "badge badge-accent";
        badge.textContent = "@" + alias;
        top.appendChild(badge);
        main.appendChild(top);
        const sub = document.createElement("div");
        sub.className = "mono-path";
        sub.textContent = path;
        main.appendChild(sub);
        row.appendChild(main);

        const remBtn = document.createElement("button");
        remBtn.type = "button";
        remBtn.className = "btn btn-secondary btn-sm";
        remBtn.textContent = tKey("ui.remove_e96390");
        remBtn.addEventListener("click", () => {
          postToHost({ type: "remove_folder_alias", alias });
        });
        row.appendChild(remBtn);
        dom.folderAliasesList.appendChild(row);
      }
    }

    const qsFolders = Array.isArray(snapshot.quick_switch_folders) ? snapshot.quick_switch_folders : [];
    dom.quickSwitchList.textContent = "";
    if (qsFolders.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_quick_switch_pinned_folders_4f765f");
      dom.quickSwitchList.appendChild(empty);
    } else {
      for (const folder of qsFolders) {
        const row = document.createElement("div");
        row.className = "list-item";

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";
        const name = document.createElement("span");
        name.className = "list-item-title";
        name.textContent = folder.name || folder.path;
        top.appendChild(name);
        if (folder.pinned) {
          const pin = document.createElement("span");
          pin.className = "badge badge-accent";
          pin.textContent = tKey("apps.pinned_badge");
          top.appendChild(pin);
        }
        main.appendChild(top);
        const sub = document.createElement("div");
        sub.className = "mono-path";
        sub.textContent = folder.path;
        main.appendChild(sub);
        row.appendChild(main);

        const remBtn = document.createElement("button");
        remBtn.type = "button";
        remBtn.className = "btn btn-secondary btn-sm";
        remBtn.textContent = tKey("ui.remove_e96390");
        remBtn.addEventListener("click", () => {
          postToHost({ type: "remove_quick_switch_pin", path: folder.path });
        });
        row.appendChild(remBtn);
        dom.quickSwitchList.appendChild(row);
      }
    }

    if (dom.customQuicklinksList) {
      const links = Array.isArray(snapshot.custom_quicklinks) ? snapshot.custom_quicklinks : [];
      dom.customQuicklinksList.textContent = "";
      if (links.length === 0) {
        const empty = document.createElement("div");
        empty.className = "empty-note";
        empty.textContent = tKey("ui.no_quicklinks_yet_1defd5");
        dom.customQuicklinksList.appendChild(empty);
      } else {
        for (const ql of links) {
          const row = document.createElement("div");
          row.className = "list-item";

          const main = document.createElement("div");
          main.className = "list-item-main";
          const top = document.createElement("div");
          top.className = "list-item-top";

          const name = document.createElement("span");
          name.className = "list-item-title";
          name.textContent = ql.name || ql.keyword;
          top.appendChild(name);

          const kwBadge = document.createElement("span");
          kwBadge.className = "badge badge-accent";
          kwBadge.textContent = ql.keyword;
          top.appendChild(kwBadge);

          if (ql.pinned) {
            const pinBadge = document.createElement("span");
            pinBadge.className = "badge";
            pinBadge.textContent = tKey("apps.pinned_badge");
            top.appendChild(pinBadge);
          }

          main.appendChild(top);
          const sub = document.createElement("div");
          sub.className = "mono-path";
          sub.textContent = ql.url_template;
          main.appendChild(sub);
          row.appendChild(main);

          const actions = document.createElement("div");
          actions.className = "btn-row";

          const pinBtn = document.createElement("button");
          pinBtn.type = "button";
          pinBtn.className = "btn btn-secondary btn-sm";
          pinBtn.textContent = ql.pinned ? tKey("clipboard.unpin_2eba6a") : tKey("clipboard.pin_9c9184");
          pinBtn.addEventListener("click", () => {
            postToHost({ type: "toggle_custom_quicklink_pin", id: ql.id });
          });
          actions.appendChild(pinBtn);

          const editBtn = document.createElement("button");
          editBtn.type = "button";
          editBtn.className = "btn btn-secondary btn-sm";
          editBtn.textContent = tKey("ui.edit_530164");
          editBtn.addEventListener("click", () => {
            loadQuicklinkIntoForm(ql);
          });
          actions.appendChild(editBtn);

          const delBtn = document.createElement("button");
          delBtn.type = "button";
          delBtn.className = "btn btn-danger btn-sm";
          delBtn.textContent = tKey("ui.remove_e96390");
          delBtn.addEventListener("click", () => {
            if (editingQuicklinkId === ql.id) {
              resetQuicklinkForm();
            }
            postToHost({ type: "delete_custom_quicklink", id: ql.id });
          });
          actions.appendChild(delBtn);

          row.appendChild(actions);
          dom.customQuicklinksList.appendChild(row);
        }
      }
    }

    if (dom.pinnedAppsList) {
      const pinnedApps = Array.isArray(snapshot.pinned_apps) ? snapshot.pinned_apps : [];
      dom.pinnedAppsList.textContent = "";
      if (pinnedApps.length === 0) {
        const empty = document.createElement("div");
        empty.className = "empty-note";
        empty.textContent = tKey("apps.no_pinned_apps");
        dom.pinnedAppsList.appendChild(empty);
      } else {
        for (const app of pinnedApps) {
          const row = document.createElement("div");
          row.className = "list-item";

          const main = document.createElement("div");
          main.className = "list-item-main";
          const top = document.createElement("div");
          top.className = "list-item-top";
          const title = document.createElement("span");
          title.className = "list-item-title";
          title.textContent = app.name || app.path;
          top.appendChild(title);
          main.appendChild(top);
          const sub = document.createElement("div");
          sub.className = "mono-path";
          sub.textContent = app.path;
          main.appendChild(sub);
          row.appendChild(main);

          const unpinBtn = document.createElement("button");
          unpinBtn.type = "button";
          unpinBtn.className = "btn btn-secondary btn-sm";
          unpinBtn.textContent = tKey("clipboard.unpin_2eba6a");
          unpinBtn.addEventListener("click", () => {
            postToHost({ type: "unpin_app", path: app.path });
          });
          row.appendChild(unpinBtn);
          dom.pinnedAppsList.appendChild(row);
        }
      }
    }
  }

  function loadQuicklinkIntoForm(ql) {
    editingQuicklinkId = ql ? ql.id : null;
    if (dom.qlNameInput) dom.qlNameInput.value = ql ? ql.name || "" : "";
    if (dom.qlKeywordInput) dom.qlKeywordInput.value = ql ? ql.keyword || "" : "";
    if (dom.qlUrlInput) dom.qlUrlInput.value = ql ? ql.url_template || "" : "";
    if (dom.qlPinCheck) dom.qlPinCheck.checked = Boolean(ql && ql.pinned);
    if (dom.qlCancelBtn) dom.qlCancelBtn.hidden = !editingQuicklinkId;
    if (ql && dom.qlNameInput) dom.qlNameInput.focus();
  }

  function resetQuicklinkForm() {
    loadQuicklinkIntoForm(null);
  }

  function updateSnippetPreview() {
    const raw = dom.snippetContentInput.value || "";
    if (!/\{\{(date|time|datetime|clipboard)\}\}/.test(raw)) {
      dom.snippetLivePreview.hidden = true;
      dom.snippetLivePreview.textContent = "";
      return;
    }
    const now = new Date();
    const pad = (n) => String(n).padStart(2, "0");
    const dateStr = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
    const timeStr = `${pad(now.getHours())}:${pad(now.getMinutes())}`;
    const expanded = raw.replace(/\{\{(date|time|datetime|clipboard)\}\}/g, (_, tok) => {
      if (tok === "date") return dateStr;
      if (tok === "time") return timeStr;
      if (tok === "datetime") return `${dateStr} ${timeStr}`;
      return tKey("settings.clipboard_text_f1da25");
    });
    dom.snippetLivePreview.hidden = false;
    dom.snippetLivePreview.textContent = `${tKey("settings.preview_a23570")}${expanded}`;
  }

  function resetSnippetForm() {
    editingSnippetId = null;
    dom.snippetFormHeading.textContent = tKey("snippets.new_snippet_ef30f0");
    dom.snippetAliasInput.value = "";
    dom.snippetTitleInput.value = "";
    dom.snippetContentInput.value = "";
    dom.snippetPinCheck.checked = false;
    dom.snippetCancelBtn.hidden = true;
    updateSnippetPreview();
  }

  function renderSnippetsTab() {
    const snippets = Array.isArray(snapshot.snippets) ? snapshot.snippets : [];
    dom.snippetsCountBadge.textContent = String(snippets.length);
    dom.snippetsList.textContent = "";

    if (snippets.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_saved_snippets_yet_create_13e753");
      dom.snippetsList.appendChild(empty);
      return;
    }

    for (const snip of snippets) {
      const row = document.createElement("div");
      row.className = "list-item";

      const main = document.createElement("div");
      main.className = "list-item-main";
      const top = document.createElement("div");
      top.className = "list-item-top";

      const title = document.createElement("span");
      title.className = "list-item-title";
      title.textContent = snip.title || String(snip.content || "").split(/\r?\n/)[0] || snip.alias;
      top.appendChild(title);

      if (snip.alias) {
        const aliasPill = document.createElement("span");
        aliasPill.className = "badge badge-accent";
        aliasPill.textContent = snip.alias;
        top.appendChild(aliasPill);
      }
      if (snip.pinned_to_home) {
        const pinPill = document.createElement("span");
        pinPill.className = "badge badge-ok";
        pinPill.textContent = tKey("window.pinned_f93121");
        top.appendChild(pinPill);
      }

      main.appendChild(top);
      const sub = document.createElement("div");
      sub.className = "list-item-sub";
      sub.textContent = String(snip.content || "").replace(/\s+/g, " ").trim();
      main.appendChild(sub);
      row.appendChild(main);

      const btns = document.createElement("div");
      btns.className = "btn-row";

      const pinBtn = document.createElement("button");
      pinBtn.type = "button";
      pinBtn.className = "btn btn-secondary btn-sm";
      pinBtn.textContent = snip.pinned_to_home ? tKey("agent.unpin") : tKey("agent.pin");
      pinBtn.addEventListener("click", () => {
        postToHost({ type: "toggle_snippet_pin", id: snip.id });
      });

      const editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn btn-secondary btn-sm";
      editBtn.textContent = tKey("ui.edit_530164");
      editBtn.addEventListener("click", () => {
        editingSnippetId = snip.id;
        dom.snippetFormHeading.textContent = tKey("snippets.edit_snippet_a7687a");
        dom.snippetAliasInput.value = snip.alias || "";
        dom.snippetTitleInput.value = snip.title || "";
        dom.snippetContentInput.value = snip.content || "";
        dom.snippetPinCheck.checked = Boolean(snip.pinned_to_home);
        dom.snippetCancelBtn.hidden = false;
        updateSnippetPreview();
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-danger btn-sm";
      delBtn.textContent = tKey("clipboard.delete_f6fdbe");
      delBtn.addEventListener("click", () => {
        postToHost({ type: "delete_snippet", id: snip.id });
        if (editingSnippetId === snip.id) {
          resetSnippetForm();
        }
      });

      btns.appendChild(pinBtn);
      btns.appendChild(editBtn);
      btns.appendChild(delBtn);
      row.appendChild(btns);
      dom.snippetsList.appendChild(row);
    }
  }

  function renderScriptsTab() {
    dom.scriptsEnabledToggle.checked = Boolean(snapshot.scripts_enabled);
    dom.scriptsFolderPath.textContent =
      snapshot.scripts_folder || tKey("settings.no_scripts_folder_selected_735618");

    const scripts = Array.isArray(snapshot.scripts) ? snapshot.scripts : [];
    dom.scriptsCountBadge.textContent = String(scripts.length);
    dom.scriptsList.textContent = "";

    if (scripts.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = tKey("settings.no_scripts_found_place_ps1_db1051");
      dom.scriptsList.appendChild(empty);
      return;
    }

    for (const sc of scripts) {
      const row = document.createElement("div");
      row.className = "list-item";

      const main = document.createElement("div");
      main.className = "list-item-main";
      const top = document.createElement("div");
      top.className = "list-item-top";

      const title = document.createElement("span");
      title.className = "list-item-title";
      title.textContent = sc.title || sc.id;
      top.appendChild(title);

      if (sc.alias) {
        const aliasBadge = document.createElement("span");
        aliasBadge.className = "badge badge-accent";
        aliasBadge.textContent = sc.alias;
        top.appendChild(aliasBadge);
      }
      if (sc.mode) {
        const modeBadge = document.createElement("span");
        modeBadge.className = "badge";
        modeBadge.textContent = sc.mode;
        top.appendChild(modeBadge);
      }
      if (sc.argument) {
        const argBadge = document.createElement("span");
        argBadge.className = "badge";
        argBadge.textContent = `<${sc.argument}>`;
        top.appendChild(argBadge);
      }

      main.appendChild(top);
      if (sc.description) {
        const desc = document.createElement("div");
        desc.className = "list-item-sub";
        desc.textContent = sc.description;
        main.appendChild(desc);
      }
      const pathEl = document.createElement("div");
      pathEl.className = "mono-path";
      pathEl.textContent = sc.path;
      main.appendChild(pathEl);

      row.appendChild(main);
      dom.scriptsList.appendChild(row);
    }
  }

  function diagnosisLabel(reason) {
    switch (reason) {
      case "indexed": return { text: tKey("settings.indexed_ec8be4"), cls: "badge-ok" };
      case "not_indexed": return { text: tKey("settings.not_yet_indexed_3072a1"), cls: "" };
      case "stale": return { text: tKey("settings.stale_pending_update_8d4b39"), cls: "badge-warn" };
      case "unverified": return { text: tKey("settings.awaiting_verification_e2a592"), cls: "badge-warn" };
      case "index_unavailable": return { text: tKey("settings.index_unavailable_54449a"), cls: "badge-err" };
      case "scope_unknown": return { text: tKey("settings.saved_scope_unknown_7f53f7"), cls: "badge-warn" };
      case "excluded": return { text: tKey("settings.excluded_by_scope_67b29f"), cls: "" };
      case "outside_scope": return { text: tKey("settings.outside_scope_75e6b4"), cls: "" };
      case "missing": return { text: tKey("settings.missing_92185d"), cls: "badge-err" };
      case "unreadable": return { text: tKey("settings.unreadable_e6d35c"), cls: "badge-err" };
      case "symlink": return { text: tKey("settings.symbolic_link_8f0852"), cls: "" };
      case "not_file": return { text: tKey("settings.not_a_regular_file_e91295"), cls: "" };
      case "cloud_ancestor": return { text: tKey("settings.cloud_folder_online_only_43ad88"), cls: "badge-warn" };
      case "cloud_name_only": return { text: tKey("settings.cloud_placeholder_name_only_d87f3e"), cls: "badge-accent" };
      case "outside_content_scope": return { text: tKey("settings.outside_content_scope_ed773c"), cls: "" };
      case "text_disabled": return { text: tKey("settings.document_text_off_1fa572"), cls: "" };
      case "unsupported": return { text: tKey("settings.unsupported_type_fba200"), cls: "" };
      case "pdf_helper_unconfigured": return { text: tKey("settings.pdf_helper_unconfigured_228bea"), cls: "badge-warn" };
      case "pending_gemma": return { text: tKey("settings.pending_semantic_5aab9a"), cls: "badge-warn" };
      case "gemma_limited": return { text: tKey("settings.semantic_limit_reached_26351e"), cls: "badge-err" };
      case "gemma_skipped": return { text: tKey("settings.semantic_skipped_ba864b"), cls: "" };
      case "skipped": return { text: tKey("settings.skipped_5a000a"), cls: "" };
      default: return { text: reason || "—", cls: "" };
    }
  }

  function renderUpdatesSection() {
    dom.updateCurrentVersion.textContent = formattedAppVersionWithBuild();
    if (dom.autoCheckUpdatesToggle) {
      dom.autoCheckUpdatesToggle.checked = Boolean(snapshot.auto_check_updates);
    }
    if (dom.updateChannelSelect) {
      const ch = String(snapshot.update_channel || "stable").toLowerCase();
      dom.updateChannelSelect.value = ch === "prerelease" ? "prerelease" : "stable";
      dom.updateChannelSelect.setAttribute("aria-label", tKey("settings.update_channel_6fabb4"));
    }
    if (dom.updateLastCheckRow && dom.updateLastCheckVal) {
      const lastTs = snapshot.last_update_check_at;
      if (lastTs) {
        dom.updateLastCheckRow.hidden = false;
        dom.updateLastCheckVal.textContent = formatTimestamp(lastTs);
      } else {
        dom.updateLastCheckRow.hidden = true;
        dom.updateLastCheckVal.textContent = "";
      }
    }

    const upd = snapshot.update_status || {};
    const st = String(upd.state || "idle").toLowerCase();
    const latest = String(upd.latest_version || "").trim().replace(/^v/i, "");

    let badgeCls = "";
    let badgeText = tKey("settings.not_checked_368f40");
    if (st === "checking") {
      badgeCls = "badge-warn";
      badgeText = tKey("settings.checking_820d60");
    } else if (st === "up_to_date") {
      badgeCls = "badge-ok";
      badgeText = tKey("settings.up_to_date_482e9b");
    } else if (st === "available") {
      badgeCls = "badge-accent";
      badgeText = latest
        ? `${tKey("settings.update_available_f32a45")}v${latest}`
        : tKey("settings.update_available_67fd3a");
    } else if (st === "downloading") {
      badgeCls = "badge-warn";
      badgeText = tKey("settings.downloading_c177e4");
    } else if (st === "downloaded") {
      badgeCls = upd.sha256_verified ? "badge-ok" : "badge-warn";
      badgeText = upd.sha256_verified
        ? tKey("settings.verified_sha_256_a69fa6")
        : tKey("settings.downloaded_c61970");
    } else if (st === "error") {
      badgeCls = "badge-err";
      badgeText = tKey("updates.error_badge");
    }
    dom.updateStatusBadge.className = ("badge " + badgeCls).trim();
    dom.updateStatusBadge.textContent = badgeText;

    if (upd.notes) {
      dom.updateNotesWrap.hidden = false;
      dom.updateNotesBody.textContent = upd.notes;
    } else {
      dom.updateNotesWrap.hidden = true;
      dom.updateNotesBody.textContent = "";
    }

    const shaParts = [];
    if (upd.expected_sha256) {
      shaParts.push("SHA-256: " + upd.expected_sha256);
    }
    if (upd.installer_path) {
      shaParts.push(upd.installer_path);
    }
    if (shaParts.length > 0) {
      dom.updateShaWrap.hidden = false;
      dom.updateShaText.textContent = shaParts.join(" · ");
    } else {
      dom.updateShaWrap.hidden = true;
      dom.updateShaText.textContent = "";
    }

    if (upd.error) {
      dom.updateErrorBanner.hidden = false;
      dom.updateErrorBanner.textContent = upd.error;
      if (dom.updateErrorActions) dom.updateErrorActions.hidden = false;
    } else {
      dom.updateErrorBanner.hidden = true;
      dom.updateErrorBanner.textContent = "";
      if (dom.updateErrorActions) dom.updateErrorActions.hidden = true;
    }

    const isPortableMode = Boolean(snapshot.is_portable) || upd.artifact_kind === "portable_zip";
    dom.updateCheckBtn.disabled = st === "checking" || st === "downloading";
    const canDownload = (st === "available" || (st === "error" && Boolean(upd.download_url))) && st !== "downloading";
    dom.updateDownloadBtn.hidden = !canDownload;
    dom.updateDownloadBtn.textContent = isPortableMode
      ? tKey("updates.download_portable_zip")
      : tKey("updates.download_update");
    dom.updateInstallBtn.hidden = !(upd.sha256_verified && upd.installer_path);
    dom.updateInstallBtn.textContent = isPortableMode
      ? tKey("updates.apply_portable")
      : tKey("settings.install_update_eb9aa0");
  }

  function renderAboutTab() {
    renderIndexStatusUI();
    renderUpdatesSection();
    dom.aboutDataDir.textContent = snapshot.data_dir || "";
    if (dom.aboutPortableBadge) {
      const isPortable = Boolean(snapshot.is_portable);
      dom.aboutPortableBadge.className = isPortable ? "badge badge-accent" : "badge";
      dom.aboutPortableBadge.textContent = isPortable
        ? tKey("settings.portable_mode_f45823")
        : tKey("settings.standard_2dfa66");
    }

    const diag = snapshot.file_diagnosis;
    if (!diag) {
      dom.diagnosisResultWell.hidden = true;
      return;
    }
    dom.diagnosisResultWell.hidden = false;
    if (dom.aboutAdvancedMaintenance) {
      dom.aboutAdvancedMaintenance.open = true;
    }
    dom.diagnosisPath.textContent = diag.path || "";

    const n = diagnosisLabel(diag.name);
    dom.diagnosisNameVal.className = "badge " + n.cls;
    dom.diagnosisNameVal.textContent = n.text;

    const tx = diagnosisLabel(diag.text);
    dom.diagnosisTextVal.className = "badge " + tx.cls;
    dom.diagnosisTextVal.textContent = tx.text;

    const sem = diagnosisLabel(diag.semantic);
    dom.diagnosisSemanticVal.className = "badge " + sem.cls;
    dom.diagnosisSemanticVal.textContent = sem.text;

    if (diag.error) {
      dom.diagnosisErrorBanner.hidden = false;
      dom.diagnosisErrorBanner.textContent = diag.error;
    } else {
      dom.diagnosisErrorBanner.hidden = true;
      dom.diagnosisErrorBanner.textContent = "";
    }
  }

  const dirtyTabs = new Set(VALID_TABS);

  function renderTabByName(tabName) {
    switch (tabName) {
      case "general":
        renderGeneralTab();
        break;
      case "index":
        renderIndexTab();
        break;
      case "ai":
        renderAiTab();
        break;
      case "quicklinks":
        renderQuicklinksTab();
        break;
      case "snippets":
        renderSnippetsTab();
        break;
      case "scripts":
        renderScriptsTab();
        break;
      case "about":
        renderAboutTab();
        break;
      default:
        break;
    }
  }

  function renderTabIfDirty(tabName) {
    if (!dirtyTabs.has(tabName)) return;
    dirtyTabs.delete(tabName);
    renderTabByName(tabName);
  }

  function markAllTabsDirty() {
    VALID_TABS.forEach((tabId) => dirtyTabs.add(tabId));
  }

  function renderAll() {
    applyThemeAndLocale();
    renderSidebarStatusDot();
    markAllTabsDirty();
    renderTabIfDirty(activeTab);
  }

  function handleHostMessage(raw) {
    let msg = raw;
    if (typeof msg === "string") {
      try {
        msg = JSON.parse(msg);
      } catch {
        return;
      }
    }
    if (!msg || typeof msg !== "object") return;

    switch (msg.type) {
      case "focus_settings_target": {
        applySettingsTarget(msg.tab || "general", false);
        break;
      }

      case "index_status_update": {
        if (msg.index_status && typeof msg.index_status === "object") {
          snapshot.index_status = msg.index_status;
          if (scopeApplyPending) {
            if (msg.index_status.indexing) {
              scopeApplySawIndexing = true;
            } else if (
              msg.index_status.watcher_state === "error" ||
              Boolean(msg.index_status.watcher_error)
            ) {
              scopeApplyPending = false;
              scopeApplySawIndexing = false;
            }
          }
        }
        if (snapshot.gemma_status && typeof snapshot.gemma_status === "object") {
          if (typeof msg.semantic_chunks === "number") {
            snapshot.gemma_status.semantic_chunks = msg.semantic_chunks;
          }
          if (typeof msg.image_vectors === "number") {
            snapshot.gemma_status.image_vectors = msg.image_vectors;
          }
        }
        renderSidebarStatusDot();
        if (activeTab === "index") {
          renderIndexStatusUI();
        } else {
          dirtyTabs.add("index");
        }
        if (activeTab === "about") {
          renderAboutTab();
        } else {
          dirtyTabs.add("about");
        }
        if (activeTab === "ai") {
          renderGemmaSection();
        } else {
          dirtyTabs.add("ai");
        }
        break;
      }

      case "clip_count":
        if (msg.request_id === countRequest) showCleanupCount(msg.count);
        break;

      case "settings_snapshot": {
        snapshot = Object.assign({}, snapshot, msg);
        if (!Object.prototype.hasOwnProperty.call(msg, "hotkey_double_tap")) {
          const derived = normalizeDoubleTapSpec(
            msg.hotkey_status && msg.hotkey_status.shortcut
          );
          snapshot.hotkey_double_tap = derived || null;
        }
        if (
          snapshot.settings_catalog &&
          window.LumenSettingsAssist &&
          typeof window.LumenSettingsAssist.updateCatalog === "function"
        ) {
          window.LumenSettingsAssist.updateCatalog(snapshot.settings_catalog);
        }
        if (recordingHotkey && snapshot.hotkey_recording === false) {
          recordingHotkey = false;
          pendingStandaloneWinVk = null;
          pendingDoubleTapMod = null;
        }
        if (scopeApplyPending) {
          const snapIdx = snapshot.index_status || {};
          const hasIndexError =
            snapIdx.watcher_state === "error" || Boolean(snapIdx.watcher_error);
          if (snapIdx.indexing) {
            scopeApplySawIndexing = true;
          } else if (hasIndexError) {
            scopeApplyPending = false;
            scopeApplySawIndexing = false;
          } else if (
            scopeApplySawIndexing ||
            JSON.stringify(cloneScope(snapshot.index_scope)) === scopeSubmittedKey
          ) {
            scopeApplyPending = false;
            scopeApplySawIndexing = false;
            scopeDirty = false;
          }
        }
        if (!scopeDirty) {
          scopeDraft = cloneScope(snapshot.index_scope);
        }
        renderAll();
        const prefill = typeof snapshot.pending_snippet_prefill === "string"
          ? snapshot.pending_snippet_prefill
          : "";
        if (prefill && prefill !== lastAppliedSnippetPrefill) {
          lastAppliedSnippetPrefill = prefill;
          resetSnippetForm();
          dom.snippetContentInput.value = prefill;
          updateSnippetPreview();
          switchTab("snippets");
          if (dom.snippetAliasInput) {
            dom.snippetAliasInput.focus();
          }
        } else if (!prefill) {
          lastAppliedSnippetPrefill = null;
        }
        if (
          activeTab === "index" &&
          Array.isArray(scopeDraft.content_roots) &&
          scopeDraft.content_roots.length > 0 &&
          !snapshot.content_scope_preview
        ) {
          requestContentScopePreview(false);
        }
        break;
      }

      case "picked_folder": {
        const target = String(msg.target || "");
        const pickedPath = String(msg.path || "").trim();
        if (!pickedPath) return;

        if (target === "scope_roots") {
          if (!scopeDraft.roots.includes(pickedPath)) {
            scopeDraft.roots.push(pickedPath);
            scopeDirty = true;
            renderIndexTab();
          }
        } else if (target === "scope_allow") {
          if (!scopeDraft.allow.includes(pickedPath)) {
            scopeDraft.allow.push(pickedPath);
            scopeDirty = true;
            renderIndexTab();
          }
        } else if (target === "scope_deny") {
          if (!scopeDraft.deny.includes(pickedPath)) {
            scopeDraft.deny.push(pickedPath);
            scopeDirty = true;
            renderIndexTab();
          }
        } else if (target === "scope_content") {
          if (isWindowsVolumeRoot(pickedPath)) {
            const check = validateIndexScopeDraft({ content_roots: [pickedPath] });
            showToast(check.error, true);
            return;
          }
          if (!scopeDraft.content_roots.includes(pickedPath)) {
            scopeDraft.content_roots.push(pickedPath);
            scopeDirty = true;
            renderIndexTab();
            requestContentScopePreview(true);
          }
        } else if (target === "alias") {
          dom.aliasPathInput.value = pickedPath;
        } else if (target === "quick_switch") {
          postToHost({ type: "add_quick_switch_pin", path: pickedPath, name: null });
        } else if (target === "scripts") {
          postToHost({
            type: "set_scripts_config",
            enabled: Boolean(snapshot.scripts_enabled),
            folder: pickedPath,
          });
        }
        break;
      }

      case "ai_models_result": {
        const models = Array.isArray(msg.models) ? msg.models : [];
        dom.aiModelsDatalist.textContent = "";
        dom.aiDiscoveredSelect.textContent = "";

        if (msg.error) {
          dom.aiModelsStatus.hidden = false;
          dom.aiModelsStatus.textContent = msg.error;
          dom.aiDiscoveredWrap.hidden = true;
          showToast(msg.error, true);
          return;
        }

        const placeholderOpt = document.createElement("option");
        placeholderOpt.value = "";
        placeholderOpt.textContent = tKey("ai.choose_model_count", { count: models.length });
        dom.aiDiscoveredSelect.appendChild(placeholderOpt);

        for (const m of models) {
          const dlOpt = document.createElement("option");
          dlOpt.value = m;
          dom.aiModelsDatalist.appendChild(dlOpt);

          const selOpt = document.createElement("option");
          selOpt.value = m;
          selOpt.textContent = m;
          dom.aiDiscoveredSelect.appendChild(selOpt);
        }

        dom.aiDiscoveredWrap.hidden = models.length === 0;
        dom.aiModelsStatus.hidden = false;
        dom.aiModelsStatus.textContent = tKey("ai.discovered_models_count", { count: models.length });
        break;
      }

      case "toast":
        if (
          msg.is_error &&
          scopeApplyPending &&
          !(snapshot.index_status && snapshot.index_status.indexing)
        ) {
          scopeApplyPending = false;
          scopeApplySawIndexing = false;
          if (activeTab === "index") {
            renderIndexStatusUI();
          } else {
            dirtyTabs.add("index");
          }
        }
        showToast(msg.message, msg.is_error);
        break;

      default:
        break;
    }
  }

  function commitClipboardLimit(rawVal) {
    const clamped = Math.max(20, Math.min(1000, Math.round(Number(rawVal) || 200)));
    dom.clipboardLimitRange.value = String(clamped);
    dom.clipboardLimitInput.value = String(clamped);
    postToHost({
      type: "set_clipboard_config",
      enabled: dom.clipboardEnabledToggle.checked,
      limit: clamped,
    });
  }

  function wireEvents() {
    // Sidebar tab selection + keyboard navigation
    dom.sidebarNav.addEventListener("click", (e) => {
      const pill = e.target.closest(".nav-pill");
      if (pill && pill.dataset.tab) {
        setActiveTab(pill.dataset.tab, true);
      }
    });

    dom.sidebarNav.addEventListener("keydown", (e) => {
      if (isImeActive(e)) return;
      if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
      const pills = Array.from(dom.sidebarNav.querySelectorAll(".nav-pill"));
      const idx = pills.findIndex((el) => el.dataset.tab === activeTab);
      if (idx === -1) return;
      e.preventDefault();
      const nextIdx = e.key === "ArrowDown"
        ? (idx + 1) % pills.length
        : (idx - 1 + pills.length) % pills.length;
      const nextPill = pills[nextIdx];
      setActiveTab(nextPill.dataset.tab, true);
      nextPill.focus();
    });

    window.addEventListener("hashchange", () => {
      applySettingsTarget(window.location.hash, false);
    });

    document.addEventListener("compositionstart", () => {
      isComposing = true;
    });
    document.addEventListener("compositionend", () => {
      isComposing = false;
    });

    // General
    dom.launchAtLoginToggle.addEventListener("change", () => {
      postToHost({ type: "set_launch_at_login", enabled: dom.launchAtLoginToggle.checked });
    });

    dom.hotkeyRecordBtn.addEventListener("click", () => {
      setHotkeyRecording(!recordingHotkey, true);
      if (recordingHotkey) {
        dom.hotkeyKeycaps.focus();
      }
    });

    dom.hotkeyKeycaps.addEventListener("click", () => {
      if (!recordingHotkey) {
        setHotkeyRecording(true, true);
      }
      dom.hotkeyKeycaps.focus();
    });

    dom.hotkeyResetBtn.addEventListener("click", () => {
      stopHotkeyRecording(false);
      postToHost({ type: "set_hotkey", modifiers: MOD_ALT, vk: 0x20 });
    });

    if (dom.hotkeyDoubleTapChips) {
      dom.hotkeyDoubleTapChips.addEventListener("click", (e) => {
        const btn = e.target.closest(".seg-btn");
        if (!btn) return;
        const spec = normalizeDoubleTapSpec(btn.dataset.doubleTap || "");
        stopHotkeyRecording(false);
        if (spec) {
          postToHost({
            type: "set_hotkey",
            modifiers: 0,
            vk: 0,
            double_tap: spec,
          });
        } else {
          const fallback = lastStandardHotkey || { modifiers: MOD_ALT, vk: 0x20 };
          postToHost({
            type: "set_hotkey",
            modifiers: fallback.modifiers,
            vk: fallback.vk,
          });
        }
      });
    }

    if (dom.clipboardHotkeyRecordBtn) {
      dom.clipboardHotkeyRecordBtn.addEventListener("click", () => {
        if (recordingClipboardHotkey) {
          stopClipboardHotkeyRecording(true);
        } else {
          setClipboardHotkeyRecording(true, true);
        }
        if (dom.clipboardHotkeyKeycaps && typeof dom.clipboardHotkeyKeycaps.focus === "function") {
          dom.clipboardHotkeyKeycaps.focus();
        }
      });
    }

    if (dom.clipboardHotkeyClearBtn) {
      dom.clipboardHotkeyClearBtn.addEventListener("click", () => {
        stopClipboardHotkeyRecording(true);
        postToHost({ type: "set_clipboard_hotkey", shortcut: null });
      });
    }

    if (dom.keybindingsResetAllBtn) {
      dom.keybindingsResetAllBtn.addEventListener("click", () => {
        stopPanelKeybindingRecording(true);
        postToHost({ type: "reset_all_keybindings" });
      });
    }

    if (dom.aboutOpenKeybindingsBtn) {
      dom.aboutOpenKeybindingsBtn.addEventListener("click", () => {
        applySettingsTarget("general-keybindings", true);
      });
    }

    window.addEventListener("blur", () => {
      stopHotkeyRecording(true);
      stopClipboardHotkeyRecording(true);
      stopPanelKeybindingRecording(true);
    });
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) {
        stopHotkeyRecording(true);
        stopClipboardHotkeyRecording(true);
        stopPanelKeybindingRecording(true);
      }
    });

    document.addEventListener("keydown", (e) => {
      if (recordingPanelActionId) {
        if (e.repeat) {
          e.preventDefault();
          e.stopPropagation();
          return;
        }
        const key = String(e.key || "");
        const code = String(e.code || "");
        if (
          MODIFIER_CODES.has(code) ||
          key === "Control" ||
          key === "Shift" ||
          key === "Alt" ||
          key === "AltGraph" ||
          key === "Meta" ||
          key === "OS"
        ) {
          return;
        }
        e.preventDefault();
        e.stopPropagation();
        if (code === "Escape" || key === "Escape") {
          stopPanelKeybindingRecording(true);
          return;
        }
        const targetAction = recordingPanelActionId;
        if (
          targetAction === "panel.toggle_floating_preview" &&
          (code === "Space" || key === " ") &&
          !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey
        ) {
          stopPanelKeybindingRecording(true);
          postToHost({
            type: "set_keybinding",
            action_id: targetAction,
            chord: null,
            conflict_mode: "reject",
          });
          return;
        }
        const spec = window.LumenKeybindings ? window.LumenKeybindings.eventToCanonicalSpec(e) : null;
        stopPanelKeybindingRecording(true);
        if (!spec) {
          showToast(
            tKey("keybindings.unsupported_shortcut_win"),
            true
          );
          return;
        }
        postToHost({
          type: "set_keybinding",
          action_id: targetAction,
          chord: spec,
          conflict_mode: "reject",
        });
        return;
      }
      if (recordingClipboardHotkey) {
        if (e.repeat) {
          e.preventDefault();
          e.stopPropagation();
          return;
        }
        const key = String(e.key || "");
        const code = String(e.code || "");
        if (
          MODIFIER_CODES.has(code) ||
          key === "Control" ||
          key === "Shift" ||
          key === "Alt" ||
          key === "AltGraph" ||
          key === "Meta" ||
          key === "OS"
        ) {
          return;
        }
        e.preventDefault();
        e.stopPropagation();
        if (code === "Escape" || key === "Escape") {
          stopClipboardHotkeyRecording(true);
          return;
        }
        let modifiers = 0;
        if (e.altKey) modifiers |= MOD_ALT;
        if (e.ctrlKey) modifiers |= MOD_CONTROL;
        if (e.shiftKey) modifiers |= MOD_SHIFT;
        if (e.metaKey) modifiers |= MOD_WIN;

        const vk = domEventToVk(e);
        if (!vk) {
          showToast(tKey("settings.unsupported_key_use_letters_digits_27a7aa"), true);
          return;
        }
        const isFunctionKey = vk >= 0x70 && vk <= 0x87;
        if (modifiers === 0 && !isFunctionKey) {
          showToast(
            tKey("keybindings.combine_fkey"),
            true
          );
          return;
        }
        const shortcut = formatHotkeyString(modifiers, vk);
        stopClipboardHotkeyRecording(false);
        postToHost({ type: "set_clipboard_hotkey", shortcut });
        return;
      }
      if (!recordingHotkey) return;
      if (e.repeat) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }

      const key = String(e.key || "");
      const code = String(e.code || "");
      const isLeftWin = code === "MetaLeft" || code === "OSLeft";
      const isRightWin = code === "MetaRight" || code === "OSRight";
      if (isLeftWin || isRightWin || key === "Meta" || key === "OS") {
        pendingDoubleTapMod = null;
        if (!e.ctrlKey && !e.altKey && !e.shiftKey) {
          pendingStandaloneWinVk = isRightWin ? VK_RWIN : VK_LWIN;
        } else {
          pendingStandaloneWinVk = null;
        }
        return;
      }
      if (
        MODIFIER_CODES.has(code) ||
        key === "Control" ||
        key === "Shift" ||
        key === "Alt" ||
        key === "AltGraph"
      ) {
        pendingStandaloneWinVk = null;
        const dtSpec = domEventToDoubleTapSpec(e);
        const otherModDown =
          (dtSpec !== "Double+Ctrl" && Boolean(e.ctrlKey)) ||
          (dtSpec !== "Double+Alt" && Boolean(e.altKey)) ||
          (dtSpec !== "Double+Shift" && Boolean(e.shiftKey)) ||
          Boolean(e.metaKey);
        if (dtSpec && !otherModDown) {
          if (dtSpec === "Double+Alt") {
            e.preventDefault();
          }
          const now = Date.now();
          if (
            pendingDoubleTapMod &&
            pendingDoubleTapMod.mod === dtSpec &&
            pendingDoubleTapMod.upAt > 0 &&
            now - pendingDoubleTapMod.upAt <= 400
          ) {
            pendingDoubleTapMod.tapCount = 2;
            pendingDoubleTapMod.downAt = now;
          } else {
            pendingDoubleTapMod = { mod: dtSpec, downAt: now, upAt: 0, tapCount: 1 };
          }
        } else {
          pendingDoubleTapMod = null;
        }
        return;
      }

      pendingStandaloneWinVk = null;
      pendingDoubleTapMod = null;
      e.preventDefault();
      e.stopPropagation();

      if (code === "Escape" || key === "Escape") {
        stopHotkeyRecording(true);
        return;
      }

      let modifiers = 0;
      if (e.altKey) modifiers |= MOD_ALT;
      if (e.ctrlKey) modifiers |= MOD_CONTROL;
      if (e.shiftKey) modifiers |= MOD_SHIFT;
      if (e.metaKey) modifiers |= MOD_WIN;

      const vk = domEventToVk(e);
      if (!vk) {
        showToast(tKey("settings.unsupported_key_use_letters_digits_27a7aa"), true);
        return;
      }
      const isFunctionKey = vk >= 0x70 && vk <= 0x87;
      if (modifiers === 0 && !isFunctionKey) {
        showToast(
          tKey("keybindings.combine_win_fkey"),
          true
        );
        return;
      }

      setHotkeyRecording(false, false);
      postToHost({ type: "set_hotkey", modifiers, vk });
    }, true);

    document.addEventListener("keyup", (e) => {
      if (!recordingHotkey) return;
      const code = String(e.code || "");
      const key = String(e.key || "");
      if (pendingDoubleTapMod) {
        const releasedDt = domEventToDoubleTapSpec(e);
        if (releasedDt && releasedDt === pendingDoubleTapMod.mod) {
          const now = Date.now();
          const holdMs = now - pendingDoubleTapMod.downAt;
          if (holdMs > 350) {
            pendingDoubleTapMod = null;
            return;
          }
          if (pendingDoubleTapMod.tapCount === 1) {
            pendingDoubleTapMod.upAt = now;
            return;
          }
          if (pendingDoubleTapMod.tapCount === 2) {
            e.preventDefault();
            e.stopPropagation();
            const dt = pendingDoubleTapMod.mod;
            pendingDoubleTapMod = null;
            setHotkeyRecording(false, false);
            postToHost({
              type: "set_hotkey",
              modifiers: 0,
              vk: 0,
              double_tap: dt,
            });
            return;
          }
        }
      }
      if (pendingStandaloneWinVk === null) return;
      const releasedVk =
        code === "MetaLeft" || code === "OSLeft"
          ? VK_LWIN
          : code === "MetaRight" || code === "OSRight"
            ? VK_RWIN
            : key === "Meta" || key === "OS"
              ? pendingStandaloneWinVk
              : null;
      if (releasedVk !== pendingStandaloneWinVk) return;
      e.preventDefault();
      e.stopPropagation();
      const vk = pendingStandaloneWinVk;
      setHotkeyRecording(false, false);
      postToHost({ type: "set_hotkey", modifiers: 0, vk });
    }, true);

    dom.themeSegmented.addEventListener("click", (e) => {
      const btn = e.target.closest(".seg-btn");
      if (!btn || !btn.dataset.theme) return;
      postToHost({ type: "set_theme_mode", mode: btn.dataset.theme });
    });

    dom.localeSelect.addEventListener("change", () => {
      postToHost({ type: "set_locale", locale: dom.localeSelect.value || null });
    });

    dom.fileActionSegmented.addEventListener("click", (e) => {
      const btn = e.target.closest(".seg-btn");
      if (!btn || !btn.dataset.fileAction) return;
      postToHost({ type: "set_default_file_action", action: btn.dataset.fileAction });
    });

    if (dom.explorerQuicklookToggle) {
      dom.explorerQuicklookToggle.addEventListener("change", () => {
        postToHost({
          type: "set_explorer_quicklook_enabled",
          enabled: dom.explorerQuicklookToggle.checked,
        });
      });
    }
    if (dom.showRecentFilesToggle) {
      dom.showRecentFilesToggle.addEventListener("change", () => {
        postToHost({
          type: "set_show_recent_files",
          enabled: dom.showRecentFilesToggle.checked,
        });
      });
    }
    if (dom.migrationImportBtn) {
      dom.migrationImportBtn.addEventListener("click", () => {
        postToHost({ type: "import_migration", path: null });
      });
    }
    if (dom.migrationImportBundleBtn) {
      dom.migrationImportBundleBtn.addEventListener("click", () => {
        postToHost({ type: "import_migration", path: null });
      });
    }
    if (dom.migrationExportBtn) {
      dom.migrationExportBtn.addEventListener("click", () => {
        postToHost({ type: "export_config_bundle", path: null });
      });
    }

    dom.selectionEnabledToggle.addEventListener("change", () => {
      postToHost({ type: "set_selection_enabled", enabled: dom.selectionEnabledToggle.checked });
    });

    dom.clipboardEnabledToggle.addEventListener("change", () => {
      commitClipboardLimit(dom.clipboardLimitInput.value);
    });

    if (dom.clipboardMigrationKeepBtn) {
      dom.clipboardMigrationKeepBtn.addEventListener("click", () => {
        postToHost({
          type: "resolve_clipboard_migration",
          keep_enabled: true,
          clear_history: false,
        });
      });
    }

    if (dom.clipboardMigrationClearBtn) {
      dom.clipboardMigrationClearBtn.addEventListener("click", () => {
        postToHost({
          type: "resolve_clipboard_migration",
          keep_enabled: false,
          clear_history: true,
        });
      });
    }

    if (dom.clipboardMigrationDismissBtn) {
      dom.clipboardMigrationDismissBtn.addEventListener("click", () => {
        postToHost({
          type: "resolve_clipboard_migration",
          keep_enabled: false,
          clear_history: false,
        });
      });
    }

    dom.clipboardLimitRange.addEventListener("input", () => {
      dom.clipboardLimitInput.value = dom.clipboardLimitRange.value;
      if (clipboardDebounceTimer) clearTimeout(clipboardDebounceTimer);
      clipboardDebounceTimer = setTimeout(() => {
        commitClipboardLimit(dom.clipboardLimitRange.value);
      }, 220);
    });

    dom.clipboardLimitInput.addEventListener("change", () => {
      commitClipboardLimit(dom.clipboardLimitInput.value);
    });

    if (dom.clipDeleteConfirm) {
      dom.clipDeleteConfirm.addEventListener("change", () => {
        pendingItemDeleteId = null;
        postToHost({
          type: "set_clip_delete_confirmation",
          enabled: dom.clipDeleteConfirm.checked,
        });
      });
    }
    if (dom.clipAge) dom.clipAge.addEventListener("change", refreshCleanupCount);
    if (dom.clipKind) dom.clipKind.addEventListener("change", refreshCleanupCount);

    dom.clipboardClearBtn.addEventListener("click", () => {
      confirmClearClipboard = true;
      renderGeneralTab();
    });

    dom.clipboardClearCancelBtn.addEventListener("click", () => {
      confirmClearClipboard = false;
      renderGeneralTab();
    });

    dom.clipboardClearConfirmBtn.addEventListener("click", () => {
      confirmClearClipboard = false;
      postToHost({ type: "clean_clips", ...cleanupFilter() });
      renderGeneralTab();
    });

    dom.bookmarksEnabledToggle.addEventListener("change", () => {
      postToHost({ type: "set_bookmarks_enabled", enabled: dom.bookmarksEnabledToggle.checked });
    });

    dom.currencyAutoToggle.addEventListener("change", () => {
      postToHost({ type: "set_currency_auto_refresh", enabled: dom.currencyAutoToggle.checked });
    });

    dom.currencyRefreshBtn.addEventListener("click", () => {
      postToHost({ type: "refresh_currency_rates" });
    });

    // Index
    if (dom.indexSemanticBadge) {
      dom.indexSemanticBadge.addEventListener("click", () => {
        switchTab("ai");
      });
    }

    dom.indexReindexBtn.addEventListener("click", () => {
      if (scopeDirty) {
        submitScopeApply();
      } else {
        postToHost({ type: "trigger_reindex" });
      }
    });

    if (dom.fileIndexingEnabledToggle) {
      dom.fileIndexingEnabledToggle.addEventListener("change", () => {
        const enabled = Boolean(dom.fileIndexingEnabledToggle.checked);
        snapshot.file_indexing_enabled = enabled;
        if (snapshot.index_status) {
          snapshot.index_status.file_indexing_enabled = enabled;
        }
        postToHost({ type: "set_file_indexing_enabled", enabled });
        renderIndexTab();
      });
    }

    if (dom.indexBatteryContinueBtn) {
      dom.indexBatteryContinueBtn.addEventListener("click", () => {
        postToHost({ type: "set_allow_heavy_on_battery", allow: true });
      });
    }

    if (dom.indexPauseResumeBtn) {
      dom.indexPauseResumeBtn.addEventListener("click", () => {
        const idx = snapshot.index_status || {};
        const isPaused = Boolean(
          idx.indexing_paused ||
          (idx.content_coverage && idx.content_coverage.paused) ||
          (idx.semantic_coverage && idx.semantic_coverage.paused)
        );
        postToHost({ type: "set_indexing_paused", paused: !isPaused });
      });
    }

    dom.scopeDocumentsToggle.addEventListener("change", () => {
      scopeDraft.documents = dom.scopeDocumentsToggle.checked;
      scopeDirty = true;
      renderIndexTab();
    });

    dom.scopeEnableImagesToggle.addEventListener("change", () => {
      scopeDraft.enable_images = dom.scopeEnableImagesToggle.checked;
      scopeDirty = true;
      renderIndexTab();
      scheduleContentScopePreview(false);
    });

    dom.scopeImageOcrToggle.addEventListener("change", () => {
      scopeDraft.image_ocr = dom.scopeImageOcrToggle.checked;
      scopeDirty = true;
      renderIndexTab();
    });

    if (dom.scopeEnableCodeToggle) {
      dom.scopeEnableCodeToggle.addEventListener("change", () => {
        scopeDraft.enable_code = dom.scopeEnableCodeToggle.checked;
        scopeDirty = true;
        renderIndexTab();
        scheduleContentScopePreview(false);
      });
    }

    if (dom.scopeFilterPdf) {
      dom.scopeFilterPdf.addEventListener("change", () => {
        scopeDraft.enable_pdf = dom.scopeFilterPdf.checked;
        scopeDirty = true;
        renderIndexTab();
        scheduleContentScopePreview(false);
      });
    }

    if (dom.scopeFilterDocx) {
      dom.scopeFilterDocx.addEventListener("change", () => {
        scopeDraft.enable_docx = dom.scopeFilterDocx.checked;
        scopeDirty = true;
        renderIndexTab();
        scheduleContentScopePreview(false);
      });
    }

    if (dom.scopeFilterText) {
      dom.scopeFilterText.addEventListener("change", () => {
        scopeDraft.enable_text = dom.scopeFilterText.checked;
        scopeDirty = true;
        renderIndexTab();
        scheduleContentScopePreview(false);
      });
    }

    if (dom.scopeFilterImages) {
      dom.scopeFilterImages.addEventListener("change", () => {
        scopeDraft.enable_images = dom.scopeFilterImages.checked;
        scopeDirty = true;
        renderIndexTab();
        scheduleContentScopePreview(false);
      });
    }

    if (dom.scopeAllowExt) {
      dom.scopeAllowExt.addEventListener("input", () => {
        scopeDraft.allow_extensions = parseExtensionList(dom.scopeAllowExt.value);
        scopeDirty = true;
        dom.scopeDirtyPill.hidden = false;
        dom.scopeRevertBtn.hidden = false;
        scheduleContentScopePreview(false);
      });
      dom.scopeAllowExt.addEventListener("blur", () => {
        dom.scopeAllowExt.value = (scopeDraft.allow_extensions || []).join(", ");
      });
    }

    if (dom.scopeDenyExt) {
      dom.scopeDenyExt.addEventListener("input", () => {
        scopeDraft.deny_extensions = parseExtensionList(dom.scopeDenyExt.value);
        scopeDirty = true;
        dom.scopeDirtyPill.hidden = false;
        dom.scopeRevertBtn.hidden = false;
        scheduleContentScopePreview(false);
      });
      dom.scopeDenyExt.addEventListener("blur", () => {
        dom.scopeDenyExt.value = (scopeDraft.deny_extensions || []).join(", ");
      });
    }

    if (dom.scopeDenyFolders) {
      dom.scopeDenyFolders.addEventListener("input", () => {
        scopeDraft.deny_folders = parseFolderNameList(dom.scopeDenyFolders.value);
        scopeDirty = true;
        dom.scopeDirtyPill.hidden = false;
        dom.scopeRevertBtn.hidden = false;
        scheduleContentScopePreview(false);
      });
      dom.scopeDenyFolders.addEventListener("blur", () => {
        dom.scopeDenyFolders.value = (scopeDraft.deny_folders || []).join(", ");
      });
    }

    if (dom.scopeFilenameDenyExt) {
      dom.scopeFilenameDenyExt.addEventListener("input", () => {
        scopeDraft.filename_deny_extensions = parseExtensionList(dom.scopeFilenameDenyExt.value);
        scopeDirty = true;
        dom.scopeDirtyPill.hidden = false;
        dom.scopeRevertBtn.hidden = false;
        renderIndexTab();
      });
      dom.scopeFilenameDenyExt.addEventListener("blur", () => {
        dom.scopeFilenameDenyExt.value = (scopeDraft.filename_deny_extensions || []).join(", ");
      });
    }

    if (dom.scopeFilenameDenyFolders) {
      dom.scopeFilenameDenyFolders.addEventListener("input", () => {
        scopeDraft.filename_deny_folders = parseFolderNameList(dom.scopeFilenameDenyFolders.value);
        scopeDirty = true;
        dom.scopeDirtyPill.hidden = false;
        dom.scopeRevertBtn.hidden = false;
        renderIndexTab();
      });
      dom.scopeFilenameDenyFolders.addEventListener("blur", () => {
        dom.scopeFilenameDenyFolders.value = (scopeDraft.filename_deny_folders || []).join(", ");
      });
    }

    if (dom.addScopeRootsBtn) {
      dom.addScopeRootsBtn.addEventListener("click", () => {
        postToHost({ type: "pick_folder_for", target: "scope_roots" });
      });
    }
    dom.addScopeContentBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "scope_content" });
    });
    dom.addScopeAllowBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "scope_allow" });
    });
    dom.addScopeDenyBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "scope_deny" });
    });

    dom.scopeRevertBtn.addEventListener("click", () => {
      scopeDraft = cloneScope(snapshot.index_scope);
      scopeDirty = false;
      scopeApplyPending = false;
      scopeApplySawIndexing = false;
      scopeSubmittedKey = "";
      renderIndexTab();
      requestContentScopePreview(true);
    });

    dom.scopeApplyBtn.addEventListener("click", () => {
      submitScopeApply();
    });

    if (dom.mftAccelerationToggle) {
      dom.mftAccelerationToggle.addEventListener("change", () => {
        const enabled = Boolean(dom.mftAccelerationToggle.checked);
        snapshot.mft_acceleration_enabled = enabled;
        postToHost({ type: "set_mft_acceleration", enabled });
      });
    }

    // AI
    dom.gemmaSemanticToggle.addEventListener("change", () => {
      postToHost({ type: "set_gemma_semantic_enabled", enabled: dom.gemmaSemanticToggle.checked });
    });

    if (dom.allowLanHttpToggle) {
      dom.allowLanHttpToggle.addEventListener("change", () => {
        const enabled = Boolean(dom.allowLanHttpToggle.checked);
        snapshot.allow_lan_http = enabled;
        postToHost({ type: "set_allow_lan_http", enabled });
      });
    }

    dom.gemmaIndexBtn.addEventListener("click", () => {
      postToHost({ type: "trigger_gemma_index" });
    });

    dom.gemmaDownloadBtn.addEventListener("click", () => {
      const g = snapshot.gemma_status || {};
      const downloading = Boolean(g.downloading);
      if (downloading) {
        postToHost({ type: "cancel_gemma_download" });
      } else if (dom.gemmaDownloadConfirm && dom.gemmaDownloadConfirmText) {
        pendingGemmaDeleteTarget = null;
        if (dom.gemmaDeleteConfirm) dom.gemmaDeleteConfirm.hidden = true;
        const effective = String(g.effective_mirror || "huggingface").toLowerCase();
        const sourceLabel = effective === "hf_mirror"
          ? (window.LumenI18n ? window.LumenI18n.tKey("gemma.source_hf_mirror") : tKey("gemma.source_hf_mirror"))
          : "Hugging Face";
        dom.gemmaDownloadConfirmText.textContent = window.LumenI18n
          ? window.LumenI18n.tKey("gemma.confirm_download_body", { size: "~898 MB", source: sourceLabel })
          : tKey("gemma.download_confirm_win", { source: sourceLabel });
        dom.gemmaDownloadConfirm.hidden = false;
      } else {
        postToHost({ type: "download_gemma_assets", include_projector: true });
      }
    });

    if (dom.gemmaDownloadConfirmBtn) {
      dom.gemmaDownloadConfirmBtn.addEventListener("click", () => {
        if (dom.gemmaDownloadConfirm) dom.gemmaDownloadConfirm.hidden = true;
        postToHost({ type: "download_gemma_assets", include_projector: true });
      });
    }

    if (dom.gemmaDownloadCancelConfirmBtn) {
      dom.gemmaDownloadCancelConfirmBtn.addEventListener("click", () => {
        if (dom.gemmaDownloadConfirm) dom.gemmaDownloadConfirm.hidden = true;
      });
    }

    if (dom.gemmaDeleteTextBtn) {
      dom.gemmaDeleteTextBtn.addEventListener("click", () => openGemmaDeleteConfirm("text"));
    }

    if (dom.gemmaDeleteImageBtn) {
      dom.gemmaDeleteImageBtn.addEventListener("click", () => openGemmaDeleteConfirm("image"));
    }

    if (dom.gemmaDeleteRuntimeBtn) {
      dom.gemmaDeleteRuntimeBtn.addEventListener("click", () => openGemmaDeleteConfirm("all"));
    }

    if (dom.gemmaDeleteConfirmBtn) {
      dom.gemmaDeleteConfirmBtn.addEventListener("click", () => {
        const target = pendingGemmaDeleteTarget;
        pendingGemmaDeleteTarget = null;
        if (dom.gemmaDeleteConfirm) dom.gemmaDeleteConfirm.hidden = true;
        if (target) {
          postToHost({ type: "delete_gemma_assets", target });
        }
      });
    }

    if (dom.gemmaDeleteCancelBtn) {
      dom.gemmaDeleteCancelBtn.addEventListener("click", () => {
        pendingGemmaDeleteTarget = null;
        if (dom.gemmaDeleteConfirm) dom.gemmaDeleteConfirm.hidden = true;
      });
    }

    dom.gemmaOpenDirBtn.addEventListener("click", () => {
      postToHost({ type: "open_gemma_dir" });
    });

    dom.gemmaRefreshBtn.addEventListener("click", () => {
      postToHost({ type: "refresh_gemma_status" });
    });

    if (dom.gemmaImportBtn) {
      dom.gemmaImportBtn.addEventListener("click", () => {
        postToHost({ type: "import_offline_gemma_file" });
      });
    }

    if (dom.gemmaMirrorSelect) {
      dom.gemmaMirrorSelect.addEventListener("change", () => {
        const val = dom.gemmaMirrorSelect.value;
        const mirror = val === "hf_mirror" ? "hf_mirror" : (val === "huggingface" ? "huggingface" : "auto");
        const backend = String(snapshot.embedding_backend || "gemma").toLowerCase() === "local_openai"
          ? "local_openai"
          : "gemma";
        postToHost({
          type: "set_embedding_config",
          backend,
          local_openai_url: String(snapshot.local_openai_url || ""),
          local_openai_model: String(snapshot.local_openai_model || ""),
          gemma_mirror: mirror,
        });
      });
    }

    if (dom.localOpenAiDisclosure) {
      const summary = dom.localOpenAiDisclosure.querySelector("summary");
      if (summary) {
        summary.addEventListener("click", () => {
          localOpenAiDisclosureTouched = true;
        });
      }
    }

    if (dom.localOpenAiSaveBtn) {
      dom.localOpenAiSaveBtn.addEventListener("click", () => {
        const backend = dom.embeddingBackendSelect && dom.embeddingBackendSelect.value === "local_openai"
          ? "local_openai"
          : "gemma";
        const url = dom.localOpenAiUrlInput ? dom.localOpenAiUrlInput.value.trim() : "";
        const model = dom.localOpenAiModelInput ? dom.localOpenAiModelInput.value.trim() : "";
        const rawMirrorVal = dom.gemmaMirrorSelect ? dom.gemmaMirrorSelect.value : "auto";
        const mirror = rawMirrorVal === "hf_mirror"
          ? "hf_mirror"
          : (rawMirrorVal === "huggingface" ? "huggingface" : "auto");
        if (backend === "local_openai") {
          if (!url || !model) {
            showToast(
              tKey("settings.enter_both_local_base_url_355ec6"),
              true
            );
            return;
          }
          const check = validateEndpointUrlClient(url, effectiveAllowLanHttp(), { allowHttps: false });
          if (!check.ok) {
            showToast(check.error, true);
            return;
          }
        }
        postToHost({
          type: "set_embedding_config",
          backend,
          local_openai_url: url,
          local_openai_model: model,
          gemma_mirror: mirror,
        });
      });
    }

    if (dom.localOpenAiTestBtn) {
      dom.localOpenAiTestBtn.addEventListener("click", () => {
        const url = dom.localOpenAiUrlInput ? dom.localOpenAiUrlInput.value.trim() : "";
        const model = dom.localOpenAiModelInput ? dom.localOpenAiModelInput.value.trim() : "";
        if (!url || !model) {
          showToast(
            tKey("settings.enter_local_base_url_and_4b9e44"),
            true
          );
          return;
        }
        const check = validateEndpointUrlClient(url, effectiveAllowLanHttp(), { allowHttps: false });
        if (!check.ok) {
          if (dom.localOpenAiStatus) {
            dom.localOpenAiStatus.hidden = false;
            dom.localOpenAiStatus.textContent = check.error;
          }
          showToast(check.error, true);
          return;
        }
        if (dom.localOpenAiStatus) {
          dom.localOpenAiStatus.hidden = false;
          dom.localOpenAiStatus.textContent = tKey("settings.testing_local_embedding_connection_eb05a5");
        }
        postToHost({
          type: "test_local_openai_embedding",
          url,
          model,
        });
      });
    }

    dom.aiDefaultTargetLang.addEventListener("change", () => {
      postToHost({ type: "set_translation_target_lang", lang: dom.aiDefaultTargetLang.value });
    });

    dom.aiNewProviderBtn.addEventListener("click", () => {
      loadProviderIntoForm(null);
      dom.aiNameInput.focus();
    });

    dom.aiCancelEditBtn.addEventListener("click", () => {
      loadProviderIntoForm(null);
    });

    dom.aiDiscoveredSelect.addEventListener("change", () => {
      if (dom.aiDiscoveredSelect.value) {
        dom.aiModelInput.value = dom.aiDiscoveredSelect.value;
      }
    });

    dom.aiFetchModelsBtn.addEventListener("click", () => {
      const baseUrl = dom.aiBaseurlInput.value.trim();
      if (!baseUrl) {
        showToast(tKey("settings.enter_an_api_base_url_91f2bd"), true);
        return;
      }
      const check = validateEndpointUrlClient(baseUrl, effectiveAllowLanHttp(), { allowHttps: true });
      if (!check.ok) {
        dom.aiModelsStatus.hidden = false;
        dom.aiModelsStatus.textContent = check.error;
        showToast(check.error, true);
        return;
      }
      const apiKey = dom.aiApikeyInput.value.trim();
      dom.aiModelsStatus.hidden = false;
      dom.aiModelsStatus.textContent = tKey("settings.fetching_available_models_bf2347");
      postToHost({
        type: "fetch_ai_models",
        base_url: baseUrl,
        api_key: apiKey || null,
      });
    });

    dom.aiTestBtn.addEventListener("click", () => {
      if (editingProviderId) {
        postToHost({ type: "test_ai_provider", id: editingProviderId });
      }
    });

    dom.aiProviderForm.addEventListener("submit", (e) => {
      e.preventDefault();
      const name = dom.aiNameInput.value.trim();
      const baseUrl = dom.aiBaseurlInput.value.trim();
      const model = dom.aiModelInput.value.trim();
      const apiKey = dom.aiApikeyInput.value.trim();
      if (!name || !baseUrl) {
        showToast(tKey("settings.name_and_base_url_are_217b01"), true);
        return;
      }
      const check = validateEndpointUrlClient(baseUrl, effectiveAllowLanHttp(), { allowHttps: true });
      if (!check.ok) {
        showToast(check.error, true);
        return;
      }
      postToHost({
        type: "save_ai_provider",
        id: editingProviderId,
        name,
        base_url: baseUrl,
        model,
        api_format: dom.aiApiFormatSelect ? dom.aiApiFormatSelect.value : "openai_chat",
        api_key: apiKey || null,
        clear_api_key: Boolean(editingProviderId && dom.aiClearKeyCheck.checked),
        set_active: dom.aiSetActiveCheck.checked,
      });
      loadProviderIntoForm(null);
    });

    // Quicklinks
    dom.aliasBrowseBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "alias" });
    });

    dom.aliasForm.addEventListener("submit", (e) => {
      e.preventDefault();
      const alias = dom.aliasNameInput.value.trim();
      const path = dom.aliasPathInput.value.trim();
      if (!alias || !path) {
        showToast(tKey("settings.alias_and_folder_path_are_ad8c3e"), true);
        return;
      }
      postToHost({ type: "set_folder_alias", alias, path });
      dom.aliasNameInput.value = "";
      dom.aliasPathInput.value = "";
    });

    dom.qsPickPinBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "quick_switch" });
    });

    if (dom.qlCancelBtn) {
      dom.qlCancelBtn.addEventListener("click", () => {
        resetQuicklinkForm();
      });
    }

    if (dom.customQuicklinkForm) {
      dom.customQuicklinkForm.addEventListener("submit", (e) => {
        e.preventDefault();
        const name = dom.qlNameInput ? dom.qlNameInput.value.trim() : "";
        const keyword = dom.qlKeywordInput ? dom.qlKeywordInput.value.trim() : "";
        const urlTemplate = dom.qlUrlInput ? dom.qlUrlInput.value.trim() : "";
        const pinned = Boolean(dom.qlPinCheck && dom.qlPinCheck.checked);
        if (!name || !keyword || !urlTemplate) {
          showToast(tKey("quicklinks.required_fields"), true);
          return;
        }
        postToHost({
          type: "save_custom_quicklink",
          id: editingQuicklinkId,
          name,
          keyword,
          url_template: urlTemplate,
          pinned,
        });
        resetQuicklinkForm();
      });
    }

    // Snippets
    document.querySelectorAll(".var-chip").forEach((chip) => {
      chip.addEventListener("click", () => {
        const token = chip.dataset.var || "";
        const ta = dom.snippetContentInput;
        const start = typeof ta.selectionStart === "number" ? ta.selectionStart : ta.value.length;
        const end = typeof ta.selectionEnd === "number" ? ta.selectionEnd : ta.value.length;
        ta.value = ta.value.slice(0, start) + token + ta.value.slice(end);
        ta.focus();
        ta.selectionStart = ta.selectionEnd = start + token.length;
        updateSnippetPreview();
      });
    });

    dom.snippetContentInput.addEventListener("input", updateSnippetPreview);

    dom.snippetCancelBtn.addEventListener("click", () => {
      resetSnippetForm();
    });

    dom.snippetForm.addEventListener("submit", (e) => {
      e.preventDefault();
      const alias = dom.snippetAliasInput.value.trim();
      const title = dom.snippetTitleInput.value.trim();
      const content = dom.snippetContentInput.value;
      if (!alias || !content.trim()) {
        showToast(tKey("settings.alias_and_snippet_content_are_0a8983"), true);
        return;
      }
      postToHost({
        type: "save_snippet",
        id: editingSnippetId,
        title,
        alias,
        content,
        pinned_to_home: dom.snippetPinCheck.checked,
      });
      resetSnippetForm();
    });

    // Scripts
    dom.scriptsEnabledToggle.addEventListener("change", () => {
      postToHost({
        type: "set_scripts_config",
        enabled: dom.scriptsEnabledToggle.checked,
        folder: snapshot.scripts_folder || null,
      });
    });

    dom.scriptsBrowseBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "scripts" });
    });

    dom.scriptsRefreshBtn.addEventListener("click", () => {
      postToHost({ type: "refresh_scripts" });
    });

    // Status & About
    dom.autoCheckUpdatesToggle.addEventListener("change", () => {
      postToHost({
        type: "set_auto_check_updates",
        enabled: dom.autoCheckUpdatesToggle.checked,
      });
    });

    if (dom.updateChannelSelect) {
      dom.updateChannelSelect.addEventListener("change", () => {
        postToHost({
          type: "set_update_channel",
          channel: dom.updateChannelSelect.value,
        });
      });
    }

    dom.updateCheckBtn.addEventListener("click", () => {
      postToHost({ type: "check_for_updates" });
    });

    dom.updateDownloadBtn.addEventListener("click", () => {
      postToHost({ type: "download_verified_update" });
    });

    dom.updateInstallBtn.addEventListener("click", () => {
      postToHost({ type: "launch_verified_update" });
    });

    dom.updateReleasesBtn.addEventListener("click", () => {
      postToHost({ type: "open_releases_page" });
    });

    if (dom.updateCopyErrorBtn) {
      dom.updateCopyErrorBtn.addEventListener("click", () => {
        const errText = String(
          (snapshot.update_status && snapshot.update_status.error) ||
            (dom.updateErrorBanner && dom.updateErrorBanner.textContent) ||
            ""
        ).trim();
        if (!errText) return;
        if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {
          postToHost({ type: "copy_text", text: errText });
        } else if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
          navigator.clipboard
            .writeText(errText)
            .then(() => showToast(tKey("window.copied_to_clipboard_0e7383"), false))
            .catch(() => showToast(tKey("common.copy_failed"), true));
        }
      });
    }

    dom.aboutReindexBtn.addEventListener("click", () => {
      postToHost({ type: "trigger_reindex" });
    });

    if (dom.aboutRestartWatcherBtn) {
      dom.aboutRestartWatcherBtn.addEventListener("click", () => {
        postToHost({ type: "restart_watcher" });
      });
    }

    dom.diagnosisPickBtn.addEventListener("click", () => {
      postToHost({ type: "pick_file_for_diagnosis" });
    });

    if (dom.diagnosticsExportBtn) {
      dom.diagnosticsExportBtn.addEventListener("click", () => {
        postToHost({ type: "export_diagnostics_report", path: null });
      });
    }

    dom.openDataDirBtn.addEventListener("click", () => {
      postToHost({ type: "open_data_dir" });
    });
  }

  if (window.chrome && window.chrome.webview && typeof window.chrome.webview.addEventListener === "function") {
    window.chrome.webview.addEventListener("message", (event) => {
      handleHostMessage(event.data);
    });
  } else {
    window.addEventListener("message", (event) => {
      handleHostMessage(event.data);
    });
  }

  if (window.__LUMEN_TEST__) {
    window.__LUMEN_TEST__.settings = {
      dom,
      getSnapshot: () => snapshot,
      getActiveTab: () => activeTab,
      handleHostMessage,
      setActiveTab,
      applySettingsTarget,
      renderAll,
      validateEndpointUrlClient,
      validateIndexScopeDraft,
      getScopeState: () => ({
        scopeDirty,
        scopeApplyPending,
        scopeDraft: cloneScope(scopeDraft),
      }),
    };
  }

  document.addEventListener("DOMContentLoaded", () => {
    wireEvents();
    if (window.LumenSettingsAssist && typeof window.LumenSettingsAssist.init === "function") {
      window.LumenSettingsAssist.init({
        getLocaleIsZh: () => isZh(),
        onNavigate: (tab) => setActiveTab(tab, true),
        isRecordingShortcut: () =>
          Boolean(recordingHotkey || recordingClipboardHotkey || recordingPanelActionId),
      });
    }
    applySettingsTarget(window.location.hash, false);
    renderAll();
    postToHost({ type: "request_settings_snapshot" });
  });
})();
