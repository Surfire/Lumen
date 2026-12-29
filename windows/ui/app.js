(() => {
  "use strict";

  const PREVIEW_ORIGIN = "https://lumen-local.invalid";
  const INITIAL_RENDER_LIMIT = 80;
  const DEFAULT_PANEL_LAYOUT = {
    density: "standard",
    custom_width: null,
    default_width: 680,
    preview_width: 860,
    clipboard_width: 760,
    clipboard_body_height: 340,
    clipboard_preview_pane_width: 360,
    header_height: 56,
    footer_height: 28,
    row_height: 44,
    preview_row_height: 60,
    clipboard_row_height: 44,
    clipboard_image_row_height: 48,
    section_header_height: 26,
    max_visible_rows: 8,
  };
  const VIRTUAL_OVERSCAN = 6;

  const dom = {
    root: document.documentElement,
    quickSwitchBanner: document.getElementById("quick-switch-banner"),
    quickSwitchTitle: document.getElementById("quick-switch-title"),
    quickSwitchKind: document.getElementById("quick-switch-kind"),
    quickSwitchPills: document.getElementById("quick-switch-pills"),
    quickSwitchDismiss: document.getElementById("quick-switch-dismiss"),
    launcherShell: document.getElementById("launcher-shell"),
    searchHeader: document.getElementById("search-header"),
    scopeChips: document.getElementById("scope-chips"),
    searchInput: document.getElementById("search-input"),
    hotkeyConflictBadge: document.getElementById("hotkey-conflict-badge"),
    hotkeyConflictText: document.getElementById("hotkey-conflict-text"),
    clearQueryBtn: document.getElementById("clear-query-btn"),
    headerPreviewBtn: document.getElementById("header-preview-btn"),
    headerPreviewLabel: document.getElementById("header-preview-label"),
    headerActionsBtn: document.getElementById("header-actions-btn"),
    headerActionsLabel: document.getElementById("header-actions-label"),
    clipboardMigrationBanner: document.getElementById("clipboard-migration-banner"),
    clipboardMigrationText: document.getElementById("clipboard-migration-text"),
    clipboardMigrationKeepBtn: document.getElementById("clipboard-migration-keep-btn"),
    clipboardMigrationClearBtn: document.getElementById("clipboard-migration-clear-btn"),
    clipboardMigrationDismissBtn: document.getElementById("clipboard-migration-dismiss-btn"),
    faytUnindexedBanner: document.getElementById("fayt-unindexed-banner"),
    faytUnindexedText: document.getElementById("fayt-unindexed-text"),
    faytAddIndexBtn: document.getElementById("fayt-add-index-btn"),
    contextStrip: document.getElementById("context-strip"),
    contextBadge: document.getElementById("context-badge"),
    contextApp: document.getElementById("context-app"),
    contextPreview: document.getElementById("context-preview"),
    contextTrBtn: document.getElementById("context-tr-btn"),
    contextQaBtn: document.getElementById("context-qa-btn"),
    contextClearBtn: document.getElementById("context-clear-btn"),
    contextQuickActions: document.getElementById("context-quick-actions"),
    multiSelectBar: document.getElementById("multi-select-bar"),
    multiSelectCount: document.getElementById("multi-select-count"),
    multiSelectHint: document.getElementById("multi-select-hint"),
    multiSelectAskBtn: document.getElementById("multi-select-ask-btn"),
    multiSelectClearBtn: document.getElementById("multi-select-clear-btn"),
    clipboardFilterBar: document.getElementById("clipboard-filter-bar"),
    clipboardFilterPills: document.getElementById("clipboard-filter-pills"),
    clipboardFilterHintLabel: document.getElementById("clipboard-filter-hint-label"),
    clipboardIndexingStatus: document.getElementById("clipboard-indexing-status"),
    clipboardSortBtn: document.getElementById("clipboard-sort-btn"),
    clipboardSortLabel: document.getElementById("clipboard-sort-label"),
    clipboardMultiBar: document.getElementById("clipboard-multi-bar"),
    clipboardMultiCount: document.getElementById("clipboard-multi-count"),
    clipboardMergeSep: document.getElementById("clipboard-merge-sep"),
    clipboardMergeBtn: document.getElementById("clipboard-merge-btn"),
    clipboardDeleteManyBtn: document.getElementById("clipboard-delete-many-btn"),
    clipboardMultiDoneBtn: document.getElementById("clipboard-multi-done-btn"),
    onboardingCard: document.getElementById("onboarding-card"),
    onboardingStepBadge: document.getElementById("onboarding-step-badge"),
    onboardingTitle: document.getElementById("onboarding-title"),
    onboardingSubtitle: document.getElementById("onboarding-subtitle"),
    onboardingBody: document.getElementById("onboarding-body"),
    onboardingDots: document.getElementById("onboarding-dots"),
    onboardingSkipBtn: document.getElementById("onboarding-skip-btn"),
    onboardingBackBtn: document.getElementById("onboarding-back-btn"),
    onboardingNextBtn: document.getElementById("onboarding-next-btn"),
    pinnedSnippets: document.getElementById("pinned-snippets"),
    pinnedSnippetsLabel: document.getElementById("pinned-snippets-label"),
    pinnedSnippetsList: document.getElementById("pinned-snippets-list"),
    filterHintsStrip: document.getElementById("filter-hints-strip"),
    filterHintsLabel: document.getElementById("filter-hints-label"),
    filterHintsList: document.getElementById("filter-hints-list"),
    mainBody: document.getElementById("main-body"),
    resultsPane: document.getElementById("results-pane"),
    resultsList: document.getElementById("results-list"),
    emptyState: document.getElementById("empty-state"),
    emptyStateTitle: document.getElementById("empty-state-title"),
    emptyStateHint: document.getElementById("empty-state-hint"),
    aiStreamCard: document.getElementById("ai-stream-card"),
    aiModeBadge: document.getElementById("ai-mode-badge"),
    aiProviderBadge: document.getElementById("ai-provider-badge"),
    aiStatusPill: document.getElementById("ai-status-pill"),
    aiTargetLang: document.getElementById("ai-target-lang"),
    aiCancelBtn: document.getElementById("ai-cancel-btn"),
    aiRetryBtn: document.getElementById("ai-retry-btn"),
    aiReplaceBtn: document.getElementById("ai-replace-btn"),
    aiOpenWindowBtn: document.getElementById("ai-open-window-btn"),
    aiCopyBtn: document.getElementById("ai-copy-btn"),
    aiCloseBtn: document.getElementById("ai-close-btn"),
    aiSourceLine: document.getElementById("ai-source-line"),
    aiErrorBanner: document.getElementById("ai-error-banner"),
    aiOutputText: document.getElementById("ai-output-text"),
    aiCitationsBar: document.getElementById("ai-citations-bar"),
    aiCitationsHeader: document.getElementById("ai-citations-header"),
    aiCitationsList: document.getElementById("ai-citations-list"),
    scriptArgCard: document.getElementById("script-arg-card"),
    scriptArgBadge: document.getElementById("script-arg-badge"),
    scriptArgTitle: document.getElementById("script-arg-title"),
    scriptArgAlias: document.getElementById("script-arg-alias"),
    scriptArgCloseBtn: document.getElementById("script-arg-close-btn"),
    scriptArgInput: document.getElementById("script-arg-input"),
    scriptArgHint: document.getElementById("script-arg-hint"),
    scriptArgCancelBtn: document.getElementById("script-arg-cancel-btn"),
    scriptArgSubmitBtn: document.getElementById("script-arg-submit-btn"),
    scriptOutputCard: document.getElementById("script-output-card"),
    scriptTitle: document.getElementById("script-title"),
    scriptExitBadge: document.getElementById("script-exit-badge"),
    scriptTruncatedBadge: document.getElementById("script-truncated-badge"),
    scriptCopyBtn: document.getElementById("script-copy-btn"),
    scriptCloseBtn: document.getElementById("script-close-btn"),
    scriptMonoScroll: document.querySelector("#script-output-card .panel-mono-scroll"),
    scriptStdout: document.getElementById("script-stdout"),
    scriptStderr: document.getElementById("script-stderr"),
    scriptEmptyNote: document.getElementById("script-empty-note"),
    clipboardDetailPane: document.getElementById("clipboard-detail-pane"),
    quickTourReturnBar: document.getElementById("quick-tour-return-bar"),
    quickTourReturnLabel: document.getElementById("quick-tour-return-label"),
    quickTourReturnBtn: document.getElementById("quick-tour-return-btn"),
    quickTourReturnDismissBtn: document.getElementById("quick-tour-return-dismiss-btn"),
    browserTabDetailPane: document.getElementById("browser-tab-detail-pane"),
    browserTabDetailBrowser: document.getElementById("browser-tab-detail-browser"),
    browserTabDetailActive: document.getElementById("browser-tab-detail-active"),
    browserTabDetailMeta: document.getElementById("browser-tab-detail-meta"),
    browserTabDetailTitle: document.getElementById("browser-tab-detail-title"),
    browserTabDetailUrlCard: document.getElementById("browser-tab-detail-url-card"),
    browserTabDetailDomain: document.getElementById("browser-tab-detail-domain"),
    browserTabDetailUrl: document.getElementById("browser-tab-detail-url"),
    browserTabActivateBtn: document.getElementById("browser-tab-activate-btn"),
    browserTabCopyUrlBtn: document.getElementById("browser-tab-copy-url-btn"),
    browserTabCopyMdBtn: document.getElementById("browser-tab-copy-md-btn"),
    browserTabCloseBtn: document.getElementById("browser-tab-close-btn"),
    clipboardDetailSourceIcon: document.getElementById("clipboard-detail-source-icon"),
    clipboardDetailSource: document.getElementById("clipboard-detail-source"),
    clipboardDetailPinned: document.getElementById("clipboard-detail-pinned"),
    clipboardDetailExpiring: document.getElementById("clipboard-detail-expiring"),
    clipboardDetailAlias: document.getElementById("clipboard-detail-alias"),
    clipboardDetailTime: document.getElementById("clipboard-detail-time"),
    clipboardDetailBody: document.getElementById("clipboard-detail-body"),
    clipboardDetailMatchExcerpt: document.getElementById("clipboard-detail-match-excerpt"),
    clipboardDetailText: document.getElementById("clipboard-detail-text"),
    clipboardEditWrap: document.getElementById("clipboard-edit-wrap"),
    clipboardEditTextarea: document.getElementById("clipboard-edit-textarea"),
    clipboardEditHint: document.getElementById("clipboard-edit-hint"),
    clipboardEditCancelBtn: document.getElementById("clipboard-edit-cancel-btn"),
    clipboardEditSaveBtn: document.getElementById("clipboard-edit-save-btn"),
    clipboardDetailImageWrap: document.getElementById("clipboard-detail-image-wrap"),
    clipboardDetailImage: document.getElementById("clipboard-detail-image"),
    clipboardDetailOcrBlock: document.getElementById("clipboard-detail-ocr-block"),
    clipboardDetailOcrTitle: document.getElementById("clipboard-detail-ocr-title"),
    clipboardDetailOcrCopyBtn: document.getElementById("clipboard-detail-ocr-copy-btn"),
    clipboardDetailOcrText: document.getElementById("clipboard-detail-ocr-text"),
    clipboardDetailFiles: document.getElementById("clipboard-detail-files"),
    clipboardDetailActions: document.getElementById("clipboard-detail-actions"),
    clipboardCopyBtn: document.getElementById("clipboard-copy-btn"),
    clipboardOcrBtn: document.getElementById("clipboard-ocr-btn"),
    clipboardEditBtn: document.getElementById("clipboard-edit-btn"),
    clipboardSelectModeBtn: document.getElementById("clipboard-select-mode-btn"),
    clipboardPreviewBtn: document.getElementById("clipboard-preview-btn"),
    clipboardSaveSnippetBtn: document.getElementById("clipboard-save-snippet-btn"),
    clipboardPinBtn: document.getElementById("clipboard-pin-btn"),
    clipboardDeleteBtn: document.getElementById("clipboard-delete-btn"),
    clipboardFooterDeleteBtn: document.getElementById("clipboard-footer-delete-btn"),
    clipboardClearUnpinnedBtn: document.getElementById("clipboard-clear-unpinned-btn"),
    deleteDialog: document.getElementById("clip-delete-dialog"),
    deleteTitle: document.getElementById("clip-delete-title"),
    deleteSkip: document.getElementById("clip-delete-skip"),
    deleteLabel: document.getElementById("clip-delete-label"),
    deleteAccept: document.getElementById("clip-delete-accept"),
    deleteCancel: document.getElementById("clip-delete-cancel"),
    previewPane: document.getElementById("preview-pane"),
    previewFormatBadge: document.getElementById("preview-format-badge"),
    previewTitle: document.getElementById("preview-title"),
    previewMatchBadge: document.getElementById("preview-match-badge"),
    previewPopoutBtn: document.getElementById("preview-popout-btn"),
    previewPopoutLabel: document.getElementById("preview-popout-label"),
    previewCloseBtn: document.getElementById("preview-close-btn"),
    previewSheets: document.getElementById("preview-sheets"),
    previewPages: document.getElementById("preview-pages"),
    previewPagePrev: document.getElementById("preview-page-prev"),
    previewPageIndicator: document.getElementById("preview-page-indicator"),
    previewPageNext: document.getElementById("preview-page-next"),
    previewLoading: document.getElementById("preview-loading"),
    previewLoadingText: document.getElementById("preview-loading-text"),
    previewLoadingPath: document.getElementById("preview-loading-path"),
    previewFrame: document.getElementById("preview-frame"),
    previewPlaceholder: document.getElementById("preview-placeholder"),
    previewPlaceholderBadge: document.getElementById("preview-placeholder-badge"),
    previewPlaceholderName: document.getElementById("preview-placeholder-name"),
    previewPlaceholderProvider: document.getElementById("preview-placeholder-provider"),
    previewPlaceholderPath: document.getElementById("preview-placeholder-path"),
    previewPlaceholderNote: document.getElementById("preview-placeholder-note"),
    previewHydrateBtn: document.getElementById("preview-hydrate-btn"),
    previewPlaceholderHint: document.getElementById("preview-placeholder-hint"),
    previewDownloading: document.getElementById("preview-downloading"),
    previewDownloadingProvider: document.getElementById("preview-downloading-provider"),
    previewDownloadingName: document.getElementById("preview-downloading-name"),
    previewDownloadingProgress: document.getElementById("preview-downloading-progress"),
    previewDownloadingPct: document.getElementById("preview-downloading-pct"),
    previewDownloadingPath: document.getElementById("preview-downloading-path"),
    previewCancelDownloadBtn: document.getElementById("preview-cancel-download-btn"),
    previewUnavailable: document.getElementById("preview-unavailable"),
    previewUnavailableTitle: document.getElementById("preview-unavailable-title"),
    previewUnavailableReason: document.getElementById("preview-unavailable-reason"),
    previewUnavailablePath: document.getElementById("preview-unavailable-path"),
    contextOverlay: document.getElementById("context-overlay"),
    contextList: document.getElementById("context-list"),
    toast: document.getElementById("toast"),
    statusDot: document.getElementById("status-dot"),
    statusText: document.getElementById("status-text"),
    footerLegend: document.getElementById("footer-legend"),
    fileSortControl: document.getElementById("file-sort-control"),
    fileSortBtn: document.getElementById("file-sort-btn"),
    fileSortLabel: document.getElementById("file-sort-label"),
    fileSortMenu: document.getElementById("file-sort-menu"),
    openSettingsBtn: document.getElementById("open-settings-btn"),
  };

  const keybindings = window.LumenKeybindings
    ? window.LumenKeybindings.createRegistry()
    : null;

  function kbLabel(actionId, fallback) {
    if (!keybindings) return fallback;
    return keybindings.label(actionId);
  }

  function kbMatch(e) {
    return keybindings ? keybindings.matchEvent(e) : null;
  }

  const state = {
    query: "",
    scopeStack: [],
    results: [],
    selectedIndex: 0,
    panelMode: "search",
    overlay: { type: "none" },
    fileDialogBanner: null,
    quickSwitchFolders: [],
    hotkeyStatus: { active: true, shortcut: "Alt+Space", conflict: null },
    defaultFileAction: "open",
    darkMode: null,
    themeMode: "system",
    backdropActive: false,
    locale: navigator.language || "zh-CN",
    indexStatus: { ready: true, indexing: false, total_items: 0, message: null },
    capturedContext: null,
    pinnedSnippets: [],
    clipboardItems: [],
    fileSort: "relevance",
    fileSortMenuOpen: false,
    clipboardFilter: "all",
    clipboardExplicitFilter: null,
    clipboardSort: "relevance",
    clipboardExplicitSort: null,
    clipboardRecentApps: [],
    clipboardIndexingStatus: null,
    clipboardMigrationPending: false,
    skipClipDeleteConfirmation: false,
    directClipboard: false,
    clipboardEditingId: null,
    clipboardMultiSelect: false,
    clipboardSelectedIds: [],
    clipAnchor: null,
    clipboardMergeSeparator: "\n",
    inlinePreview: { type: "hidden" },
    inlinePdfContinuousReady: false,
    currentPlaceholderPath: "",
    aiStream: null,
    scriptOutput: null,
    scriptArgPrompt: null,
    contextMenuOpen: false,
    contextItems: [],
    contextSelectedIndex: 0,
    localQuickSwitchIndex: 0,
    navigatedSelection: false,
    resultsGen: 0,
    selectedRowId: null,
    showOnboarding: false,
    quickTourOnly: false,
    quickTourReturnStep: null,
    onboardingStep: 0,
    onboardingDocs: true,
    onboardingDesktop: true,
    onboardingAiPreset: "later",
    selectedFilePaths: [],
    multiSelectAnchorIndex: -1,
    searchDiagnostic: null,
    hasMoreImages: false,
    loadingMoreImages: false,
    panelLayout: Object.assign({}, DEFAULT_PANEL_LAYOUT),
    faytUnindexedFolder: null,
  };

  function getVirtualRowHeight(row) {
    const layout = state.panelLayout || DEFAULT_PANEL_LAYOUT;
    if (row && row.kind === "clipboard_item") {
      return Number(layout.clipboard_row_height) || DEFAULT_PANEL_LAYOUT.clipboard_row_height;
    }
    return Number(layout.row_height) || DEFAULT_PANEL_LAYOUT.row_height;
  }

  function getVirtualPreviewRowHeight() {
    const layout = state.panelLayout || DEFAULT_PANEL_LAYOUT;
    return Number(layout.preview_row_height) || DEFAULT_PANEL_LAYOUT.preview_row_height;
  }

  function getVirtualClipboardImgHeight() {
    const layout = state.panelLayout || DEFAULT_PANEL_LAYOUT;
    return (
      Number(layout.clipboard_image_row_height) ||
      DEFAULT_PANEL_LAYOUT.clipboard_image_row_height
    );
  }

  function getVirtualSectionHeaderHeight() {
    const layout = state.panelLayout || DEFAULT_PANEL_LAYOUT;
    return Number(layout.section_header_height) || DEFAULT_PANEL_LAYOUT.section_header_height;
  }

  function applyPanelLayout(layout) {
    const prev = state.panelLayout || DEFAULT_PANEL_LAYOUT;
    const next = Object.assign({}, DEFAULT_PANEL_LAYOUT, layout || {});
    const changed =
      prev.density !== next.density ||
      prev.row_height !== next.row_height ||
      prev.preview_row_height !== next.preview_row_height ||
      prev.clipboard_row_height !== next.clipboard_row_height ||
      prev.clipboard_image_row_height !== next.clipboard_image_row_height ||
      prev.header_height !== next.header_height ||
      prev.footer_height !== next.footer_height ||
      prev.clipboard_width !== next.clipboard_width ||
      prev.clipboard_preview_pane_width !== next.clipboard_preview_pane_width ||
      prev.section_header_height !== next.section_header_height;
    state.panelLayout = next;
    if (document.body) {
      document.body.dataset.density = next.density || "standard";
    }
    if (dom.root && dom.root.style && typeof dom.root.style.setProperty === "function") {
      const cbListMaxW = Math.max(
        220,
        (Number(next.clipboard_width) || 760) -
          (Number(next.clipboard_preview_pane_width) || 360)
      );
      dom.root.style.setProperty("--lumen-header-h", `${next.header_height}px`);
      dom.root.style.setProperty("--lumen-footer-h", `${next.footer_height}px`);
      dom.root.style.setProperty("--lumen-row-h", `${next.row_height}px`);
      dom.root.style.setProperty("--lumen-preview-row-h", `${next.preview_row_height}px`);
      dom.root.style.setProperty("--lumen-cb-row-h", `${next.clipboard_row_height}px`);
      dom.root.style.setProperty("--lumen-cb-img-row-h", `${next.clipboard_image_row_height}px`);
      dom.root.style.setProperty("--lumen-cb-list-max-w", `${cbListMaxW}px`);
      dom.root.style.setProperty("--lumen-section-h", `${next.section_header_height}px`);
    }
    if (changed) {
      virtualOffsets = [0];
      virtualWindowStart = -1;
      virtualWindowEnd = -1;
    }
  }

  function renderFaytUnindexedBanner() {
    if (!dom.faytUnindexedBanner) return;
    const folder = state.faytUnindexedFolder;
    dom.faytUnindexedBanner.hidden = !folder;
    if (!folder) return;
    if (dom.faytUnindexedText) {
      dom.faytUnindexedText.textContent = t(
        "当前目录未建立索引，已启用临时扫描",
        "Folder not indexed — using quick scan"
      );
      dom.faytUnindexedText.title = folder;
    }
    if (dom.faytAddIndexBtn) {
      dom.faytAddIndexBtn.textContent = t("将该目录加入索引", "Add Folder to Index");
    }
  }

  let isComposing = false;
  let lastSentQuery = "";
  let clientQueryGen = 0;
  let lastAckedQueryGen = 0;
  let toastTimer = null;
  let currentIframeUrl = "";
  let iframePendingRevealUrl = "";
  let iframeRevealTimer = null;
  let virtualOffsets = [0];
  let virtualWindowStart = -1;
  let virtualWindowEnd = -1;
  let virtualScrollRaf = null;
  let preserveNextResultsScroll = false;
  let pendingHeaderDrag = null;
  let pendingRowDrag = null;
  let suppressRowClickUntil = 0;

  const hotPathSigs = {
    scopeChips: null,
    headerControls: null,
    contextQuickActions: null,
    multiSelectBar: null,
    clipboardMultiBar: null,
    pinnedSnippets: null,
    filterHints: null,
    onboardingCard: null,
    clipboardDetailPane: null,
    aiStreamCard: null,
    scriptArgPromptCard: null,
    scriptOutputCard: null,
    inlinePreview: null,
    footer: null,
  };
  let lastResultsModeSig = "";
  let lastRowsRenderSig = "";

  const hotPathRenderCounts = {
    scopeChips: 0,
    headerControls: 0,
    contextQuickActions: 0,
    multiSelectBar: 0,
    clipboardMultiBar: 0,
    pinnedSnippets: 0,
    filterHints: 0,
    onboardingCard: 0,
    results: 0,
    resultsVirtualRebuild: 0,
    clipboardDetailPane: 0,
    aiStreamCard: 0,
    scriptArgPromptCard: 0,
    scriptOutputCard: 0,
    inlinePreview: 0,
    footer: 0,
    skipped: 0,
  };

  function resetHotPathSignatures() {
    for (const k of Object.keys(hotPathSigs)) {
      hotPathSigs[k] = null;
    }
    lastResultsModeSig = "";
    lastRowsRenderSig = "";
  }

  function resetHotPathRenderCounts() {
    for (const k of Object.keys(hotPathRenderCounts)) {
      hotPathRenderCounts[k] = 0;
    }
  }

  function getHotPathRenderCounts() {
    return Object.assign({}, hotPathRenderCounts);
  }

  function trackRender(key, computeSig, impl) {
    hotPathRenderCounts[key] += 1;
    try {
      impl();
    } finally {
      hotPathSigs[key] = computeSig();
    }
  }

  function renderIfDirty(key, computeSig, renderFn) {
    const sig = computeSig();
    if (sig === hotPathSigs[key]) {
      hotPathRenderCounts.skipped += 1;
      return false;
    }
    renderFn();
    return true;
  }

  function clearIframeRevealTimer() {
    if (iframeRevealTimer) {
      clearTimeout(iframeRevealTimer);
      iframeRevealTimer = null;
    }
  }

  function revealReadyIframe(url) {
    if (!url || url !== currentIframeUrl) return;
    clearIframeRevealTimer();
    iframePendingRevealUrl = "";
    if (state.inlinePreview && state.inlinePreview.type === "ready" && state.inlinePreview.url === url) {
      dom.previewLoading.classList.remove("is-overlay");
      dom.previewLoading.hidden = true;
      dom.previewFrame.hidden = false;
    }
  }

  if (dom.previewFrame) {
    dom.previewFrame.addEventListener("load", () => {
      if (iframePendingRevealUrl && currentIframeUrl === iframePendingRevealUrl) {
        revealReadyIframe(iframePendingRevealUrl);
      }
    });
    dom.previewFrame.addEventListener("error", () => {
      if (iframePendingRevealUrl && currentIframeUrl === iframePendingRevealUrl) {
        revealReadyIframe(iframePendingRevealUrl);
      }
    });
  }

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

  function normalizeTargetLang(raw) {
    const key = String(raw || "").trim().toLowerCase();
    return TARGET_LANG_ALIASES[key] || "simplified_chinese";
  }

  function hasWebViewBridge() {
    return Boolean(
      window.chrome &&
      window.chrome.webview &&
      typeof window.chrome.webview.postMessage === "function"
    );
  }

  function postToHost(msg) {
    if (msg.type === "run_context_action" && msg.action_id === "clipboard_delete") {
      postToHost({ type: "toggle_context_menu" });
      requestClipDeletion();
      return;
    }
    if (hasWebViewBridge()) {
      window.chrome.webview.postMessage(msg);
    }
  }

  function isZh() {
    if (window.LumenI18n) {
      return window.LumenI18n.resolveLocale(state.locale) === "zh-Hans";
    }
    return /^zh/i.test(state.locale || "zh-CN");
  }

  function t(zhText, enText) {
    if (window.LumenI18n) {
      return window.LumenI18n.t(zhText, enText);
    }
    return isZh() ? zhText : enText;
  }

  function tKey(key, vars) {
    return window.LumenI18n ? window.LumenI18n.tKey(key, vars) : key;
  }

  function tKeyWithFallback(key, zhFallback, enFallback) {
    if (window.LumenI18n && typeof window.LumenI18n.tKey === "function") {
      const val = window.LumenI18n.tKey(key);
      if (val && val !== key) return val;
    }
    return t(zhFallback, enFallback);
  }

  function getCommandSectionHeader(row) {
    return row && row.kind === "command_hint" && !row.has_preview && row.snippet
      ? String(row.snippet)
      : "";
  }

  function canRunClipboardOcrOnItem(item) {
    if (!item) return false;
    const kindLower = String(item.kind || "").toLowerCase();
    const imgUri = sanitizeIconUri(item.image_data_uri);
    if (kindLower.includes("img") || kindLower.includes("image") || Boolean(imgUri)) {
      return true;
    }
    const paths = Array.isArray(item.paths) ? item.paths.filter(Boolean) : [];
    if ((kindLower.includes("file") || paths.length > 0) && paths.length === 1) {
      return /\.(png|jpe?g|bmp|webp|gif|tiff?)$/i.test(String(paths[0]));
    }
    return false;
  }

  function isExpiringClipboardItem(item) {
    return Boolean(
      item &&
      !item.pinned &&
      typeof item.expires_at_ms === "number" &&
      item.expires_at_ms > 0
    );
  }

  function isImeActive(e) {
    return (
      isComposing ||
      Boolean(e && (e.isComposing || e.key === "Process" || e.keyCode === 229 || e.which === 229))
    );
  }

  function isContextMenuOpen() {
    return state.contextMenuOpen || (state.overlay && state.overlay.type === "context_menu");
  }

  function isInlinePreviewOpen() {
    return Boolean(state.overlay && state.overlay.type === "inline_preview");
  }

  function isAiStreamOpen() {
    return Boolean(state.aiStream);
  }

  function isScriptOutputOpen() {
    return Boolean(state.scriptOutput);
  }

  function isScriptArgPromptOpen() {
    return Boolean(state.scriptArgPrompt);
  }

  function isOnboardingVisible() {
    return (
      Boolean(state.showOnboarding) &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isLocalQuickSwitchMode()
    );
  }

  function isSelectableFileRow(row) {
    return Boolean(
      row &&
      (row.kind === "file" || row.kind === "image") &&
      row.path &&
      row.availability !== "placeholder"
    );
  }

  function hasSelectedFilePath(path) {
    if (!path) return false;
    const key = String(path).toLowerCase();
    return state.selectedFilePaths.some((p) => String(p).toLowerCase() === key);
  }

  function addSelectedFilePath(path) {
    if (!path || hasSelectedFilePath(path) || state.selectedFilePaths.length >= 32) return;
    state.selectedFilePaths.push(String(path));
    renderMultiSelectBar();
    syncRowMultiSelectCheckboxes();
  }

  function removeSelectedFilePath(path) {
    if (!path) return;
    const key = String(path).toLowerCase();
    const next = state.selectedFilePaths.filter((p) => String(p).toLowerCase() !== key);
    if (next.length !== state.selectedFilePaths.length) {
      state.selectedFilePaths = next;
      renderMultiSelectBar();
      syncRowMultiSelectCheckboxes();
    }
  }

  function toggleSelectedFilePath(path) {
    if (!path) return;
    if (hasSelectedFilePath(path)) {
      removeSelectedFilePath(path);
    } else {
      addSelectedFilePath(path);
    }
  }

  function clearSelectedFilePaths() {
    if (state.selectedFilePaths.length === 0) return;
    state.selectedFilePaths = [];
    state.multiSelectAnchorIndex = -1;
    renderMultiSelectBar();
    syncRowMultiSelectCheckboxes();
  }

  function selectFileRange(fromIdx, toIdx) {
    if (!Array.isArray(state.results) || state.results.length === 0) return;
    const start = Math.max(0, Math.min(state.results.length - 1, Math.min(fromIdx, toIdx)));
    const end = Math.max(0, Math.min(state.results.length - 1, Math.max(fromIdx, toIdx)));
    let changed = false;
    for (let i = start; i <= end; i++) {
      const row = state.results[i];
      if (isSelectableFileRow(row) && !hasSelectedFilePath(row.path) && state.selectedFilePaths.length < 32) {
        state.selectedFilePaths.push(String(row.path));
        changed = true;
      }
    }
    if (changed) {
      renderMultiSelectBar();
      syncRowMultiSelectCheckboxes();
    }
  }

  function syncRowMultiSelectCheckboxes() {
    if (!dom.resultsList) return;
    dom.resultsList.classList.toggle("has-multi-select", state.selectedFilePaths.length > 0);
    const rows = dom.resultsList.querySelectorAll(".result-row");
    rows.forEach((rowEl) => {
      const p = rowEl.dataset.filePath || "";
      const checked = Boolean(p) && hasSelectedFilePath(p);
      rowEl.classList.toggle("is-multi-selected", checked);
      const checkBtn = rowEl.querySelector(".row-check-btn");
      if (checkBtn) {
        checkBtn.classList.toggle("is-checked", checked);
        checkBtn.setAttribute("aria-pressed", checked ? "true" : "false");
      }
    });
    if (lastResultsModeSig === "rows") {
      lastRowsRenderSig = computeRowsRenderSig();
    }
  }

  function askAgentWithSelectedFiles(prompt) {
    if (state.selectedFilePaths.length === 0) return;
    const paths = state.selectedFilePaths.slice();
    state.selectedFilePaths = [];
    renderMultiSelectBar();
    syncRowMultiSelectCheckboxes();
    postToHost({
      type: "ask_agent_with_files",
      paths,
      prompt: prompt || null,
    });
  }

  function createCheckSvg() {
    return createSvgElement("0 0 16 16", [
      {
        attrs: {
          d: "M3.5 8.2L6.6 11.3L12.6 4.8",
          fill: "none",
          stroke: "currentColor",
          "stroke-width": "1.9",
          "stroke-linecap": "round",
          "stroke-linejoin": "round",
        },
      },
    ]);
  }

  function getContextQuickActions() {
    const ctx = state.capturedContext;
    if (!ctx) return [];
    const emptyQuery =
      dom.searchInput &&
      dom.searchInput.value.trim() === "" &&
      state.scopeStack.length === 0;
    const visible =
      emptyQuery &&
      state.panelMode === "search" &&
      (!state.overlay || state.overlay.type === "none") &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isLocalQuickSwitchMode();
    if (!visible) return [];

    const paths = Array.isArray(ctx.paths) ? ctx.paths.filter(Boolean) : [];
    if (paths.length > 0) {
      return [
        {
          id: "files_ask",
          shortcut: kbLabel("panel.quick_action_1", "Ctrl+1"),
          label: t("用这些文件问 AI", "Ask AI with files"),
          primary: true,
          run: () => {
            postToHost({
              type: "ask_agent_with_files",
              paths,
              prompt: null,
            });
          },
        },
        {
          id: "files_summarize",
          shortcut: kbLabel("panel.quick_action_2", "Ctrl+2"),
          label: t("总结这些文件", "Summarize files"),
          primary: false,
          run: () => {
            postToHost({
              type: "ask_agent_with_files",
              paths,
              prompt: isZh()
                ? "请总结这些文件的核心内容与关键信息。"
                : "Summarize the key contents and takeaways from these files.",
            });
          },
        },
      ];
    }

    const text = typeof ctx.text === "string" ? ctx.text.trim() : "";
    if (!text) return [];
    return [
      {
        id: "text_translate",
        shortcut: kbLabel("panel.quick_action_1", "Ctrl+1"),
        label: t("翻译", "Translate"),
        primary: true,
        run: () => {
          postToHost({
            type: "run_ai_prompt",
            mode: "translate",
            text: ctx.text,
            target_lang: null,
          });
        },
      },
      {
        id: "text_ask_ai",
        shortcut: kbLabel("panel.quick_action_2", "Ctrl+2"),
        label: t("问 AI", "Ask AI"),
        primary: false,
        run: () => {
          if (!dom.searchInput) return;
          dom.searchInput.value = "ai ";
          dom.searchInput.focus();
          if (typeof dom.searchInput.setSelectionRange === "function") {
            dom.searchInput.setSelectionRange(3, 3);
          }
          state.navigatedSelection = false;
          emitQueryChanged();
        },
      },
      {
        id: "text_summarize",
        shortcut: kbLabel("panel.quick_action_3", "Ctrl+3"),
        label: t("总结要点", "Summarize"),
        primary: false,
        run: () => {
          const prefix = isZh()
            ? "请用简洁要点总结以下内容：\n\n"
            : "Summarize the key points of the following text concisely:\n\n";
          postToHost({
            type: "run_ai_prompt",
            mode: "qa",
            text: prefix + ctx.text,
            target_lang: null,
          });
        },
      },
      {
        id: "text_snippet",
        shortcut: kbLabel("panel.quick_action_4", "Ctrl+4"),
        label: t("存为短语", "Save Snippet"),
        primary: false,
        run: () => {
          postToHost({
            type: "open_snippets_with_prefill",
            content: ctx.text,
          });
        },
      },
    ];
  }

  function findSelectedClipboardItem(index = state.selectedIndex) {
    if (state.panelMode !== "clipboard" || state.results.length === 0) return null;
    const row = state.results[index];
    if (!row) return null;
    const items = state.clipboardItems || [];
    const rawId = String(row.id || "");
    const strippedId = rawId.replace(/^clip(board)?:/i, "");
    const byId = items.find(
      (it) =>
        it &&
        (it.id === rawId ||
          it.id === strippedId ||
          (row.path && it.id === row.path))
    );
    if (byId) return byId;
    if (row.kind === "clipboard_item" && items[index]) {
      return items[index];
    }
    return null;
  }

  function isClipboardSplitOpen() {
    return (
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isInlinePreviewOpen() &&
      Boolean(findSelectedClipboardItem())
    );
  }

  function findSelectedBrowserTabRow() {
    if (!Array.isArray(state.results) || state.results.length === 0) return null;
    const row = state.results[state.selectedIndex];
    if (!row || row.kind !== "browser_tab") return null;
    if (row.id === "tab:empty" || row.id === "tab:loading") return null;
    return row;
  }

  function isExplicitBrowserTabQuery() {
    const trimmed = String(state.query || "").trim().toLowerCase();
    return (
      trimmed === "tab" ||
      trimmed.startsWith("tab ") ||
      trimmed === "tabs" ||
      trimmed.startsWith("tabs ") ||
      trimmed === "标签页" ||
      trimmed.startsWith("标签页 ")
    );
  }

  function isBrowserTabSplitOpen() {
    return (
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isOnboardingVisible() &&
      !isInlinePreviewOpen() &&
      !isClipboardSplitOpen() &&
      isExplicitBrowserTabQuery() &&
      Boolean(findSelectedBrowserTabRow())
    );
  }

  function isClipboardTextItem(item) {
    return Boolean(item && String(item.kind || "").toLowerCase() === "text");
  }

  function isClipboardEditing() {
    return Boolean(state.clipboardEditingId && state.panelMode === "clipboard");
  }

  function resolveClipboardSeparator(raw) {
    const str = raw == null ? "\n" : String(raw);
    if (str === "\\n" || str === "newline") return "\n";
    if (str === "\\n\\n" || str === "blank_line") return "\n\n";
    if (str === "space") return " ";
    if (str === "comma") return ", ";
    return str;
  }

  function getClipboardItemForRow(row) {
    if (!row) return null;
    const items = state.clipboardItems || [];
    const rawId = String(row.id || "");
    const strippedId = rawId.replace(/^clip(board)?:/i, "");
    return (
      items.find(
        (it) =>
          it &&
          (it.id === rawId ||
            it.id === strippedId ||
            (row.path && it.id === row.path))
      ) || null
    );
  }

  function getClipboardIdForRow(row) {
    const matched = getClipboardItemForRow(row);
    if (matched && matched.id) return String(matched.id);
    return String((row && row.id) || "").replace(/^clip(board)?:/i, "");
  }

  const CLIPBOARD_FILTER_ORDER = ["all", "text", "image", "file", "pinned"];
  const FILE_SORT_ORDER = ["relevance", "time_desc", "time_asc", "size_desc", "size_asc"];
  const CLIPBOARD_UI_SORT_ORDER = ["relevance", "time_desc", "time_asc"];

  function normalizeSearchSort(raw) {
    const val = String(raw || "").trim().toLowerCase();
    return FILE_SORT_ORDER.includes(val) ? val : "relevance";
  }

  function normalizeClipboardUiSort(raw) {
    const val = normalizeSearchSort(raw);
    return CLIPBOARD_UI_SORT_ORDER.includes(val) ? val : "relevance";
  }

  function formatFileSortSize(bytes) {
    if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0) return "";
    if (bytes < 1024) return `${Math.round(bytes)} B`;
    const kb = bytes / 1024;
    if (kb < 1024) return `${kb >= 100 ? Math.round(kb) : kb.toFixed(1).replace(/\.0$/, "")} KB`;
    const mb = kb / 1024;
    if (mb < 1024) return `${mb >= 100 ? Math.round(mb) : mb.toFixed(1).replace(/\.0$/, "")} MB`;
    const gb = mb / 1024;
    return `${gb >= 100 ? Math.round(gb) : gb.toFixed(1).replace(/\.0$/, "")} GB`;
  }

  function formatFileSortTime(mtimeSecs, nowMs) {
    if (typeof mtimeSecs !== "number" || !Number.isFinite(mtimeSecs) || mtimeSecs <= 0) return "";
    const d = new Date(mtimeSecs * 1000);
    if (Number.isNaN(d.getTime())) return "";
    const now = new Date(typeof nowMs === "number" ? nowMs : Date.now());
    const pad2 = (n) => String(n).padStart(2, "0");
    if (
      d.getFullYear() === now.getFullYear() &&
      d.getMonth() === now.getMonth() &&
      d.getDate() === now.getDate()
    ) {
      return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
    }
    if (d.getFullYear() === now.getFullYear()) {
      return `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
    }
    return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
  }

  function formatFileSortTimeFull(mtimeSecs) {
    if (typeof mtimeSecs !== "number" || !Number.isFinite(mtimeSecs) || mtimeSecs <= 0) return "";
    const d = new Date(mtimeSecs * 1000);
    if (Number.isNaN(d.getTime())) return "";
    const pad2 = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  }

  function isDedicatedNonFileQuery(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed || trimmed.startsWith("@")) return false;
    if (trimmed === "?" || trimmed === "？") return true;
    const lower = trimmed.toLowerCase();
    const first = lower.split(/\s+/)[0] || "";
    const hasSpace = /\s/.test(trimmed);
    const hasColon = /^[a-z\u4e00-\u9fff]+[:：]/i.test(trimmed);
    if (
      [
        "cb", "clip", "剪贴板",
        "img", "图",
        "tab", "tabs", "标签页",
        "tr", "译", "翻译",
        "qa", "问",
        "win", "分屏", "窗口",
        "sn", "短语",
        "bm", "书签",
        "dict", "define", "词典", "查词", "定义", "dingyi", "chaci",
      ].includes(first)
    ) {
      return true;
    }
    if (hasColon && /^(?:img|图|tr|译|翻译|qa|问|cb|clip|剪贴板|tab|tabs|标签页|win|分屏|窗口)[:：]/i.test(trimmed)) {
      return true;
    }
    if (hasSpace && ["g", "bd", "zh", "gh", "wiki", "map"].includes(first)) {
      return true;
    }
    return false;
  }

  function isFileSortControlVisible() {
    if (state.panelMode !== "search") return false;
    if (
      isContextMenuOpen() ||
      isOnboardingVisible() ||
      isAiStreamOpen() ||
      isScriptOutputOpen() ||
      isScriptArgPromptOpen()
    ) {
      return false;
    }
    const rawQuery = dom.searchInput ? dom.searchInput.value : state.query;
    const trimmed = String(rawQuery || "").trim();
    const effectiveSort = normalizeSearchSort(state.fileSort);
    if (state.scopeStack.length === 0 && isDedicatedNonFileQuery(trimmed)) {
      return false;
    }
    if (!trimmed && state.scopeStack.length === 0 && effectiveSort === "relevance") {
      return false;
    }
    return true;
  }

  function setFileSortMenuOpen(open) {
    const next = Boolean(open) && isFileSortControlVisible();
    if (state.fileSortMenuOpen === next) return;
    state.fileSortMenuOpen = next;
    renderFooter();
    postToHost({ type: "set_file_sort_menu_open", open: next });
  }

  function setFileSort(nextSort) {
    const normalized = normalizeSearchSort(nextSort);
    state.fileSort = normalized;
    state.fileSortMenuOpen = false;
    renderFooter();
    renderResults();
    postToHost({ type: "set_file_sort", sort: normalized });
  }

  function setClipboardSort(nextSort) {
    const normalized = normalizeClipboardUiSort(nextSort);
    state.clipboardSort = normalized;
    state.clipboardExplicitSort = null;
    renderClipboardFilterBar();
    postToHost({ type: "set_clipboard_sort", sort: normalized });
  }

  function cycleClipboardSort() {
    const current = normalizeSearchSort(
      state.clipboardExplicitSort || state.clipboardSort
    );
    const idx = CLIPBOARD_UI_SORT_ORDER.indexOf(current);
    const next =
      idx < 0
        ? "relevance"
        : CLIPBOARD_UI_SORT_ORDER[(idx + 1) % CLIPBOARD_UI_SORT_ORDER.length];
    setClipboardSort(next);
  }

  function normalizeClipboardFilter(raw) {
    const val = String(raw || "").trim().toLowerCase();
    return CLIPBOARD_FILTER_ORDER.includes(val) ? val : "all";
  }

  function isClipboardFilterBarVisible() {
    return (
      state.panelMode === "clipboard" &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isInlinePreviewOpen() &&
      !isOnboardingVisible()
    );
  }

  function setClipboardFilter(nextFilter) {
    const normalized = normalizeClipboardFilter(nextFilter);
    state.clipboardFilter = normalized;
    state.clipboardExplicitFilter = null;
    renderClipboardFilterBar();
    postToHost({ type: "set_clipboard_filter", filter: normalized });
  }

  function cycleClipboardFilter(direction) {
    const current = normalizeClipboardFilter(
      state.clipboardExplicitFilter || state.clipboardFilter
    );
    const idx = CLIPBOARD_FILTER_ORDER.indexOf(current);
    const step = direction < 0 ? -1 : 1;
    const next =
      CLIPBOARD_FILTER_ORDER[
        (idx + step + CLIPBOARD_FILTER_ORDER.length) % CLIPBOARD_FILTER_ORDER.length
      ];
    setClipboardFilter(next);
  }

  function computeClipboardFilterBarSig() {
    if (!dom.clipboardFilterBar) return "none";
    const visible = isClipboardFilterBarVisible();
    if (!visible) return "hidden";
    return `${activeLocaleSig()}|${state.clipboardFilter || "all"}|${state.clipboardExplicitFilter || ""}|${state.clipboardSort || "relevance"}|${state.clipboardExplicitSort || ""}|${state.clipboardIndexingStatus || ""}`;
  }

  function renderClipboardFilterBar() {
    trackRender("clipboardFilterBar", computeClipboardFilterBarSig, () => {
      if (!dom.clipboardFilterBar) return;
      const visible = isClipboardFilterBarVisible();
      dom.clipboardFilterBar.hidden = !visible;
      if (!visible) {
        if (dom.clipboardIndexingStatus) {
          dom.clipboardIndexingStatus.hidden = true;
          dom.clipboardIndexingStatus.textContent = "";
        }
        return;
      }

      const labelMap = {
        all: tKeyWithFallback("clipboard.filter.all", "全部", "All"),
        text: tKeyWithFallback("clipboard.filter.text", "文本", "Text"),
        image: tKeyWithFallback("clipboard.filter.image", "图片", "Image"),
        file: tKeyWithFallback("clipboard.filter.file", "文件", "File"),
        pinned: tKeyWithFallback("clipboard.filter.pinned", "置顶", "Pinned"),
      };
      const effective = normalizeClipboardFilter(
        state.clipboardExplicitFilter || state.clipboardFilter
      );
      const isExplicit = Boolean(state.clipboardExplicitFilter);

      dom.clipboardFilterBar.setAttribute(
        "aria-label",
        tKeyWithFallback("clipboard.filter.aria", "剪贴板类型筛选", "Clipboard type filter")
      );
      if (dom.clipboardFilterHintLabel) {
        dom.clipboardFilterHintLabel.textContent = tKeyWithFallback(
          "clipboard.filter.tab_hint",
          "切类型",
          "Switch Type"
        );
      }
      if (dom.clipboardIndexingStatus) {
        const statusText = state.clipboardIndexingStatus || "";
        dom.clipboardIndexingStatus.hidden = !statusText;
        dom.clipboardIndexingStatus.textContent = statusText;
      }
      if (dom.clipboardSortBtn) {
        const effectiveSort = normalizeSearchSort(
          state.clipboardExplicitSort || state.clipboardSort
        );
        const isExplicitSort = Boolean(state.clipboardExplicitSort);
        const sortLabelMap = {
          relevance: tKeyWithFallback("clipboard.sort.default", "默认", "Default"),
          time_desc: tKeyWithFallback("clipboard.sort.newest", "最新优先", "Newest"),
          time_asc: tKeyWithFallback("clipboard.sort.oldest", "最早优先", "Oldest"),
          size_desc: tKeyWithFallback("sort.pill.size_desc", "大小 ↓", "Size ↓"),
          size_asc: tKeyWithFallback("sort.pill.size_asc", "大小 ↑", "Size ↑"),
        };
        const ariaLabel = tKeyWithFallback("clipboard.sort.aria", "剪贴板排序", "Sort clipboard items");
        const label = sortLabelMap[effectiveSort] || sortLabelMap.relevance;
        dom.clipboardSortBtn.setAttribute("aria-label", `${ariaLabel}: ${label}`);
        dom.clipboardSortBtn.title = `${ariaLabel}: ${label}`;
        dom.clipboardSortBtn.dataset.sort = effectiveSort;
        dom.clipboardSortBtn.classList.toggle("is-active", effectiveSort !== "relevance");
        dom.clipboardSortBtn.classList.toggle("is-explicit", isExplicitSort);
        if (dom.clipboardSortLabel) {
          dom.clipboardSortLabel.textContent = label;
        }
      }

      const container = dom.clipboardFilterPills || dom.clipboardFilterBar;
      const pills = container && typeof container.querySelectorAll === "function"
        ? container.querySelectorAll(".clipboard-filter-pill")
        : container && Array.isArray(container.children)
        ? container.children
        : [];
      for (const pill of pills) {
        const key = normalizeClipboardFilter(
          (pill.dataset && pill.dataset.filter) ||
            (typeof pill.getAttribute === "function" && pill.getAttribute("data-filter")) ||
            ""
        );
        const active = key === effective;
        pill.textContent = labelMap[key] || key;
        pill.classList.toggle("is-active", active);
        pill.classList.toggle("is-explicit", active && isExplicit);
        pill.setAttribute("aria-selected", active ? "true" : "false");
      }
    });
  }

  function getClipboardMatchBadgeMeta(matchKind) {
    switch (String(matchKind || "").toLowerCase()) {
      case "body":
        return {
          label: tKeyWithFallback("clipboard.match.body", "正文", "Body"),
          className: "row-badge--match-body",
        };
      case "ocr":
        return {
          label: tKeyWithFallback("clipboard.match.ocr", "图内文字", "OCR"),
          className: "row-badge--match-ocr",
        };
      case "file_body":
        return {
          label: tKeyWithFallback("clipboard.match.file_body", "文件正文", "File"),
          className: "row-badge--match-file-body",
        };
      case "semantic_text":
        return {
          label: tKeyWithFallback("clipboard.match.semantic_text", "语义", "Semantic"),
          className: "row-badge--match-semantic",
        };
      case "semantic_image":
        return {
          label: tKeyWithFallback("clipboard.match.semantic_image", "搜图", "Visual"),
          className: "row-badge--match-semantic",
        };
      default:
        return null;
    }
  }

  function resetClipboardInteractiveState() {
    state.clipboardEditingId = null;
    state.clipboardMultiSelect = false;
    state.clipboardSelectedIds = [];
    state.clipAnchor = null;
    if (state.panelMode !== "clipboard") {
      state.clipboardFilter = "all";
      state.clipboardExplicitFilter = null;
    }
  }

  function pruneClipboardSelectedIds() {
    if (!Array.isArray(state.clipboardSelectedIds) || state.clipboardSelectedIds.length === 0) {
      return;
    }
    const valid = new Set();
    for (const it of state.clipboardItems || []) {
      if (it && it.id != null) valid.add(String(it.id));
    }
    for (const row of state.results || []) {
      if (row && row.kind === "clipboard_item" && row.id != null) {
        valid.add(String(getClipboardIdForRow(row)));
      }
    }
    state.clipboardSelectedIds = state.clipboardSelectedIds.filter((id) => valid.has(String(id)));
  }

  function selectClip(index, ev) {
    const rows = state.results;
    const row = rows[index];
    if (!row || row.kind !== "clipboard_item") return { targetIndex: index };
    const id = getClipboardIdForRow(row);
    const prevRow = rows[state.selectedIndex];
    const previous = prevRow && prevRow.kind === "clipboard_item" ? getClipboardIdForRow(prevRow) : null;
    let targetIndex = index;
    if (ev && ev.shiftKey) {
      if (state.clipAnchor == null) state.clipAnchor = previous;
      const anchorIdx = rows.findIndex((r) => r && r.kind === "clipboard_item" && getClipboardIdForRow(r) === state.clipAnchor);
      const start = Math.max(0, anchorIdx >= 0 ? anchorIdx : state.selectedIndex);
      const lo = Math.min(start, index);
      const hi = Math.max(start, index);
      const rangeIds = rows
        .slice(lo, hi + 1)
        .filter((r) => r && r.kind === "clipboard_item")
        .map((r) => getClipboardIdForRow(r));
      if (state.clipboardMultiSelect) {
        for (const rid of rangeIds) {
          if (!state.clipboardSelectedIds.includes(rid)) {
            state.clipboardSelectedIds.push(rid);
          }
        }
      } else {
        state.clipboardSelectedIds = rangeIds.length > 1 ? rangeIds : [];
      }
    } else if (ev && (ev.ctrlKey || ev.metaKey)) {
      if (state.clipboardMultiSelect) {
        const existing = state.clipboardSelectedIds.indexOf(id);
        if (existing >= 0) {
          state.clipboardSelectedIds.splice(existing, 1);
        } else {
          state.clipboardSelectedIds.push(id);
        }
        state.clipAnchor = id;
      } else if (state.clipboardSelectedIds.length === 0 && previous) {
        state.clipAnchor = id;
        if (previous !== id) {
          state.clipboardSelectedIds = [previous, id];
        }
      } else {
        const existing = state.clipboardSelectedIds.indexOf(id);
        if (existing >= 0) {
          state.clipboardSelectedIds.splice(existing, 1);
          if (state.clipboardSelectedIds.length === 1) {
            const only = state.clipboardSelectedIds[0];
            const onlyIdx = rows.findIndex(
              (r) => r && r.kind === "clipboard_item" && getClipboardIdForRow(r) === only
            );
            state.clipboardSelectedIds = [];
            state.clipAnchor = only;
            if (onlyIdx >= 0) targetIndex = onlyIdx;
          } else if (state.clipboardSelectedIds.length > 1) {
            const remainingSet = new Set(state.clipboardSelectedIds.map(String));
            const firstRemainingIdx = rows.findIndex(
              (r) => r && r.kind === "clipboard_item" && remainingSet.has(String(getClipboardIdForRow(r)))
            );
            if (index === state.selectedIndex && firstRemainingIdx >= 0) {
              targetIndex = firstRemainingIdx;
            }
            const focusRow = rows[targetIndex];
            const focusId = focusRow && focusRow.kind === "clipboard_item" ? getClipboardIdForRow(focusRow) : null;
            state.clipAnchor = focusId && remainingSet.has(String(focusId))
              ? focusId
              : (firstRemainingIdx >= 0 ? getClipboardIdForRow(rows[firstRemainingIdx]) : state.clipboardSelectedIds[0]);
          } else {
            state.clipAnchor = id;
          }
        } else {
          state.clipboardSelectedIds.push(id);
          state.clipAnchor = id;
        }
      }
    } else {
      state.clipAnchor = id;
      if (!state.clipboardMultiSelect) {
        state.clipboardSelectedIds = [];
      }
    }
    renderClipboardMultiBar();
    return { targetIndex };
  }

  function selectedClipIdsInDisplayOrder() {
    if (state.clipboardMultiSelect && state.clipboardSelectedIds.length === 0) {
      return [];
    }
    if (state.clipboardSelectedIds.length > 0) {
      const selected = new Set(state.clipboardSelectedIds.map(String));
      return state.results
        .filter((row) => row && row.kind === "clipboard_item" && selected.has(String(getClipboardIdForRow(row))))
        .map((row) => String(row.id));
    }
    const row = state.results[state.selectedIndex];
    return row ? [String(row.id)] : [];
  }

  function startClipboardEdit(item) {
    if (!isClipboardTextItem(item)) return;
    if (state.clipboardMultiSelect) {
      state.clipboardMultiSelect = false;
      state.clipboardSelectedIds = [];
      renderClipboardMultiBar();
      renderResults();
    }
    state.clipboardEditingId = String(item.id);
    if (dom.clipboardEditTextarea) {
      dom.clipboardEditTextarea.value = item.text || item.preview || "";
    }
    renderClipboardDetailPane();
    if (dom.clipboardEditTextarea && typeof dom.clipboardEditTextarea.focus === "function") {
      dom.clipboardEditTextarea.focus();
    }
  }

  function cancelClipboardEdit(options) {
    const focusSearch = !options || options.focusSearch !== false;
    if (!state.clipboardEditingId) return;
    state.clipboardEditingId = null;
    renderClipboardDetailPane();
    if (focusSearch && dom.searchInput && typeof dom.searchInput.focus === "function") {
      dom.searchInput.focus();
    }
  }

  function saveClipboardEdit() {
    if (!state.clipboardEditingId || !dom.clipboardEditTextarea) return;
    const id = state.clipboardEditingId;
    const text = String(dom.clipboardEditTextarea.value || "");
    if (!text.trim()) {
      showToast(t("剪贴板文本不能为空", "Clipboard text cannot be empty"), true);
      return;
    }
    state.clipboardEditingId = null;
    renderClipboardDetailPane();
    postToHost({ type: "clipboard_edit_text", id, text });
    if (dom.searchInput && typeof dom.searchInput.focus === "function") {
      dom.searchInput.focus();
    }
  }

  function toggleClipboardMultiSelect(force) {
    const next = force === undefined ? !state.clipboardMultiSelect : Boolean(force);
    if (next && state.panelMode !== "clipboard") return;
    if (next && state.clipboardEditingId) {
      state.clipboardEditingId = null;
    }
    state.clipboardMultiSelect = next;
    if (!next) {
      state.clipboardSelectedIds = [];
    } else {
      pruneClipboardSelectedIds();
    }
    renderClipboardMultiBar();
    renderResults();
    renderClipboardDetailPane();
  }

  function toggleClipboardSelectedId(clipId) {
    if (!clipId) return;
    const idx = state.clipboardSelectedIds.indexOf(clipId);
    if (idx >= 0) {
      state.clipboardSelectedIds.splice(idx, 1);
    } else {
      state.clipboardSelectedIds.push(clipId);
    }
    state.clipAnchor = clipId;
    renderClipboardMultiBar();
    renderResults();
    renderClipboardDetailPane();
  }

  function activeLocaleSig() {
    return window.LumenI18n ? window.LumenI18n.getLocale() : isZh() ? "zh-CN" : "en";
  }

  function activeKbSig() {
    return keybindings ? keybindings.signature() : "";
  }

  function computeClipboardMultiBarSig() {
    if (!dom.clipboardMultiBar) return "none";
    const active =
      state.panelMode === "clipboard" &&
      (state.clipboardMultiSelect || state.clipboardSelectedIds.length > 1);
    if (!active) return "inactive";
    const itemsSig = (state.clipboardItems || [])
      .map((it) => (it ? `${it.id}:${it.kind || ""}` : ""))
      .join(",");
    return `${activeLocaleSig()}|${state.clipboardMultiSelect ? 1 : 0}|${state.clipboardMergeSeparator}|${state.clipboardSelectedIds.join("\0")}|${itemsSig}`;
  }

  function renderClipboardMultiBar() {
    trackRender("clipboardMultiBar", computeClipboardMultiBarSig, () => {
      if (!dom.clipboardMultiBar) return;
      const active =
        state.panelMode === "clipboard" &&
        (state.clipboardMultiSelect || state.clipboardSelectedIds.length > 1);
      dom.clipboardMultiBar.hidden = !active;
      if (!active) return;

      pruneClipboardSelectedIds();
      const itemsById = new Map(
        (state.clipboardItems || []).filter(Boolean).map((it) => [String(it.id), it])
      );
      const selectedCount = state.clipboardSelectedIds.length;
      const selectedTextCount = state.clipboardSelectedIds.filter((id) =>
        isClipboardTextItem(itemsById.get(id))
      ).length;

      if (dom.clipboardMultiCount) {
        dom.clipboardMultiCount.textContent = t(
          `已选 ${selectedCount} 项（${selectedTextCount} 条文本）`,
          `${selectedCount} selected (${selectedTextCount} text)`
        );
      }
      if (dom.clipboardMergeSep) {
        const sepLabels = [
          { val: "\n", zh: "换行 (\\n)", en: "Newline (\\n)" },
          { val: "\n\n", zh: "空行 (\\n\\n)", en: "Blank line (\\n\\n)" },
          { val: " ", zh: "空格", en: "Space" },
          { val: ", ", zh: "逗号 (, )", en: "Comma (, )" },
        ];
        const opts = dom.clipboardMergeSep.children || [];
        for (let i = 0; i < opts.length && i < sepLabels.length; i++) {
          opts[i].textContent = t(sepLabels[i].zh, sepLabels[i].en);
        }
        if (dom.clipboardMergeSep.value !== state.clipboardMergeSeparator) {
          dom.clipboardMergeSep.value = state.clipboardMergeSeparator;
        }
      }
      if (dom.clipboardMergeBtn) {
        dom.clipboardMergeBtn.textContent = t("合并并复制", "Merge & Copy");
        dom.clipboardMergeBtn.disabled = selectedTextCount < 2;
      }
      if (dom.clipboardDeleteManyBtn) {
        dom.clipboardDeleteManyBtn.textContent = t("删除所选", "Delete Selected");
        dom.clipboardDeleteManyBtn.disabled = selectedCount < 1;
      }
      if (dom.clipboardMultiDoneBtn) {
        dom.clipboardMultiDoneBtn.textContent = t("完成", "Done");
      }
    });
  }

  function hasSelectedPreviewableRow() {
    if (
      isAiStreamOpen() ||
      isScriptOutputOpen() ||
      isScriptArgPromptOpen() ||
      isContextMenuOpen()
    ) {
      return false;
    }
    if (isInlinePreviewOpen()) return true;
    if (state.results.length === 0) return false;
    const selectedRow = state.results[state.selectedIndex];
    if (!selectedRow) return false;
    if (selectedRow.kind === "clipboard_item") {
      return (
        isClipboardImageBadge(selectedRow.category_badge) ||
        isClipboardFilesBadge(selectedRow.category_badge)
      );
    }
    return Boolean(selectedRow.kind === "file" || selectedRow.has_preview);
  }

  function isLocalQuickSwitchMode() {
    return (
      Boolean(state.fileDialogBanner) &&
      state.results.length === 0 &&
      dom.searchInput.value.trim() === "" &&
      state.quickSwitchFolders.length > 0
    );
  }

  function isFolderRow(row) {
    if (!row || !row.path) return false;
    if (row.kind === "quick_switch_folder") return true;
    if (row.kind !== "file") return false;
    if (row.symbol === "folder" || row.symbol === "folder.fill") return true;
    return /^(folder|dir|文件夹|目录)$/i.test((row.category_badge || "").trim());
  }

  function sanitizeIconUri(uri) {
    if (typeof uri !== "string" || !uri) return null;
    if (uri.startsWith("data:image/") || uri.startsWith(PREVIEW_ORIGIN + "/")) {
      return uri;
    }
    return null;
  }

  function isClipboardImageBadge(badge) {
    const norm = String(badge || "").trim().toLowerCase();
    return norm === "img" || norm === "image" || norm === "图片";
  }

  function isClipboardFilesBadge(badge) {
    const norm = String(badge || "").trim().toLowerCase();
    return norm === "files" || norm === "file" || norm === "文件";
  }

  function isClipboardImageRow(row, iconUri) {
    return Boolean(row && row.kind === "clipboard_item" && iconUri);
  }

  function isClipboardFilesRow(row) {
    return Boolean(row && row.kind === "clipboard_item" && isClipboardFilesBadge(row.category_badge));
  }

  function isDraggableClipboardEntry(clipItem, row, iconUri) {
    if (clipItem) {
      const kind = String(clipItem.kind || "").toLowerCase();
      if (Array.isArray(clipItem.paths) && clipItem.paths.some((p) => Boolean(String(p || "").trim()))) {
        return true;
      }
      if (kind === "files" || kind === "image") {
        return true;
      }
      return Boolean(kind !== "text" && clipItem.file_path && String(clipItem.file_path).trim());
    }
    if (!row || row.kind !== "clipboard_item") return false;
    const uri = iconUri !== undefined ? iconUri : sanitizeIconUri(row.icon_data_uri);
    return Boolean(
      isClipboardImageRow(row, uri) ||
      isClipboardImageBadge(row.category_badge) ||
      isClipboardFilesRow(row)
    );
  }

  function extractClipboardEntryDragPaths(clipItem, row, iconUri) {
    const out = [];
    if (clipItem) {
      const kind = String(clipItem.kind || "").toLowerCase();
      if (Array.isArray(clipItem.paths) && clipItem.paths.length > 0) {
        for (const p of clipItem.paths) {
          const trimmed = String(p || "").trim();
          if (trimmed) out.push(trimmed);
        }
      } else if (clipItem.file_path && String(clipItem.file_path).trim()) {
        out.push(String(clipItem.file_path).trim());
      } else if ((kind === "files" || kind === "image") && row && row.path) {
        for (const line of String(row.path).split(/\r?\n/)) {
          const trimmed = line.trim();
          if (trimmed && trimmed !== String(clipItem.id || "") && trimmed !== "Image") {
            out.push(trimmed);
          }
        }
      }
      return out;
    }
    if (row && row.kind === "clipboard_item" && row.path) {
      const uri = iconUri !== undefined ? iconUri : sanitizeIconUri(row.icon_data_uri);
      if (isClipboardFilesRow(row)) {
        for (const line of String(row.path).split(/\r?\n/)) {
          const trimmed = line.trim();
          if (trimmed) out.push(trimmed);
        }
      } else if (isClipboardImageRow(row, uri) || isClipboardImageBadge(row.category_badge)) {
        const trimmed = String(row.path).trim();
        if (trimmed && trimmed !== String(row.id || "") && trimmed !== "Image") {
          out.push(trimmed);
        }
      }
    }
    return out;
  }

  function canDragResultRow(row, iconUri) {
    if (!row || row.availability === "placeholder") return false;
    if (isSelectableFileRow(row)) return true;
    if (row.kind === "clipboard_item" && !isClipboardEditing()) {
      return isDraggableClipboardEntry(getClipboardItemForRow(row), row, iconUri);
    }
    return false;
  }

  function dedupeDragPaths(paths) {
    const out = [];
    const seen = new Set();
    for (const raw of paths) {
      const trimmed = String(raw || "").trim();
      if (!trimmed) continue;
      const key = trimmed.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
      if (!seen.has(key)) {
        seen.add(key);
        out.push(trimmed);
        if (out.length >= 32) break;
      }
    }
    return out;
  }

  function resolveDragPathsForRow(row, index) {
    const targetRow = row || state.results[index];
    if (!targetRow) return null;
    if (isSelectableFileRow(targetRow)) {
      if (state.selectedFilePaths.length > 1 && hasSelectedFilePath(targetRow.path)) {
        return dedupeDragPaths(state.selectedFilePaths);
      }
      return null;
    }
    if (targetRow.kind === "clipboard_item") {
      const clipId = String(getClipboardIdForRow(targetRow));
      if (
        state.clipboardSelectedIds.length > 1 &&
        state.clipboardSelectedIds.some((id) => String(id) === clipId)
      ) {
        const itemsById = new Map(
          (state.clipboardItems || [])
            .filter(Boolean)
            .map((it) => [String(it.id), it])
        );
        const rowsByClipId = new Map();
        for (const r of state.results || []) {
          if (r && r.kind === "clipboard_item") {
            rowsByClipId.set(String(getClipboardIdForRow(r)), r);
          }
        }
        const combined = [];
        for (const selId of state.clipboardSelectedIds) {
          const key = String(selId);
          const selItem = itemsById.get(key) || null;
          const selRow = rowsByClipId.get(key) || null;
          if (isDraggableClipboardEntry(selItem, selRow)) {
            combined.push(...extractClipboardEntryDragPaths(selItem, selRow));
          }
        }
        const deduped = dedupeDragPaths(combined);
        return deduped.length > 0 ? deduped : null;
      }
      const singleClipPaths = dedupeDragPaths(
        extractClipboardEntryDragPaths(getClipboardItemForRow(targetRow), targetRow)
      );
      return singleClipPaths.length > 0 ? singleClipPaths : null;
    }
    return null;
  }

  function isAllowedPreviewUrl(url) {
    return typeof url === "string" && (url === PREVIEW_ORIGIN || url.startsWith(PREVIEW_ORIGIN + "/"));
  }

  function applyTheme() {
    const mode = String(state.themeMode || "").toLowerCase();
    let effectiveDark = null;
    if (mode === "dark") {
      effectiveDark = true;
    } else if (mode === "light") {
      effectiveDark = false;
    } else if (typeof state.darkMode === "boolean") {
      effectiveDark = state.darkMode;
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
    dom.root.classList.toggle("backdrop-active", Boolean(state.backdropActive));
    dom.root.lang = isZh() ? "zh-CN" : "en";
  }

  let lastAppliedLocaleTag = "";

  function applyLocale() {
    const raw = state.locale || navigator.language || "en";
    if (window.LumenI18n) {
      const resolved = window.LumenI18n.resolveLocale(raw);
      const localeChanged = lastAppliedLocaleTag !== resolved;
      dom.root.lang = resolved;
      if (localeChanged) {
        lastAppliedLocaleTag = resolved;
        window.LumenI18n.setLocale(raw, () => {
          resetHotPathSignatures();
          renderAll();
        });
        window.LumenI18n.applyToDocument(document);
      }
      return;
    }
    const fallbackLang = isZh() ? "zh-CN" : "en";
    if (lastAppliedLocaleTag === fallbackLang) {
      return;
    }
    lastAppliedLocaleTag = fallbackLang;
    dom.root.lang = fallbackLang;
    const attr = isZh() ? "data-aria-zh" : "data-aria-en";
    document.querySelectorAll("[data-aria-zh], [data-aria-en]").forEach((el) => {
      const val = el.getAttribute(attr);
      if (val) {
        el.setAttribute("aria-label", val);
      }
    });
  }

  function createSvgElement(viewBox, paths) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("aria-hidden", "true");
    for (const def of paths) {
      const el = document.createElementNS(ns, def.tag || "path");
      for (const [k, v] of Object.entries(def.attrs)) {
        el.setAttribute(k, v);
      }
      svg.appendChild(el);
    }
    return svg;
  }

  function createGlyphForRow(row) {
    const sym = (row.symbol || "").toLowerCase();
    const kind = row.kind;

    if (kind === "quick_switch_folder" || sym === "folder" || sym === "folder.fill") {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M1.5 3.5A1.5 1.5 0 0 1 3 2h3.1l1.2 1.2H13A1.5 1.5 0 0 1 14.5 4.7v7.8A1.5 1.5 0 0 1 13 14H3a1.5 1.5 0 0 1-1.5-1.5v-9Z",
            fill: "currentColor",
            opacity: "0.22",
          },
        },
        {
          attrs: {
            d: "M1.5 3.5A1.5 1.5 0 0 1 3 2h3.1l1.2 1.2H13A1.5 1.5 0 0 1 14.5 4.7v7.8A1.5 1.5 0 0 1 13 14H3a1.5 1.5 0 0 1-1.5-1.5v-9Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
      ]);
    }

    if (kind === "app" || sym.includes("app")) {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2.2",
            y: "2.2",
            width: "5",
            height: "5",
            rx: "1.2",
            fill: "currentColor",
            opacity: "0.85",
          },
        },
        {
          tag: "rect",
          attrs: {
            x: "8.8",
            y: "2.2",
            width: "5",
            height: "5",
            rx: "1.2",
            fill: "currentColor",
            opacity: "0.45",
          },
        },
        {
          tag: "rect",
          attrs: {
            x: "2.2",
            y: "8.8",
            width: "5",
            height: "5",
            rx: "1.2",
            fill: "currentColor",
            opacity: "0.45",
          },
        },
        {
          tag: "rect",
          attrs: {
            x: "8.8",
            y: "8.8",
            width: "5",
            height: "5",
            rx: "1.2",
            fill: "currentColor",
            opacity: "0.85",
          },
        },
      ]);
    }

    if (kind === "calculation" || sym.includes("minus") || sym.includes("calc")) {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2.2",
            y: "2.2",
            width: "11.6",
            height: "11.6",
            rx: "2.4",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.25",
          },
        },
        {
          attrs: {
            d: "M5 6h6M5 10h6M8 4.4v3.2",
            stroke: "currentColor",
            "stroke-width": "1.25",
            "stroke-linecap": "round",
          },
        },
      ]);
    }

    if (kind === "browser_tab" || sym === "browser_tab") {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "1.8",
            y: "2.6",
            width: "12.4",
            height: "10.8",
            rx: "2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M1.8 5.8h12.4M5.4 2.6v3.2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          tag: "circle",
          attrs: {
            cx: "3.6",
            cy: "4.2",
            r: "0.75",
            fill: "currentColor",
          },
        },
      ]);
    }

    if (kind === "web_quicklink" || sym.includes("safari") || sym.includes("globe")) {
      return createSvgElement("0 0 16 16", [
        {
          tag: "circle",
          attrs: {
            cx: "8",
            cy: "8",
            r: "5.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M2.4 8h11.2M8 2.2c1.6 1.6 2.4 3.6 2.4 5.8S9.6 12.2 8 13.8C6.4 12.2 5.6 10.2 5.6 8S6.4 3.8 8 2.2Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.1",
          },
        },
      ]);
    }

    if (kind === "snippet") {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2.2",
            y: "2.5",
            width: "11.6",
            height: "11",
            rx: "2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M4.8 6h6.4M4.8 8.5h4.8M4.8 11h3.2",
            stroke: "currentColor",
            "stroke-width": "1.2",
            "stroke-linecap": "round",
          },
        },
      ]);
    }

    if (kind === "clipboard_item") {
      if (isClipboardFilesRow(row)) {
        return createSvgElement("0 0 16 16", [
          {
            attrs: {
              d: "M5 2.2h4.6L12.8 5.4v6.8a1.2 1.2 0 0 1-1.2 1.2H5a1.2 1.2 0 0 1-1.2-1.2V3.4A1.2 1.2 0 0 1 5 2.2Z",
              fill: "currentColor",
              opacity: "0.14",
            },
          },
          {
            attrs: {
              d: "M5 2.2h4.6L12.8 5.4v6.8a1.2 1.2 0 0 1-1.2 1.2H5a1.2 1.2 0 0 1-1.2-1.2V3.4A1.2 1.2 0 0 1 5 2.2Z",
              fill: "none",
              stroke: "currentColor",
              "stroke-width": "1.2",
              "stroke-linejoin": "round",
            },
          },
          {
            attrs: {
              d: "M9.4 2.2v3.2h3.4M2.4 5.4v7.2a1.4 1.4 0 0 0 1.4 1.4h6.4",
              fill: "none",
              stroke: "currentColor",
              "stroke-width": "1.15",
              "stroke-linecap": "round",
              "stroke-linejoin": "round",
            },
          },
        ]);
      }
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "3",
            y: "3.2",
            width: "10",
            height: "11",
            rx: "1.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          tag: "rect",
          attrs: {
            x: "5.5",
            y: "1.6",
            width: "5",
            height: "2.6",
            rx: "1",
            fill: "currentColor",
            opacity: "0.75",
          },
        },
        {
          attrs: {
            d: "M5.3 7.5h5.4M5.3 10.4h3.8",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linecap": "round",
          },
        },
      ]);
    }

    if (kind === "bookmark") {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M4.2 2.4h7.6a1 1 0 0 1 1 1v10.2L8 10.6l-4.8 3V3.4a1 1 0 0 1 1-1Z",
            fill: "currentColor",
            opacity: "0.18",
          },
        },
        {
          attrs: {
            d: "M4.2 2.4h7.6a1 1 0 0 1 1 1v10.2L8 10.6l-4.8 3V3.4a1 1 0 0 1 1-1Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (kind === "window_action") {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2",
            y: "2.8",
            width: "12",
            height: "10.4",
            rx: "1.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M8 2.8v10.4M2 6h12",
            stroke: "currentColor",
            "stroke-width": "1.1",
          },
        },
      ]);
    }

    if (kind === "script") {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2",
            y: "2.5",
            width: "12",
            height: "11",
            rx: "2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M4.8 6l2.4 2-2.4 2M8.4 10h2.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.25",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (kind === "dictionary") {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M2.5 3.2A1.2 1.2 0 0 1 3.7 2H7.5v11.5H3.7a1.2 1.2 0 0 0-1.2 1.2V3.2ZM13.5 3.2A1.2 1.2 0 0 0 12.3 2H8.5v11.5h3.8a1.2 1.2 0 0 1 1.2 1.2V3.2Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (kind === "translation") {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M2.8 4.5h6M5.8 2.8v1.7M4 4.5c.3 2 1.4 3.8 3 5M7.5 4.5c-.5 2-1.7 3.7-3.6 4.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
          },
        },
        {
          attrs: {
            d: "M9.2 13.2l2.1-5.4 2.1 5.4m-3.6-1.6h3",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (kind === "quick_answer" || sym.includes("sparkle")) {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M8 2l1.2 3.3L12.5 6.5 9.2 7.7 8 11 6.8 7.7 3.5 6.5l3.3-1.2L8 2Z",
            fill: "currentColor",
            opacity: "0.22",
          },
        },
        {
          attrs: {
            d: "M8 2l1.2 3.3L12.5 6.5 9.2 7.7 8 11 6.8 7.7 3.5 6.5l3.3-1.2L8 2ZM12.5 10.8l.5 1.4 1.4.5-1.4.5-.5 1.4-.5-1.4-1.4-.5 1.4-.5.5-1.4Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (sym.includes("photo") || sym.includes("image")) {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2",
            y: "2.8",
            width: "12",
            height: "10.4",
            rx: "1.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          tag: "circle",
          attrs: { cx: "5.5", cy: "6.2", r: "1.1", fill: "currentColor" },
        },
        {
          attrs: {
            d: "M3 11.8l3.1-3.1 2.2 2.1 2-2.2 2.7 3.2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    if (kind === "system_action" || kind === "settings" || sym.includes("gear") || sym.includes("lock")) {
      return createSvgElement("0 0 16 16", [
        {
          attrs: {
            d: "M8 2.5l1.2 1.8 2.1-.3.6 2 1.9 1-.8 2 .8 2-1.9 1-.6 2-2.1-.3L8 13.5l-1.2-1.8-2.1.3-.6-2-1.9-1 .8-2-.8-2 1.9-1 .6-2 2.1.3L8 2.5Z",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
            "stroke-linejoin": "round",
          },
        },
        {
          tag: "circle",
          attrs: {
            cx: "8",
            cy: "8",
            r: "1.9",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.15",
          },
        },
      ]);
    }

    if (sym.includes("table") || sym.includes("sheet")) {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2.2",
            y: "2.5",
            width: "11.6",
            height: "11",
            rx: "1.6",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M2.4 6.2h11.2M2.4 9.8h11.2M6.8 6.2v7.2",
            stroke: "currentColor",
            "stroke-width": "1.1",
          },
        },
      ]);
    }

    if (kind === "command_hint") {
      return createSvgElement("0 0 16 16", [
        {
          tag: "rect",
          attrs: {
            x: "2",
            y: "2.5",
            width: "12",
            height: "11",
            rx: "2.2",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.2",
          },
        },
        {
          attrs: {
            d: "M4.8 6l2.3 2-2.3 2M8.4 10h2.8",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "1.25",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
          },
        },
      ]);
    }

    return createSvgElement("0 0 16 16", [
      {
        attrs: {
          d: "M4 2h5.2l3.3 3.3V13a1.2 1.2 0 0 1-1.2 1.2H4A1.2 1.2 0 0 1 2.8 13V3.2A1.2 1.2 0 0 1 4 2Z",
          fill: "none",
          stroke: "currentColor",
          "stroke-width": "1.2",
          "stroke-linejoin": "round",
        },
      },
      {
        attrs: {
          d: "M9 2v3.5h3.5M5.2 8.2h5.6M5.2 10.8h4",
          fill: "none",
          stroke: "currentColor",
          "stroke-width": "1.1",
          "stroke-linecap": "round",
        },
      },
    ]);
  }

  function createCloudSvg() {
    return createSvgElement("0 0 16 16", [
      {
        attrs: {
          d: "M4.5 12h7.2a2.6 2.6 0 0 0 .25-5.19 3.6 3.6 0 0 0-6.95-.93A2.75 2.75 0 0 0 4.5 12Z",
          fill: "none",
          stroke: "currentColor",
          "stroke-width": "1.2",
          "stroke-linejoin": "round",
        },
      },
    ]);
  }

  function createPopoutSvg() {
    return createSvgElement("0 0 16 16", [
      {
        attrs: {
          d: "M9.5 2.5h4v4m0-4l-5.2 5.2M6.5 4H4a1.5 1.5 0 0 0-1.5 1.5V12A1.5 1.5 0 0 0 4 13.5h6.5A1.5 1.5 0 0 0 12 12V9.5",
          fill: "none",
          stroke: "currentColor",
          "stroke-width": "1.3",
          "stroke-linecap": "round",
          "stroke-linejoin": "round",
        },
      },
    ]);
  }

  function renderHighlightedText(container, text, ranges) {
    container.textContent = "";
    const str = String(text || "");
    if (!Array.isArray(ranges) || ranges.length === 0) {
      container.textContent = str;
      return;
    }

    const normalized = [];
    for (const pair of ranges) {
      if (!Array.isArray(pair) || pair.length < 2) continue;
      const start = Math.max(0, Math.min(str.length, Number(pair[0]) || 0));
      const end = Math.max(0, Math.min(str.length, Number(pair[1]) || 0));
      if (end > start) {
        normalized.push([start, end]);
      }
    }

    if (normalized.length === 0) {
      container.textContent = str;
      return;
    }

    normalized.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    const merged = [normalized[0]];
    for (let i = 1; i < normalized.length; i++) {
      const prev = merged[merged.length - 1];
      const curr = normalized[i];
      if (curr[0] <= prev[1]) {
        prev[1] = Math.max(prev[1], curr[1]);
      } else {
        merged.push(curr);
      }
    }

    let cursor = 0;
    for (const [start, end] of merged) {
      if (start > cursor) {
        container.appendChild(document.createTextNode(str.slice(cursor, start)));
      }
      const mark = document.createElement("mark");
      mark.textContent = str.slice(start, end);
      container.appendChild(mark);
      cursor = end;
    }
    if (cursor < str.length) {
      container.appendChild(document.createTextNode(str.slice(cursor)));
    }
  }

  function renderQuickSwitchBanner() {
    const banner = state.fileDialogBanner;
    if (!banner) {
      dom.quickSwitchBanner.hidden = true;
      return;
    }
    dom.quickSwitchBanner.hidden = false;

    const isSave = String(banner.kind || "").toLowerCase() === "save";
    const kindLabel = isSave ? t("保存", "Save") : t("打开", "Open");
    const openHint = !isSave
      ? window.LumenI18n
        ? window.LumenI18n.tKey("quick_switch.open_hint")
        : t("回车或右键填入文件", "Enter or right-click to fill file")
      : "";
    dom.quickSwitchTitle.textContent = t(
      `文件弹窗快速切换 · ${banner.app_name}`,
      `Quick Switch · ${banner.app_name}`
    );
    dom.quickSwitchKind.textContent = kindLabel;
    dom.quickSwitchKind.title = openHint;
    dom.quickSwitchBanner.title = openHint;

    dom.quickSwitchPills.textContent = "";
    const folders = state.quickSwitchFolders.slice(0, 6);
    for (const folder of folders) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "qs-pill" + (folder.pinned ? " qs-pill--pinned" : "");
      btn.title = folder.path;
      if (folder.pinned) {
        const star = createSvgElement("0 0 16 16", [
          {
            attrs: {
              d: "M8 1.6l1.9 3.85 4.25.62-3.08 3 .73 4.23L8 11.3l-3.8 2 .73-4.23-3.08-3 4.25-.62L8 1.6Z",
              fill: "currentColor",
            },
          },
        ]);
        star.setAttribute("class", "qs-pill-star");
        btn.appendChild(star);
      }
      const pillLabel = document.createElement("span");
      pillLabel.textContent = folder.name;
      btn.appendChild(pillLabel);
      btn.addEventListener("click", () => {
        postToHost({ type: "quick_switch_select", path: folder.path, is_dir: true });
      });
      dom.quickSwitchPills.appendChild(btn);
    }

    const dismissLabel = t("关闭快速切换", "Dismiss Quick Switch");
    dom.quickSwitchDismiss.title = dismissLabel;
    dom.quickSwitchDismiss.setAttribute("aria-label", dismissLabel);
  }

  function renderClipboardMigrationBanner() {
    if (!dom.clipboardMigrationBanner) return;
    if (!state.clipboardMigrationPending) {
      dom.clipboardMigrationBanner.hidden = true;
      return;
    }
    dom.clipboardMigrationBanner.hidden = false;
    if (dom.clipboardMigrationText) {
      dom.clipboardMigrationText.textContent = t(
        "剪贴板历史已改为默认关闭（旧记录已保留）",
        "Clipboard history is now off by default (existing history kept)"
      );
    }
    if (dom.clipboardMigrationKeepBtn) {
      dom.clipboardMigrationKeepBtn.textContent = t("保持开启", "Keep Enabled");
    }
    if (dom.clipboardMigrationClearBtn) {
      dom.clipboardMigrationClearBtn.textContent = t("关闭并清空", "Keep Off & Clear");
    }
    if (dom.clipboardMigrationDismissBtn) {
      const dismissLabel = t("保持关闭并保留历史", "Keep Off & Keep History");
      dom.clipboardMigrationDismissBtn.title = dismissLabel;
      dom.clipboardMigrationDismissBtn.setAttribute("aria-label", dismissLabel);
    }
  }

  function computeScopeChipsSig() {
    if (!Array.isArray(state.scopeStack) || state.scopeStack.length === 0) {
      return "empty";
    }
    return state.scopeStack
      .map((c) => `${(c && c.path) || ""}\t${(c && c.name) || ""}`)
      .join("\n");
  }

  function renderScopeChips() {
    trackRender("scopeChips", computeScopeChipsSig, () => {
      dom.scopeChips.textContent = "";
      if (!Array.isArray(state.scopeStack) || state.scopeStack.length === 0) {
        dom.scopeChips.hidden = true;
        return;
      }
      dom.scopeChips.hidden = false;

      state.scopeStack.forEach((crumb, idx) => {
        if (idx > 0) {
          const sep = document.createElement("span");
          sep.className = "scope-sep";
          sep.textContent = "›";
          dom.scopeChips.appendChild(sep);
        }
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "scope-chip";
        btn.title = crumb.path;

        const nameSpan = document.createElement("span");
        nameSpan.className = "scope-chip-name";
        nameSpan.textContent = crumb.name || crumb.path;
        btn.appendChild(nameSpan);

        if (idx === state.scopeStack.length - 1) {
          const closeSpan = document.createElement("span");
          closeSpan.className = "scope-chip-close";
          closeSpan.textContent = "×";
          btn.appendChild(closeSpan);
        }

        btn.addEventListener("click", () => {
          if (idx === state.scopeStack.length - 1) {
            postToHost({ type: "pop_folder_scope" });
          } else {
            const nextStack = state.scopeStack.slice(0, idx + 1);
            state.scopeStack = nextStack;
            emitQueryChanged({ force: true });
          }
          dom.searchInput.focus();
        });

        dom.scopeChips.appendChild(btn);
      });

      dom.scopeChips.scrollLeft = dom.scopeChips.scrollWidth;
    });
  }

  function computeHeaderControlsSig() {
    const hs = state.hotkeyStatus;
    const conflict = (hs && hs.conflict) || "";
    const shortcut = conflict ? (hs && hs.shortcut) || "" : "";
    const hasScope = state.scopeStack.length > 0 ? 1 : 0;
    const hasInput = dom.searchInput && dom.searchInput.value.length > 0 ? 1 : 0;
    const hasResults = state.results.length > 0;
    const selectedRow = hasResults ? state.results[state.selectedIndex] : null;
    const canPreview = Boolean(
      selectedRow && (selectedRow.kind === "file" || selectedRow.has_preview)
    )
      ? 1
      : 0;
    return `${activeLocaleSig()}|${shortcut}|${conflict}|${hasScope}|${hasInput}|${hasResults ? 1 : 0}|${canPreview}|${isInlinePreviewOpen() ? 1 : 0}|${isContextMenuOpen() ? 1 : 0}`;
  }

  function renderHeaderControls() {
    trackRender("headerControls", computeHeaderControlsSig, () => {
      const conflict = state.hotkeyStatus && state.hotkeyStatus.conflict;
      if (conflict) {
        dom.hotkeyConflictBadge.hidden = false;
        dom.hotkeyConflictText.textContent = t("快捷键冲突", "HotKey Conflict");
        dom.hotkeyConflictBadge.title = `${state.hotkeyStatus.shortcut || ""}: ${conflict}`;
      } else {
        dom.hotkeyConflictBadge.hidden = true;
        dom.hotkeyConflictBadge.title = "";
      }

      dom.searchInput.placeholder = state.scopeStack.length > 0
        ? t("在当前目录内搜索…", "Search inside folder…")
        : t("搜索文件、应用、命令、img 搜图或计算式…", "Search files, apps, img <keywords>, or math…");

      const hasInput = dom.searchInput.value.length > 0;
      dom.clearQueryBtn.hidden = !hasInput;
      dom.clearQueryBtn.title = t("清除输入", "Clear Query");

      const hasResults = state.results.length > 0;
      const selectedRow = hasResults ? state.results[state.selectedIndex] : null;
      const canPreview = Boolean(selectedRow && (selectedRow.kind === "file" || selectedRow.has_preview));

      dom.headerPreviewBtn.hidden = !canPreview && !isInlinePreviewOpen();
      dom.headerPreviewBtn.classList.toggle("is-active", isInlinePreviewOpen());
      dom.headerPreviewLabel.textContent = t("预览", "Preview");

      dom.headerActionsBtn.hidden = !hasResults && !isContextMenuOpen();
      dom.headerActionsBtn.classList.toggle("is-active", isContextMenuOpen());
      dom.headerActionsLabel.textContent = t("动作", "Actions");
    });
  }

  function renderContextStrip() {
    const ctx = state.capturedContext;
    if (!ctx) {
      dom.contextStrip.hidden = true;
      return;
    }
    dom.contextStrip.hidden = false;

    const kindLower = String(ctx.kind || "").toLowerCase();
    const hasFiles = (Array.isArray(ctx.paths) && ctx.paths.length > 0) || kindLower.includes("file");
    let badgeText = "";
    if (hasFiles) {
      const fileCount = (Array.isArray(ctx.paths) && ctx.paths.length) || ctx.char_count || 1;
      badgeText = t(`已选 ${fileCount} 个文件`, `${fileCount} ${fileCount === 1 ? "file" : "files"}`);
    } else if (kindLower.includes("clip")) {
      const chars = ctx.char_count || (ctx.text ? ctx.text.length : String(ctx.preview || "").length);
      badgeText = t(`剪贴板 ${chars} 字`, `Clipboard · ${chars} chars`);
    } else {
      const chars = ctx.char_count || (ctx.text ? ctx.text.length : String(ctx.preview || "").length);
      badgeText = t(`已选 ${chars} 字`, `Selected · ${chars} chars`);
    }
    dom.contextBadge.textContent = badgeText;

    if (ctx.app_name) {
      dom.contextApp.hidden = false;
      dom.contextApp.textContent = ctx.app_name;
    } else {
      dom.contextApp.hidden = true;
      dom.contextApp.textContent = "";
    }

    const previewStr = String(ctx.preview || ctx.text || (Array.isArray(ctx.paths) ? ctx.paths.join(", ") : "") || "")
      .replace(/\s+/g, " ")
      .trim();
    dom.contextPreview.textContent = previewStr;
    dom.contextPreview.title = previewStr;

    const hasText = Boolean(ctx.text && String(ctx.text).trim().length > 0);
    const hasQuickBar = getContextQuickActions().length > 0;
    dom.contextTrBtn.hidden = !hasText || hasQuickBar;
    dom.contextQaBtn.hidden = !hasText || hasQuickBar;
    dom.contextTrBtn.textContent = t("翻译 tr", "Translate tr");
    dom.contextQaBtn.textContent = t("问答 qa", "Ask qa");

    const stripKey = kbLabel("panel.strip_context", "Ctrl+Shift+⌫");
    const clearTitle = stripKey
      ? t(`移除上下文 (${stripKey})`, `Strip Context (${stripKey})`)
      : t("移除上下文", "Strip Context");
    dom.contextClearBtn.title = clearTitle;
    dom.contextClearBtn.setAttribute("aria-label", clearTitle);
  }

  function computeContextQuickActionsSig() {
    if (!dom.contextQuickActions) return "none";
    const ctx = state.capturedContext;
    if (!ctx) return "none";
    const actions = getContextQuickActions();
    if (actions.length === 0) return "hidden";
    const actSig = actions
      .map((a) => `${a.id}:${a.label}:${a.shortcut || ""}:${a.primary ? 1 : 0}`)
      .join("|");
    const pathsSig = Array.isArray(ctx.paths) ? ctx.paths.join("\0") : "";
    return `${activeLocaleSig()}|${activeKbSig()}|${actSig}|${pathsSig}|${ctx.text || ""}`;
  }

  function renderContextQuickActions() {
    trackRender("contextQuickActions", computeContextQuickActionsSig, () => {
      if (!dom.contextQuickActions) return;
      const actions = getContextQuickActions();
      dom.contextQuickActions.hidden = actions.length === 0;
      if (actions.length === 0) {
        dom.contextQuickActions.textContent = "";
        return;
      }

      dom.contextQuickActions.textContent = "";
      actions.forEach((act) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "context-quick-pill" + (act.primary ? " is-primary" : "");
        btn.title = act.shortcut ? `${act.label} (${act.shortcut})` : act.label;

        const labelEl = document.createElement("span");
        labelEl.className = "context-quick-pill-label";
        labelEl.textContent = act.label;
        btn.appendChild(labelEl);

        if (act.shortcut) {
          const kbd = document.createElement("kbd");
          kbd.textContent = act.shortcut;
          btn.appendChild(kbd);
        }

        btn.addEventListener("mousedown", (ev) => ev.preventDefault());
        btn.addEventListener("click", () => act.run());
        dom.contextQuickActions.appendChild(btn);
      });
    });
  }

  function computeMultiSelectBarSig() {
    if (!dom.multiSelectBar) return "none";
    const count = state.selectedFilePaths.length;
    if (count === 0) return "0";
    const visible =
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isOnboardingVisible();
    return `${visible ? 1 : 0}|${count}|${activeLocaleSig()}|${activeKbSig()}`;
  }

  function renderMultiSelectBar() {
    trackRender("multiSelectBar", computeMultiSelectBarSig, () => {
      if (!dom.multiSelectBar) return;
      const count = state.selectedFilePaths.length;
      if (dom.resultsList) {
        dom.resultsList.classList.toggle("has-multi-select", count > 0);
      }
      const visible =
        count > 0 &&
        !isAiStreamOpen() &&
        !isScriptOutputOpen() &&
        !isScriptArgPromptOpen() &&
        !isOnboardingVisible();
      dom.multiSelectBar.hidden = !visible;
      if (!visible) return;

      dom.multiSelectCount.textContent = t(
        `已选 ${count} 项`,
        `${count} ${count === 1 ? "item" : "items"} selected`
      );
      const askAiKey = kbLabel("panel.ask_ai_selected", "Ctrl+Shift+A");
      dom.multiSelectHint.textContent = askAiKey
        ? t(
            `Ctrl/Shift+点击 或 Shift+↑↓ 多选 · ${askAiKey} 问 AI`,
            `Ctrl/Shift+Click or Shift+↑↓ · ${askAiKey} ask AI`
          )
        : t("Ctrl/Shift+点击 或 Shift+↑↓ 多选", "Ctrl/Shift+Click or Shift+↑↓");
      dom.multiSelectAskBtn.textContent = askAiKey
        ? t(`问 AI (${askAiKey})`, `Ask AI (${askAiKey})`)
        : t("问 AI", "Ask AI");
      dom.multiSelectClearBtn.textContent = t("清空", "Clear");
    });
  }

  function renderQuickTourReturnBar() {
    if (!dom.quickTourReturnBar) return;
    const show =
      typeof state.quickTourReturnStep === "number" &&
      !isOnboardingVisible();
    dom.quickTourReturnBar.hidden = !show;
    if (!show) return;
    const stepNum = state.quickTourReturnStep + 1;
    if (dom.quickTourReturnLabel) {
      dom.quickTourReturnLabel.textContent = t(
        `正在体验 30 秒速览（第 ${stepNum}/3 页）`,
        `Trying command from 30s Quick Tour (${stepNum}/3)`
      );
    }
    if (dom.quickTourReturnBtn) {
      dom.quickTourReturnBtn.textContent = t("← 返回 30 秒速览", "← Back to Quick Tour");
    }
  }

  function returnToQuickTour() {
    if (typeof state.quickTourReturnStep !== "number") return;
    const targetStep = Math.max(0, Math.min(2, state.quickTourReturnStep));
    state.quickTourReturnStep = null;
    state.quickTourOnly = true;
    state.showOnboarding = true;
    state.onboardingStep = targetStep;
    if (dom.searchInput) {
      dom.searchInput.value = "";
    }
    state.query = "";
    renderQuickTourReturnBar();
    renderOnboardingCard();
    renderResults();
    renderBrowserTabDetailPane();
  }

  function prefillFromTour(prefixText) {
    const wasQuickTourOnly = Boolean(state.quickTourOnly);
    const savedStep = Math.max(0, Math.min(2, Number(state.onboardingStep || 0)));
    state.showOnboarding = false;
    state.quickTourOnly = false;
    state.onboardingStep = 0;
    state.quickTourReturnStep = wasQuickTourOnly ? savedStep : null;
    renderOnboardingCard();
    renderQuickTourReturnBar();
    if (!wasQuickTourOnly) {
      postToHost({
        type: "complete_onboarding",
        content_folders: [
          ...(state.onboardingDocs ? ["documents"] : []),
          ...(state.onboardingDesktop ? ["desktop"] : []),
        ],
        ai_preset: state.onboardingAiPreset === "later" ? null : state.onboardingAiPreset,
      });
    }
    if (dom.searchInput && typeof prefixText === "string") {
      dom.searchInput.value = prefixText;
      dom.searchInput.focus();
      if (typeof dom.searchInput.setSelectionRange === "function") {
        try {
          dom.searchInput.setSelectionRange(prefixText.length, prefixText.length);
        } catch (_) {}
      }
      emitQueryChanged({ force: true });
    }
    renderResults();
  }

  function mkTourEl(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined && text !== null) el.textContent = String(text);
    return el;
  }

  function mkTourSvg(viewBox, className, pathSpecs) {
    const ns = "http://www.w3.org/2000/svg";
    const createSvgNode = (tag) =>
      typeof document.createElementNS === "function"
        ? document.createElementNS(ns, tag)
        : document.createElement(tag);
    const svg = createSvgNode("svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("aria-hidden", "true");
    if (className) svg.setAttribute("class", className);
    for (const spec of pathSpecs) {
      const node = createSvgNode(spec.tag || "path");
      for (const [k, v] of Object.entries(spec)) {
        if (k !== "tag") node.setAttribute(k, String(v));
      }
      svg.appendChild(node);
    }
    return svg;
  }

  function buildQuickTourVisualStage(step, globalKey, previewKey) {
    const stage = mkTourEl("div", `tour-visual-stage tour-stage--card${step + 1}`);
    stage.setAttribute("aria-hidden", "true");

    if (step === 0) {
      // Column 1: Mini Launcher Search + Multi-Select
      const launcherCol = mkTourEl("div", "tour-panel tour-panel--launcher");
      const searchBar = mkTourEl("div", "tour-mini-searchbar");
      searchBar.appendChild(
        mkTourSvg("0 0 16 16", "tour-mini-icon", [
          { tag: "circle", cx: "7", cy: "7", r: "4.4", fill: "none", stroke: "currentColor", "stroke-width": "1.5" },
          { d: "M10.4 10.4L13.8 13.8", fill: "none", stroke: "currentColor", "stroke-width": "1.5", "stroke-linecap": "round" },
        ])
      );
      const queryWrap = mkTourEl("div", "tour-typewriter-wrap");
      queryWrap.appendChild(
        mkTourEl("span", "tour-typewriter-text", t("Q4 报告 pdf", "Q4 report pdf"))
      );
      queryWrap.appendChild(mkTourEl("span", "tour-typewriter-caret", ""));
      searchBar.appendChild(queryWrap);
      searchBar.appendChild(mkTourEl("span", "tour-pill tour-pill--ok", "0.8 ms"));
      launcherCol.appendChild(searchBar);

      const rowsWrap = mkTourEl("div", "tour-mini-rows");
      const rowSpecs = [
        {
          checked: true,
          active: true,
          ext: "PDF",
          extCls: "is-pdf",
          name: t("Q4_营收分析报告.pdf", "Q4_Revenue_Report.pdf"),
          badge: previewKey,
        },
        {
          checked: true,
          active: false,
          ext: "XLS",
          extCls: "is-xls",
          name: t("Q4_指标明细表.xlsx", "Q4_Metrics_Sheet.xlsx"),
          badge: t("已选", "Sel"),
        },
        {
          checked: false,
          active: false,
          ext: "DOC",
          extCls: "is-doc",
          name: t("Q4_战略纪要.docx", "Q4_Strategy_Doc.docx"),
          badge: globalKey,
        },
      ];
      for (const r of rowSpecs) {
        const row = mkTourEl(
          "div",
          "tour-mini-row" + (r.active ? " is-active" : "") + (r.checked ? " is-checked" : "")
        );
        row.appendChild(mkTourEl("span", "tour-mini-check", r.checked ? "✓" : ""));
        row.appendChild(mkTourEl("span", `tour-ext-tag ${r.extCls}`, r.ext));
        row.appendChild(mkTourEl("span", "tour-mini-filename", r.name));
        row.appendChild(mkTourEl("kbd", "tour-mini-kbd", r.badge));
        rowsWrap.appendChild(row);
      }
      launcherCol.appendChild(rowsWrap);
      stage.appendChild(launcherCol);

      // Column 2: Inline PDF Highlight Preview (Ctrl+Y)
      const previewCol = mkTourEl("div", "tour-panel tour-panel--preview");
      const pvHead = mkTourEl("div", "tour-panel-head");
      pvHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", previewKey));
      pvHead.appendChild(mkTourEl("span", "tour-panel-title", t("内嵌预览 · P.12", "Preview · P.12")));
      pvHead.appendChild(mkTourEl("span", "tour-pill tour-pill--amber", t("3 处命中", "3 hits")));
      previewCol.appendChild(pvHead);

      const sheet = mkTourEl("div", "tour-doc-sheet");
      sheet.appendChild(mkTourEl("div", "tour-doc-line is-heading", ""));
      sheet.appendChild(mkTourEl("div", "tour-doc-line is-w85", ""));
      const hiRow = mkTourEl("div", "tour-doc-highlight");
      hiRow.appendChild(
        mkTourEl("span", "tour-doc-highlight-text", t("Q4 营收同比增长 +38.4%", "Q4 Revenue YoY +38.4%"))
      );
      sheet.appendChild(hiRow);
      sheet.appendChild(mkTourEl("div", "tour-doc-line is-w70", ""));
      const chart = mkTourEl("div", "tour-doc-chart");
      chart.appendChild(mkTourEl("span", "tour-chart-bar is-b1", ""));
      chart.appendChild(mkTourEl("span", "tour-chart-bar is-b2", ""));
      chart.appendChild(mkTourEl("span", "tour-chart-bar is-b3", ""));
      chart.appendChild(mkTourEl("span", "tour-chart-bar is-b4", ""));
      sheet.appendChild(chart);
      previewCol.appendChild(sheet);
      stage.appendChild(previewCol);

      // Column 3: Multi-File Drag-Out Drop Target (+2)
      const dropCol = mkTourEl("div", "tour-panel tour-panel--drop");
      const dropHead = mkTourEl("div", "tour-panel-head");
      dropHead.appendChild(mkTourEl("span", "tour-panel-title", t("多选直拖发送", "Multi-File Drag")));
      dropHead.appendChild(mkTourEl("span", "tour-pill tour-pill--amber", "+2"));
      dropCol.appendChild(dropHead);

      const dropZone = mkTourEl("div", "tour-dropzone-target");
      const floater = mkTourEl("div", "tour-drag-floater");
      floater.appendChild(mkTourEl("span", "tour-ext-tag is-pdf", "PDF"));
      floater.appendChild(
        mkTourEl("span", "tour-floater-name", t("Q4_营收报告 等", "Q4_Report +1"))
      );
      floater.appendChild(mkTourEl("span", "tour-drag-count", "+2"));
      dropZone.appendChild(floater);
      dropZone.appendChild(
        mkTourEl("div", "tour-dropzone-label", t("拖入微信 / 飞书 / 网页上传", "Drop into Chat or Browser"))
      );
      dropZone.appendChild(
        mkTourEl("div", "tour-dropzone-done", t("✓ 已直拖发送 2 份文件", "✓ Dropped 2 local files"))
      );
      dropCol.appendChild(dropZone);
      stage.appendChild(dropCol);
      return stage;
    }

    if (step === 1) {
      // Panel 1: win 21 / win swap smart tiling
      const winCol = mkTourEl("div", "tour-panel tour-panel--tiling");
      const winHead = mkTourEl("div", "tour-panel-head");
      winHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", "win 21"));
      winHead.appendChild(mkTourEl("kbd", "tour-mini-kbd", "win swap"));
      winHead.appendChild(mkTourEl("span", "tour-panel-title", t("比例分屏", "2:1 Split")));
      winCol.appendChild(winHead);

      const monitor = mkTourEl("div", "tour-monitor-stage");
      const tileA = mkTourEl("div", "tour-win-tile tour-win-tile--a");
      tileA.appendChild(mkTourEl("div", "tour-win-bar", "VS Code · 67%"));
      tileA.appendChild(mkTourEl("div", "tour-doc-line is-w85", ""));
      tileA.appendChild(mkTourEl("div", "tour-doc-line is-w70", ""));
      tileA.appendChild(mkTourEl("div", "tour-doc-line is-w90", ""));
      const swapDivider = mkTourEl("div", "tour-win-swap-col");
      swapDivider.appendChild(mkTourEl("span", "tour-win-swap-badge", "⇄"));
      const tileB = mkTourEl("div", "tour-win-tile tour-win-tile--b");
      tileB.appendChild(mkTourEl("div", "tour-win-bar", t("文档 · 33%", "Docs · 33%")));
      tileB.appendChild(mkTourEl("div", "tour-doc-line is-w85", ""));
      tileB.appendChild(mkTourEl("div", "tour-doc-line is-w60", ""));
      monitor.appendChild(tileA);
      monitor.appendChild(swapDivider);
      monitor.appendChild(tileB);
      winCol.appendChild(monitor);
      stage.appendChild(winCol);

      // Panel 2: tab github zero-extension browser tabs
      const tabCol = mkTourEl("div", "tour-panel tour-panel--tabs");
      const tabHead = mkTourEl("div", "tour-panel-head");
      tabHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", "tab github"));
      tabHead.appendChild(mkTourEl("span", "tour-pill tour-pill--ok", t("免扩展", "0-Ext")));
      tabCol.appendChild(tabHead);

      const tabList = mkTourEl("div", "tour-tab-list");
      const tabItems = [
        { browser: "Edge", title: "PR #169 · Quick Tour", active: true },
        { browser: "Chrome", title: "Win32 UIA Reference", active: false },
        { browser: "Firefox", title: "v0.16 Release Notes", active: false },
      ];
      for (const item of tabItems) {
        const row = mkTourEl("div", "tour-tab-row" + (item.active ? " is-active" : ""));
        row.appendChild(mkTourEl("span", "tour-browser-tag", item.browser));
        row.appendChild(mkTourEl("span", "tour-tab-title", item.title));
        if (item.active) {
          row.appendChild(mkTourEl("span", "tour-tab-enter", "↵"));
        }
        tabList.appendChild(row);
      }
      tabCol.appendChild(tabList);
      tabCol.appendChild(
        mkTourEl(
          "div",
          "tour-panel-foot",
          t("原生 Win32 UIA · 自动跳过无痕窗", "Native Win32 UIA · Skips Incognito")
        )
      );
      stage.appendChild(tabCol);

      // Panel 3: cb screenshot offline OCR + 90s expiry shield
      const cbCol = mkTourEl("div", "tour-panel tour-panel--ocr");
      const cbHead = mkTourEl("div", "tour-panel-head");
      cbHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", "cb"));
      cbHead.appendChild(mkTourEl("span", "tour-panel-title", t("截图离线 OCR", "Offline Image OCR")));
      cbCol.appendChild(cbHead);

      const ocrBox = mkTourEl("div", "tour-ocr-box");
      ocrBox.appendChild(mkTourEl("div", "tour-ocr-caption", t("截图 · 登录验证码", "Screenshot · Login OTP")));
      ocrBox.appendChild(mkTourEl("div", "tour-ocr-code", "839 201"));
      ocrBox.appendChild(mkTourEl("div", "tour-ocr-beam", ""));
      cbCol.appendChild(ocrBox);

      const cbFoot = mkTourEl("div", "tour-ocr-badges");
      cbFoot.appendChild(mkTourEl("span", "tour-pill tour-pill--amber", t("✓ 提取复制", "✓ OCR Copied")));
      cbFoot.appendChild(mkTourEl("span", "tour-pill tour-pill--ok", t("🛡 90s 自动过期", "🛡 90s Expiry")));
      cbCol.appendChild(cbFoot);
      stage.appendChild(cbCol);
      return stage;
    }

    // Step 2 (Card 3): img 鹿 2x3 offline photo grid + Tab/qa cited AI + ? 5-category palette
    const imgCol = mkTourEl("div", "tour-panel tour-panel--photos");
    const imgHead = mkTourEl("div", "tour-panel-head");
    imgHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", t("img 鹿", "img deer")));
    imgHead.appendChild(mkTourEl("span", "tour-pill tour-pill--ok", t("离线 · 15ms", "Offline · 15ms")));
    imgCol.appendChild(imgHead);

    const photoGrid = mkTourEl("div", "tour-photo-grid");
    const tiles = [
      { cls: "is-hit is-scene-deer", score: "98%", deer: true },
      { cls: "is-scene-forest", score: "93%", deer: false },
      { cls: "is-scene-ridge", score: "88%", deer: false },
      { cls: "is-scene-meadow", score: "", deer: false },
      { cls: "is-scene-lake", score: "", deer: false },
      { cls: "is-scene-snow", score: "", deer: false },
    ];
    for (const tile of tiles) {
      const cell = mkTourEl("div", `tour-photo-cell ${tile.cls}`);
      if (tile.deer) {
        cell.appendChild(
          mkTourSvg("0 0 32 24", "tour-deer-svg", [
            { tag: "circle", cx: "24", cy: "6", r: "2.4", fill: "currentColor", opacity: "0.45" },
            {
              d: "M9 19l2-5 5-2 3-4 2-3m-2 3l3-1m-5-2l-1-3m-2 10l-1 7m5-6l2 6",
              fill: "none",
              stroke: "currentColor",
              "stroke-width": "1.7",
              "stroke-linecap": "round",
              "stroke-linejoin": "round",
            },
          ])
        );
      } else {
        cell.appendChild(
          mkTourSvg("0 0 32 24", "tour-scene-svg", [
            { d: "M2 20L11 10l6 6 5-4 8 8H2Z", fill: "currentColor", opacity: "0.34" },
          ])
        );
      }
      if (tile.score) {
        cell.appendChild(mkTourEl("span", "tour-photo-score", tile.score));
      }
      photoGrid.appendChild(cell);
    }
    imgCol.appendChild(photoGrid);
    stage.appendChild(imgCol);

    // Panel 2: Tab + qa cited folder AI Q&A
    const qaCol = mkTourEl("div", "tour-panel tour-panel--qa");
    const qaHead = mkTourEl("div", "tour-panel-head");
    qaHead.appendChild(mkTourEl("span", "tour-scope-chip", "📁 Finance"));
    qaHead.appendChild(mkTourEl("kbd", "tour-mini-kbd", "Tab"));
    qaHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", "qa"));
    qaCol.appendChild(qaHead);

    const qaCard = mkTourEl("div", "tour-qa-box");
    qaCard.appendChild(
      mkTourEl("div", "tour-qa-question", t("问：Q4 毛利率变化原因？", "Q: What drove Q4 margin?"))
    );
    const qaAns = mkTourEl("div", "tour-qa-answer");
    qaAns.appendChild(
      mkTourEl(
        "span",
        "tour-qa-text",
        t("规模效应带动毛利率提升 +4.2% ", "Cloud scale lifted gross margin +4.2% ")
      )
    );
    qaAns.appendChild(mkTourEl("span", "tour-cite-pill", "[1] P.12"));
    qaAns.appendChild(mkTourEl("span", "tour-cite-pill is-secondary", "[2] P.19"));
    qaCard.appendChild(qaAns);
    qaCard.appendChild(
      mkTourEl("div", "tour-qa-foot", t("点击引用直达本地 PDF 原文页", "Click citation to open cited page"))
    );
    qaCol.appendChild(qaCard);
    stage.appendChild(qaCol);

    // Panel 3: ? 5-category command palette
    const palCol = mkTourEl("div", "tour-panel tour-panel--palette");
    const palHead = mkTourEl("div", "tour-panel-head");
    palHead.appendChild(mkTourEl("kbd", "tour-mini-kbd is-accent", "?"));
    palHead.appendChild(mkTourEl("span", "tour-panel-title", t("5 大分类速查", "5 Categories")));
    palCol.appendChild(palHead);

    const catList = mkTourEl("div", "tour-cat-list");
    const cats = [
      { name: t("搜索与筛选", "Search & Filter"), hint: "ext:pdf" },
      { name: t("窗口比例分屏", "Window Tiling"), hint: "win 21" },
      { name: t("浏览器标签页", "Browser Tabs"), hint: "tab" },
      { name: t("剪贴板与短语", "Clipboard & OCR"), hint: "cb" },
      { name: t("离线搜图与 AI", "Image & Cited AI"), hint: "img / qa" },
    ];
    cats.forEach((cat, idx) => {
      const row = mkTourEl("div", `tour-cat-row is-cat-${idx + 1}`);
      row.appendChild(mkTourEl("span", "tour-cat-dot", ""));
      row.appendChild(mkTourEl("span", "tour-cat-name", cat.name));
      row.appendChild(mkTourEl("kbd", "tour-cat-kbd", cat.hint));
      catList.appendChild(row);
    });
    palCol.appendChild(catList);
    stage.appendChild(palCol);
    return stage;
  }

  function buildQuickTourTakeawaysNode(tiles) {
    const grid = mkTourEl("div", "tour-takeaway-grid");
    for (const item of tiles) {
      const card = mkTourEl("div", "tour-takeaway-tile");
      const top = mkTourEl("div", "tour-takeaway-top");
      const keysWrap = mkTourEl("div", "tour-takeaway-keys");
      for (const k of item.keys) {
        keysWrap.appendChild(mkTourEl("kbd", "onboarding-tour-kbd", k));
      }
      top.appendChild(keysWrap);
      if (item.prefill) {
        const tryBtn = mkTourEl("button", "tour-try-btn", t("试一试 →", "Try →"));
        tryBtn.type = "button";
        tryBtn.dataset.tourPrefill = item.prefill;
        tryBtn.addEventListener("click", () => {
          prefillFromTour(item.prefill);
        });
        top.appendChild(tryBtn);
      }
      card.appendChild(top);
      card.appendChild(mkTourEl("div", "tour-takeaway-title", item.title));
      card.appendChild(mkTourEl("div", "tour-takeaway-desc", item.desc));
      grid.appendChild(card);
    }
    return grid;
  }

  function buildQuickTourChipsNode(items) {
    const wrap = document.createElement("div");
    wrap.className = "onboarding-tour-grid";
    for (const item of items) {
      const chip = document.createElement(item.prefill ? "button" : "div");
      if (item.prefill) {
        chip.type = "button";
        chip.className = "onboarding-tour-chip is-clickable";
        chip.dataset.tourPrefill = item.prefill;
        chip.addEventListener("click", () => {
          prefillFromTour(item.prefill);
        });
      } else {
        chip.className = "onboarding-tour-chip";
      }
      const kbd = document.createElement("kbd");
      kbd.className = "onboarding-tour-kbd";
      kbd.textContent = item.key;
      const label = document.createElement("span");
      label.className = "onboarding-tour-label";
      label.textContent = item.desc;
      chip.appendChild(kbd);
      chip.appendChild(label);
      wrap.appendChild(chip);
    }
    return wrap;
  }

  function finishOnboarding(skipped) {
    if (state.quickTourOnly) {
      state.showOnboarding = false;
      state.quickTourOnly = false;
      state.onboardingStep = 0;
      renderOnboardingCard();
      renderResults();
      postToHost({ type: "dismiss_card" });
      focusSearchInputIfEligible();
      return;
    }
    const folders = [];
    if (!skipped) {
      if (state.onboardingDocs) folders.push("documents");
      if (state.onboardingDesktop) folders.push("desktop");
    }
    const aiPreset = skipped || state.onboardingAiPreset === "later" ? null : state.onboardingAiPreset;
    state.showOnboarding = false;
    state.quickTourOnly = false;
    state.onboardingStep = 0;
    renderOnboardingCard();
    renderResults();
    postToHost({
      type: "complete_onboarding",
      content_folders: folders,
      ai_preset: aiPreset,
    });
  }

  function computeOnboardingCardSig() {
    if (!dom.onboardingCard) return "none";
    if (!isOnboardingVisible()) return "hidden";
    const hs = state.hotkeyStatus || {};
    return `${activeLocaleSig()}|${activeKbSig()}|${state.quickTourOnly ? 1 : 0}|${state.onboardingStep || 0}|${hs.active ? 1 : 0}|${hs.shortcut || ""}|${hs.conflict || ""}|${state.onboardingDocs ? 1 : 0}|${state.onboardingDesktop ? 1 : 0}|${state.onboardingAiPreset || ""}`;
  }

  function renderOnboardingCard() {
    trackRender("onboardingCard", computeOnboardingCardSig, () => {
      if (!dom.onboardingCard) return;
      const visible = isOnboardingVisible();
      dom.onboardingCard.hidden = !visible;
      dom.onboardingCard.classList.toggle("is-quick-tour", Boolean(visible && state.quickTourOnly));
      if (!visible) return;

      const step = Math.max(0, Math.min(2, state.onboardingStep || 0));
      state.onboardingStep = step;
      const hs = state.hotkeyStatus || {};
      const globalKey = hs.shortcut || "Alt+Space";
      const previewKey = kbLabel("panel.toggle_inline_preview", "Ctrl+Y") || "Ctrl+Y";
      const tourTitle = tKeyWithFallback(
        "onboarding.tour_title",
        "30 秒核心效率速览",
        "30-Second Quick Tour"
      );

      dom.onboardingStepBadge.textContent = state.quickTourOnly
        ? `${tourTitle} ${step + 1}/3`
        : t(`快速上手 ${step + 1}/3`, `Setup ${step + 1}/3`);
      dom.onboardingSkipBtn.textContent = state.quickTourOnly
        ? t("关闭 Esc", "Close Esc")
        : t("跳过", "Skip");
      dom.onboardingBackBtn.hidden = step === 0;
      dom.onboardingBackBtn.textContent = state.quickTourOnly
        ? t("← 上一页", "← Back")
        : t("上一步", "Back");
      dom.onboardingNextBtn.textContent =
        step < 2
          ? state.quickTourOnly
            ? t("下一页 →", "Next →")
            : t("下一步", "Next")
          : state.quickTourOnly
            ? t("立即体验", "Start Using")
            : t("开始使用", "Get Started");

      dom.onboardingBody.textContent = "";

      if (state.quickTourOnly) {
        const curLocale =
          window.LumenI18n && typeof window.LumenI18n.getLocale === "function"
            ? window.LumenI18n.getLocale()
            : "";
        const useRichBilingualTitle = !curLocale || curLocale === "zh-Hans" || curLocale === "en";
        if (step === 0) {
          dom.onboardingTitle.textContent = useRichBilingualTitle
            ? t(
                "毫秒全盘检索 · 即时预览 · 多选直拖",
                "Millisecond Search · Instant Preview · Multi-File Drag"
              )
            : tKeyWithFallback(
                "onboarding.tour_card1_title",
                "毫秒全盘检索 · 即时预览 · 多选直拖",
                "Millisecond Search · Instant Preview · Multi-File Drag"
              );
          dom.onboardingSubtitle.textContent = t(
            "任意窗口秒呼出检索文件名与正文，免打开大型软件直接高亮预览 PDF / Office，勾选多份文件一把拖进聊天或浏览器。",
            "Summon anywhere for instant filename & full-text hits, preview PDF/Office inline without heavy apps, and drag multiple files straight into chat or browser."
          );
          dom.onboardingBody.appendChild(buildQuickTourVisualStage(0, globalKey, previewKey));
          dom.onboardingBody.appendChild(
            buildQuickTourTakeawaysNode([
              {
                keys: [globalKey, "Tab"],
                title: t("毫秒全盘检索", "Millisecond Search"),
                desc: t("文件名与正文同搜，Tab 秒进子目录", "Filename + full-text hits, Tab to scope folder"),
                prefill: "kind:doc ",
              },
              {
                keys: [previewKey, "Space"],
                title: t("免打开高亮预览", "Zero-Wait Preview"),
                desc: t("内嵌直达 PDF / Office / 代码命中页", "Jump straight to matched PDF, Office & code pages"),
                prefill: "ext:pdf ",
              },
              {
                keys: ["Ctrl+Click"],
                title: t("多选直拖发送", "Multi-File Drag-Out"),
                desc: t("勾选多份文件或图片直接拖入外部窗口", "Multi-select files or images & drag into any app"),
                prefill: "modified:7d ",
              },
            ])
          );
        } else if (step === 1) {
          dom.onboardingTitle.textContent = useRichBilingualTitle
            ? t(
                "智能比例分屏 · 浏览器标签页 · 离线 OCR 剪贴板",
                "Smart Window Tiling · Browser Tabs · Offline OCR Clipboard"
              )
            : tKeyWithFallback(
                "onboarding.tour_card2_title",
                "智能比例分屏 · 浏览器标签页 · 离线 OCR 剪贴板",
                "Smart Window Tiling · Browser Tabs · Offline OCR Clipboard"
              );
          dom.onboardingSubtitle.textContent = t(
            "一行指令完成 2:1 比例分屏与双窗互换，零扩展原生直连浏览器秒切标签页，截图离线 OCR 提取文字且验证码 90 秒自动过期。",
            "Snap windows into a 2:1 split & swap sides, switch open browser tabs with zero extensions, and run offline screenshot OCR with 90s OTP auto-expiry."
          );
          dom.onboardingBody.appendChild(buildQuickTourVisualStage(1, globalKey, previewKey));
          dom.onboardingBody.appendChild(
            buildQuickTourTakeawaysNode([
              {
                keys: ["win 21", "win swap"],
                title: t("智能比例分屏与互换", "2:1 Tiling & Swap"),
                desc: t("黄金 2:1 / 左右半屏 / 双窗位置互换", "Snap 2:1 ratio, halves, or swap two windows"),
                prefill: "win 21",
              },
              {
                keys: ["tab "],
                title: t("免扩展浏览器标签页", "Zero-Extension Tabs"),
                desc: t("原生直连 Edge / Chrome / Firefox，跳过无痕窗", "Native Edge/Chrome/Firefox tabs, skips incognito"),
                prefill: "tab ",
              },
              {
                keys: ["cb "],
                title: t("离线 OCR 剪贴板 + 90s 盾", "Offline OCR & 90s Shield"),
                desc: t("截图提取文字，敏感验证码 90 秒自动清除", "Extract screenshot text; OTPs auto-expire in 90s"),
                prefill: "cb ",
              },
            ])
          );
        } else {
          dom.onboardingTitle.textContent = useRichBilingualTitle
            ? t(
                "离线以文搜图 · 目录 AI 问答 · 分类命令面板",
                "Offline Photo Search · Cited Folder AI · Command Palette"
              )
            : tKeyWithFallback(
                "onboarding.tour_card3_title",
                "离线以文搜图 · 目录 AI 问答 · 分类命令面板",
                "Offline Photo Search · Cited Folder AI · Command Palette"
              );
          dom.onboardingSubtitle.textContent = t(
            "用自然语言本机离线找照片（全程不出本机），锁定目录做带页码引用的文档 AI 问答，随时输入 ? 浏览 5 大分类指令。",
            "Search local photos completely offline by scene description, scope folders for page-cited AI Q&A, or type ? anytime for all 5 command categories."
          );
          dom.onboardingBody.appendChild(buildQuickTourVisualStage(2, globalKey, previewKey));
          dom.onboardingBody.appendChild(
            buildQuickTourTakeawaysNode([
              {
                keys: ["img "],
                title: t("本机离线以文搜图", "Offline Photo Search"),
                desc: t("输入画面描述毫秒搜图，照片不出本机", "Find local photos by description 100% offline"),
                prefill: "img ",
              },
              {
                keys: ["Tab", "qa "],
                title: t("带引用目录 AI 问答", "Cited Folder AI Q&A"),
                desc: t("基于本地文档回答并附可点击页码 [1] P.12", "Cited answers across local docs with [1] P.12 links"),
                prefill: "qa ",
              },
              {
                keys: ["?"],
                title: t("5 大分类命令面板", "5-Category Palette"),
                desc: t("搜索、分屏、标签页、剪贴板、AI 一屏速查", "Browse all search, tiling, tab, clipboard & AI commands"),
                prefill: "?",
              },
            ])
          );
        }
      } else if (step === 0) {
        const hasConflict = Boolean(hs.conflict);
        const isActive = Boolean(hs.active && !hasConflict);
        if (hasConflict) {
          dom.onboardingTitle.textContent = t("快捷键冲突，需调整", "Hotkey Conflict Detected");
          dom.onboardingSubtitle.textContent = t(
            `当前快捷键与系统或其他应用冲突（${hs.conflict}），请修改为未占用的组合键。`,
            `Your hotkey conflicts with another app (${hs.conflict}). Choose an available shortcut in Settings.`
          );
        } else if (!isActive) {
          dom.onboardingTitle.textContent = t("全局快捷键未激活", "Global Hotkey Inactive");
          dom.onboardingSubtitle.textContent = t(
            "当前未注册全局呼出快捷键，请在设置中录制一个快捷键以便随时唤醒 Lumen。",
            "No global hotkey is currently registered. Record a shortcut in Settings to summon Lumen anytime."
          );
        } else {
          dom.onboardingTitle.textContent = t("全局快捷键已就绪", "Global Hotkey Ready");
          dom.onboardingSubtitle.textContent = t(
            "在任意窗口按下快捷键，随时搜文件、看预览、划词翻译或直接提问 AI。",
            "Press your hotkey from any app to search files, preview docs, translate selection, or ask AI."
          );
        }

        const row = document.createElement("div");
        row.className = "onboarding-hotkey-row";

        const keyPill = document.createElement("kbd");
        keyPill.className = "onboarding-hotkey-kbd";
        keyPill.textContent = globalKey;
        row.appendChild(keyPill);

        const status = document.createElement("span");
        status.className = "onboarding-status-pill" + (isActive ? " is-ok" : " is-warn");
        status.textContent = hasConflict
          ? t("已被占用，建议修改", "Conflict — change recommended")
          : isActive
            ? t("已激活并可随时呼出", "Active and ready")
            : t("未激活，点击下方修改", "Inactive — configure shortcut");
        row.appendChild(status);

        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "panel-btn" + (isActive ? "" : " panel-btn-primary");
        editBtn.textContent = t("修改快捷键", "Change Hotkey");
        editBtn.addEventListener("click", () => {
          postToHost({ type: "open_settings", tab: "general-hotkey" });
        });
        row.appendChild(editBtn);

        dom.onboardingBody.appendChild(row);
        dom.onboardingBody.appendChild(
          buildQuickTourChipsNode([
            { key: globalKey, desc: t("全局呼出", "Summon") },
            { key: previewKey, desc: t("即时预览", "Preview") },
            { key: "Tab", desc: t("进目录/补全", "Scope/Complete") },
            { key: "win 21", desc: t("2:1 分屏", "2:1 Split"), prefill: "win 21" },
            { key: "?", desc: t("命令面板", "Commands"), prefill: "?" },
          ])
        );
      } else if (step === 1) {
        dom.onboardingTitle.textContent = t("选择文档全文索引目录", "Choose Content Index Folders");
        dom.onboardingSubtitle.textContent = t(
          "完成后将自动提取所选目录内 PDF、Office 和 Markdown 正文并实时更新（无需 AI 模型即可全文搜关键词；模糊语义搜索可在后续设置中按需开启）。",
          "Automatically extracts full text from PDF, Office, and Markdown files in these folders with live updates (zero AI models required for keyword search; optional semantic search can be enabled later in Settings)."
        );

        const grid = document.createElement("div");
        grid.className = "onboarding-choice-grid";

        const folderOptions = [
          {
            key: "onboardingDocs",
            title: t("文档 (Documents)", "Documents"),
            desc: t("合同、方案、笔记与学习资料", "Docs, notes, reports & PDFs"),
          },
          {
            key: "onboardingDesktop",
            title: t("桌面 (Desktop)", "Desktop"),
            desc: t("日常临时文件与高频参考文档", "Active working files on Desktop"),
          },
        ];

        folderOptions.forEach((opt) => {
          const card = document.createElement("label");
          card.className = "onboarding-option-card" + (state[opt.key] ? " is-selected" : "");
          const input = document.createElement("input");
          input.type = "checkbox";
          input.checked = Boolean(state[opt.key]);
          input.addEventListener("change", () => {
            state[opt.key] = input.checked;
            renderOnboardingCard();
          });
          const textWrap = document.createElement("div");
          textWrap.className = "onboarding-option-text";
          const title = document.createElement("div");
          title.className = "onboarding-option-title";
          title.textContent = opt.title;
          const desc = document.createElement("div");
          desc.className = "onboarding-option-desc";
          desc.textContent = opt.desc;
          textWrap.appendChild(title);
          textWrap.appendChild(desc);
          card.appendChild(input);
          card.appendChild(textWrap);
          grid.appendChild(card);
        });

        dom.onboardingBody.appendChild(grid);
      } else {
        dom.onboardingTitle.textContent = t("AI 助手快速预设（可选）", "AI Assistant Preset (Optional)");
        dom.onboardingSubtitle.textContent = t(
          "可直接按自然语言提问，也可稍后在设置中接入云端 API 或本地大模型。",
          "Ask natural questions directly, or pick a local model preset now and customize later in Settings."
        );

        const grid = document.createElement("div");
        grid.className = "onboarding-preset-row";

        const presets = [
          {
            id: "later",
            title: t("稍后在设置中配置", "Configure Later"),
            desc: t("仅启用本地极速检索与预览", "Fast local search & preview first"),
          },
          {
            id: "ollama",
            title: "Ollama",
            desc: "127.0.0.1:11434 · qwen2.5:7b",
          },
          {
            id: "omlx",
            title: "oMLX",
            desc: "127.0.0.1:8000 · default",
          },
        ];

        presets.forEach((p) => {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className =
            "onboarding-preset-btn" + (state.onboardingAiPreset === p.id ? " is-selected" : "");
          const title = document.createElement("span");
          title.className = "onboarding-option-title";
          title.textContent = p.title;
          const desc = document.createElement("span");
          desc.className = "onboarding-option-desc";
          desc.textContent = p.desc;
          btn.appendChild(title);
          btn.appendChild(desc);
          btn.addEventListener("click", () => {
            state.onboardingAiPreset = p.id;
            renderOnboardingCard();
          });
          grid.appendChild(btn);
        });

        dom.onboardingBody.appendChild(grid);
      }

      dom.onboardingDots.textContent = "";
      for (let i = 0; i < 3; i++) {
        const dot = document.createElement(state.quickTourOnly ? "button" : "span");
        if (state.quickTourOnly) {
          dot.type = "button";
          dot.dataset.tourStep = String(i);
          dot.addEventListener("click", () => {
            state.onboardingStep = i;
            renderOnboardingCard();
          });
        }
        dot.className = "onboarding-dot" + (i === step ? " is-active" : "");
        dom.onboardingDots.appendChild(dot);
      }
    });
  }

  function computePinnedSnippetsSig() {
    const emptyQuery = dom.searchInput.value.trim() === "" && state.scopeStack.length === 0;
    const visible =
      emptyQuery &&
      state.results.length === 0 &&
      !isOnboardingVisible() &&
      !isLocalQuickSwitchMode() &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      Array.isArray(state.pinnedSnippets) &&
      state.pinnedSnippets.length > 0;
    if (!visible) return "hidden";
    return `${activeLocaleSig()}|${state.pinnedSnippets
      .map((s) => `${s.id || ""}\t${s.alias || ""}\t${s.title || ""}\t${s.content || ""}`)
      .join("\n")}`;
  }

  function renderPinnedSnippets() {
    trackRender("pinnedSnippets", computePinnedSnippetsSig, () => {
      const emptyQuery = dom.searchInput.value.trim() === "" && state.scopeStack.length === 0;
      const visible =
        emptyQuery &&
        state.results.length === 0 &&
        !isOnboardingVisible() &&
        !isLocalQuickSwitchMode() &&
        !isAiStreamOpen() &&
        !isScriptOutputOpen() &&
        !isScriptArgPromptOpen() &&
        Array.isArray(state.pinnedSnippets) &&
        state.pinnedSnippets.length > 0;

      dom.pinnedSnippets.hidden = !visible;
      if (!visible) return;

      dom.pinnedSnippetsLabel.textContent = t("常用短语", "Snippets");
      dom.pinnedSnippetsList.textContent = "";

      for (const snip of state.pinnedSnippets) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "snippet-chip";
        btn.setAttribute("role", "listitem");
        btn.title = snip.content || snip.title || snip.alias || "";

        if (snip.alias) {
          const aliasEl = document.createElement("span");
          aliasEl.className = "snippet-chip-alias";
          aliasEl.textContent = snip.alias;
          btn.appendChild(aliasEl);
        }

        const titleEl = document.createElement("span");
        titleEl.className = "snippet-chip-title";
        const fallbackTitle = String(snip.content || "").split(/\r?\n/)[0] || snip.alias || "";
        titleEl.textContent = snip.title || fallbackTitle;
        btn.appendChild(titleEl);

        btn.addEventListener("click", () => {
          postToHost({
            type: "run_context_action",
            action_id: "activate_snippet",
            path: snip.id,
          });
        });

        dom.pinnedSnippetsList.appendChild(btn);
      }
    });
  }

  function createResultRowNode(row, index, selected, isQuickSwitchSynth) {
    const iconUri = sanitizeIconUri(row.icon_data_uri);
    const isClipImg = isClipboardImageRow(row, iconUri);
    const isClipFiles = isClipboardFilesRow(row);

    const selectableFile = !isQuickSwitchSynth && isSelectableFileRow(row);
    const isMultiSelected = selectableFile && hasSelectedFilePath(row.path);
    const isClipMultiRow =
      !isQuickSwitchSynth &&
      state.panelMode === "clipboard" &&
      state.clipboardMultiSelect &&
      row.kind === "clipboard_item";
    const clipRowId = isClipMultiRow ? getClipboardIdForRow(row) : "";
    const clipOrderIdx = isClipMultiRow ? state.clipboardSelectedIds.indexOf(clipRowId) : -1;
    if (
      !isQuickSwitchSynth &&
      state.panelMode === "clipboard" &&
      state.clipboardSelectedIds.length > 1 &&
      row.kind === "clipboard_item"
    ) {
      selected = state.clipboardSelectedIds.includes(getClipboardIdForRow(row));
    }

    const el = document.createElement("div");
    const isClipRow = !isQuickSwitchSynth && row.kind === "clipboard_item";
    const clipItemForRow = isClipRow ? getClipboardItemForRow(row) : null;
    const cbSourceIconUri = clipItemForRow ? sanitizeIconUri(clipItemForRow.source_app_icon) : null;
    const cbSourceLabel =
      clipItemForRow && clipItemForRow.source_app ? String(clipItemForRow.source_app) : "";

    el.className = "result-row" +
      (isClipRow ? " is-clipboard-row" : "") +
      (row.has_preview && row.snippet ? " is-preview-row" : "") +
      (isClipImg ? " is-clipboard-image" : "") +
      (isClipFiles ? " is-clipboard-files" : "") +
      (isMultiSelected ? " is-multi-selected" : "") +
      (clipOrderIdx >= 0 ? " is-clip-multi-selected" : "") +
      (selected ? " is-selected" : "");
    el.setAttribute("role", "option");
    el.setAttribute("aria-selected", selected ? "true" : "false");
    el.dataset.index = String(index);
    if (selectableFile) {
      el.dataset.filePath = String(row.path);
    }
    if (row.id !== undefined && row.id !== null) {
      el.dataset.rowId = String(row.id);
    }

    if (isClipMultiRow) {
      const clipCheck = document.createElement("button");
      clipCheck.type = "button";
      clipCheck.className = "clip-check-badge" + (clipOrderIdx >= 0 ? " is-checked" : "");
      clipCheck.textContent = clipOrderIdx >= 0 ? String(clipOrderIdx + 1) : "";
      clipCheck.setAttribute("aria-pressed", clipOrderIdx >= 0 ? "true" : "false");
      clipCheck.setAttribute(
        "aria-label",
        clipOrderIdx >= 0
          ? t(`已选择第 ${clipOrderIdx + 1} 项`, `Selected #${clipOrderIdx + 1}`)
          : t("选择剪贴板条目", "Select clipboard item")
      );
      clipCheck.addEventListener("mousedown", (ev) => ev.preventDefault());
      clipCheck.addEventListener("click", (ev) => {
        ev.stopPropagation();
        toggleClipboardSelectedId(clipRowId);
      });
      el.appendChild(clipCheck);
    }

    const iconWrap = document.createElement("div");
    if (isClipRow) {
      iconWrap.className = "row-icon row-icon--cb-source";
      if (cbSourceLabel) {
        iconWrap.title = cbSourceLabel;
      }
      if (cbSourceIconUri) {
        iconWrap.classList.add("has-img");
        const srcImg = document.createElement("img");
        srcImg.className = "row-icon-img row-icon-img--cb-source";
        srcImg.draggable = false;
        srcImg.src = cbSourceIconUri;
        srcImg.alt = "";
        iconWrap.appendChild(srcImg);
      } else {
        iconWrap.appendChild(createGlyphForRow(row));
      }
      el.appendChild(iconWrap);

      if (isClipImg && iconUri) {
        const thumbWrap = document.createElement("div");
        thumbWrap.className = "cb-row-inline-thumb";
        const thumbImg = document.createElement("img");
        thumbImg.className = "cb-row-inline-thumb-img";
        thumbImg.draggable = false;
        thumbImg.src = iconUri;
        thumbImg.alt = "";
        thumbWrap.appendChild(thumbImg);
        el.appendChild(thumbWrap);
      }
    } else {
      iconWrap.className = "row-icon" +
        (row.kind === "settings" ? " row-icon--settings" : "") +
        (row.kind === "command_hint" ? " row-icon--cmd" : "") +
        (isClipImg ? " row-icon--thumb" : "");
      if (iconUri) {
        iconWrap.classList.add("has-img");
        const img = document.createElement("img");
        img.className = "row-icon-img" + (isClipImg ? " row-icon-img--thumb" : "");
        img.draggable = false;
        img.src = iconUri;
        img.alt = "";
        iconWrap.appendChild(img);
      } else {
        iconWrap.appendChild(createGlyphForRow(row));
      }
      el.appendChild(iconWrap);
    }

    const content = document.createElement("div");
    content.className = "row-content";

    const top = document.createElement("div");
    top.className = "row-top";
    const titleEl = document.createElement("div");
    titleEl.className = "row-title";
    renderHighlightedText(titleEl, row.title, row.highlight_ranges);
    top.appendChild(titleEl);
    content.appendChild(top);

    const hasBodySnippet = Boolean(row.has_preview && row.snippet);
    const clipRowItem =
      !isQuickSwitchSynth && row.kind === "clipboard_item"
        ? getClipboardItemForRow(row)
        : null;
    if (hasBodySnippet) {
      const snipEl = document.createElement("div");
      snipEl.className = "row-snippet";
      const pageNum = Number(row.pdf_page);
      const pagePrefix =
        Number.isInteger(pageNum) && pageNum > 0
          ? t(`第 ${pageNum} 页 · `, `Page ${pageNum} · `)
          : "";
      snipEl.textContent = pagePrefix + row.snippet;
      snipEl.title = snipEl.textContent;
      content.appendChild(snipEl);
    } else if (clipRowItem && clipRowItem.match_excerpt) {
      const snipEl = document.createElement("div");
      snipEl.className = "row-snippet row-snippet--clipboard";
      snipEl.textContent = String(clipRowItem.match_excerpt);
      snipEl.title = snipEl.textContent;
      content.appendChild(snipEl);
    }

    if (row.subtitle) {
      const subEl = document.createElement("div");
      subEl.className = "row-subtitle";
      subEl.textContent = row.subtitle;
      subEl.title = row.path || row.subtitle;
      content.appendChild(subEl);
    }

    el.appendChild(content);

    const badges = document.createElement("div");
    badges.className = "row-badges";

    if (clipRowItem) {
      const matchMeta = getClipboardMatchBadgeMeta(clipRowItem.match_kind);
      if (matchMeta) {
        const matchBadge = document.createElement("span");
        matchBadge.className = `row-badge row-badge--match ${matchMeta.className}`;
        matchBadge.textContent = matchMeta.label;
        badges.appendChild(matchBadge);
      }
      if (isExpiringClipboardItem(clipRowItem)) {
        const expBadge = document.createElement("span");
        expBadge.className = "row-badge row-badge--expiring";
        expBadge.textContent = tKeyWithFallback(
          "clipboard.badge.expiring",
          "敏感 · 自动过期",
          "Auto-expires"
        );
        badges.appendChild(expBadge);
      }
    }

    if (row.kind === "file") {
      const activeSort = normalizeSearchSort(state.fileSort);
      if (
        (activeSort === "time_desc" || activeSort === "time_asc") &&
        typeof row.mtime === "number" &&
        row.mtime > 0
      ) {
        const timeText = formatFileSortTime(row.mtime);
        if (timeText) {
          const metaBadge = document.createElement("span");
          metaBadge.className = "row-badge row-badge--sort-meta";
          metaBadge.textContent = timeText;
          metaBadge.title = formatFileSortTimeFull(row.mtime);
          badges.appendChild(metaBadge);
        }
      } else if (
        (activeSort === "size_desc" || activeSort === "size_asc") &&
        typeof row.size_bytes === "number" &&
        Number.isFinite(row.size_bytes) &&
        row.size_bytes >= 0
      ) {
        const sizeText = formatFileSortSize(row.size_bytes);
        if (sizeText) {
          const metaBadge = document.createElement("span");
          metaBadge.className = "row-badge row-badge--sort-meta";
          metaBadge.textContent = sizeText;
          badges.appendChild(metaBadge);
        }
      }
    }

    if (row.availability === "placeholder") {
      const cloudBadge = document.createElement("span");
      cloudBadge.className = "row-badge row-badge--cloud";
      cloudBadge.appendChild(createCloudSvg());
      const cloudLabel = document.createElement("span");
      cloudLabel.textContent = t("仅云端占位 · 零下载", "Cloud Only");
      cloudBadge.appendChild(cloudLabel);
      badges.appendChild(cloudBadge);
    } else if (row.category_badge) {
      const catBadge = document.createElement("span");
      catBadge.className = "row-badge" +
        (row.kind === "settings" ? " row-badge--settings" : "") +
        (row.kind === "command_hint" ? " row-badge--cmd" : "") +
        (isClipboardImageBadge(row.category_badge) ? " row-badge--img" : "") +
        (isClipboardFilesBadge(row.category_badge) ? " row-badge--files" : "");
      catBadge.textContent = row.category_badge;
      badges.appendChild(catBadge);
    }

    if (selectableFile) {
      const checkBtn = document.createElement("button");
      checkBtn.type = "button";
      checkBtn.className = "row-check-btn" + (isMultiSelected ? " is-checked" : "");
      checkBtn.title = t(
        "勾选用于 AI 问答 (Ctrl+点击 / Shift+↑↓)",
        "Select for AI (Ctrl+Click / Shift+↑↓)"
      );
      checkBtn.setAttribute("aria-label", checkBtn.title);
      checkBtn.setAttribute("aria-pressed", isMultiSelected ? "true" : "false");
      checkBtn.appendChild(createCheckSvg());
      checkBtn.addEventListener("mousedown", (ev) => ev.preventDefault());
      checkBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        if (ev.shiftKey && state.multiSelectAnchorIndex >= 0) {
          selectFileRange(state.multiSelectAnchorIndex, index);
        } else {
          toggleSelectedFilePath(row.path);
          state.multiSelectAnchorIndex = index;
        }
      });
      checkBtn.addEventListener("dblclick", (ev) => {
        ev.stopPropagation();
      });
      badges.appendChild(checkBtn);
    }

    if (!isQuickSwitchSynth && (row.kind === "file" || row.has_preview) && row.path) {
      const popBtn = document.createElement("button");
      popBtn.type = "button";
      popBtn.className = "row-popout-btn";
      const floatKey = kbLabel("panel.toggle_floating_preview", "F4");
      popBtn.title = floatKey
        ? t(`独立预览 (Space / ${floatKey})`, `Floating Preview (Space / ${floatKey})`)
        : t("独立预览 (Space)", "Floating Preview (Space)");
      popBtn.setAttribute("aria-label", popBtn.title);
      popBtn.appendChild(createPopoutSvg());
      popBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        state.navigatedSelection = true;
        const delta = index - state.selectedIndex;
        if (delta !== 0) {
          state.selectedIndex = index;
          syncSelectedRowId();
          updateSelectedRowHighlight();
          renderHeaderControls();
          postToHost({ type: "move_selection", delta });
        }
        postToHost({ type: "open_floating_preview" });
      });
      badges.appendChild(popBtn);
    }

    if (badges.childNodes.length > 0) {
      el.appendChild(badges);
    }

    el.addEventListener("pointerdown", (ev) => {
      if (
        ev.button !== 0 ||
        ev.ctrlKey ||
        ev.shiftKey ||
        ev.metaKey ||
        isQuickSwitchSynth ||
        !canDragResultRow(row, iconUri) ||
        (ev.target &&
          typeof ev.target.closest === "function" &&
          (ev.target.closest(".row-popout-btn") ||
            ev.target.closest(".row-check-btn") ||
            ev.target.closest(".clip-check-badge")))
      ) {
        return;
      }
      pendingRowDrag = {
        index,
        row,
        expectedId: row && row.id != null ? String(row.id) : null,
        resultsGen: state.resultsGen,
        startX: ev.clientX,
        startY: ev.clientY,
      };
    });

    el.addEventListener("click", (ev) => {
      if (Date.now() < suppressRowClickUntil) {
        return;
      }
      state.navigatedSelection = true;
      if (isQuickSwitchSynth) {
        state.localQuickSwitchIndex = index;
        updateSelectedRowHighlight();
        postToHost({ type: "quick_switch_select", path: row.path, is_dir: true });
        return;
      }
      if (isClipMultiRow && clipRowId) {
        if (ev && ev.shiftKey) {
          selectClip(index, ev);
        } else {
          toggleClipboardSelectedId(clipRowId);
        }
        const delta = index - state.selectedIndex;
        if (delta !== 0) {
          state.selectedIndex = index;
          syncSelectedRowId();
          updateSelectedRowHighlight();
          renderHeaderControls();
          postToHost({ type: "move_selection", delta });
        }
        renderClipboardDetailPane();
        return;
      }
      const prevIdx = state.selectedIndex;
      let targetIndex = index;
      if (!isQuickSwitchSynth && row.kind === "clipboard_item" && !isClipboardEditing()) {
        const clipResult = selectClip(index, ev);
        if (clipResult && typeof clipResult.targetIndex === "number") {
          targetIndex = clipResult.targetIndex;
        }
        if (targetIndex === prevIdx) {
          updateSelectedRowHighlight();
          renderClipboardDetailPane();
        }
      }
      if (selectableFile && ev && (ev.ctrlKey || ev.metaKey)) {
        ev.preventDefault();
        toggleSelectedFilePath(row.path);
        state.multiSelectAnchorIndex = index;
      } else if (selectableFile && ev && ev.shiftKey) {
        ev.preventDefault();
        const anchor =
          state.multiSelectAnchorIndex >= 0 ? state.multiSelectAnchorIndex : prevIdx;
        selectFileRange(anchor, index);
        state.multiSelectAnchorIndex = anchor;
      } else {
        state.multiSelectAnchorIndex = index;
      }
      const delta = targetIndex - state.selectedIndex;
      if (delta !== 0) {
        state.selectedIndex = targetIndex;
        syncSelectedRowId();
        updateSelectedRowHighlight();
        renderHeaderControls();
        renderClipboardDetailPane();
        renderBrowserTabDetailPane();
        postToHost({ type: "move_selection", delta });
      }
    });

    el.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      if (isQuickSwitchSynth || hasPendingQueryAck()) return;
      state.navigatedSelection = true;
      state.selectedIndex = index;
      syncSelectedRowId();
      updateSelectedRowHighlight();
      renderHeaderControls();
      renderClipboardDetailPane();
      postToHost({
        type: "open_context_menu_at",
        index,
        expected_id: row && row.id != null ? String(row.id) : null,
        results_gen: state.resultsGen,
      });
    });

    el.addEventListener("dblclick", (ev) => {
      if (
        ev &&
        (ev.ctrlKey ||
          ev.shiftKey ||
          ev.metaKey ||
          (ev.target && ev.target.closest && ev.target.closest(".row-check-btn")))
      ) {
        return;
      }
      if (isClipMultiRow) {
        return;
      }
      if (isQuickSwitchSynth) {
        postToHost({ type: "quick_switch_select", path: row.path, is_dir: true });
        return;
      }
      postActivateRow(index, false);
    });

    return el;
  }

  function resetImagePaginationState() {
    state.hasMoreImages = false;
    state.loadingMoreImages = false;
    preserveNextResultsScroll = false;
  }

  function requestLoadMoreImages() {
    if (!state.hasMoreImages || state.loadingMoreImages || state.results.length === 0) {
      return false;
    }
    state.loadingMoreImages = true;
    postToHost({ type: "load_more_images", query: state.query });
    return true;
  }

  function maybeLoadMoreImagesOnScroll() {
    if (!state.hasMoreImages || state.loadingMoreImages || state.results.length === 0) {
      return;
    }
    const baseRowH = getVirtualRowHeight(null);
    const virtualTotalHeight =
      virtualOffsets.length === state.results.length + 1
        ? virtualOffsets[state.results.length] || 0
        : state.results.length * baseRowH;
    const scrollHeight =
      dom.resultsPane.scrollHeight > 0 ? dom.resultsPane.scrollHeight : virtualTotalHeight;
    const clientHeight = dom.resultsPane.clientHeight || 0;
    const scrollTop = Math.max(0, dom.resultsPane.scrollTop || 0);
    if (
      scrollHeight > 0 &&
      scrollTop + clientHeight >= scrollHeight - baseRowH * 4
    ) {
      requestLoadMoreImages();
    }
  }

  function maybeLoadMoreImagesForSelection() {
    if (!state.hasMoreImages || state.loadingMoreImages || state.results.length === 0) {
      return;
    }
    if (state.selectedIndex >= Math.max(0, state.results.length - 6)) {
      requestLoadMoreImages();
    }
  }

  function rowPixelHeight(row) {
    if (!row) return getVirtualRowHeight(null);
    const sectionExtra = getCommandSectionHeader(row) ? getVirtualSectionHeaderHeight() : 0;
    if (row.has_preview && row.snippet) return getVirtualPreviewRowHeight() + sectionExtra;
    const iconUri = sanitizeIconUri(row.icon_data_uri);
    if (isClipboardImageRow(row, iconUri)) return getVirtualClipboardImgHeight() + sectionExtra;
    return getVirtualRowHeight(row) + sectionExtra;
  }

  function rebuildVirtualMetrics(rows) {
    const count = rows.length;
    const offsets = new Array(count + 1);
    offsets[0] = 0;
    for (let i = 0; i < count; i++) {
      offsets[i + 1] = offsets[i] + rowPixelHeight(rows[i]);
    }
    virtualOffsets = offsets;
  }

  function findRowIndexAtOffset(offsets, y) {
    const count = offsets.length - 1;
    if (count <= 0 || y <= 0) return 0;
    let lo = 0;
    let hi = count - 1;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (offsets[mid + 1] <= y) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    return lo;
  }

  function renderVirtualWindow(forceRebuild) {
    if (isLocalQuickSwitchMode() || state.results.length === 0) return;
    const total = state.results.length;
    if (virtualOffsets.length !== total + 1) {
      rebuildVirtualMetrics(state.results);
    }
    const totalHeight = virtualOffsets[total] || 0;
    const scrollTop = Math.max(0, dom.resultsPane.scrollTop || 0);
    const viewportHeight = Math.max(dom.resultsPane.clientHeight || 360, 260);
    const firstVisible = findRowIndexAtOffset(virtualOffsets, scrollTop);
    const lastVisible = findRowIndexAtOffset(virtualOffsets, scrollTop + viewportHeight);
    const start = Math.max(0, firstVisible - VIRTUAL_OVERSCAN);
    const end = Math.min(total, lastVisible + VIRTUAL_OVERSCAN + 1);

    if (!forceRebuild && start === virtualWindowStart && end === virtualWindowEnd) {
      return;
    }
    virtualWindowStart = start;
    virtualWindowEnd = end;

    const frag = document.createDocumentFragment();
    const topHeight = virtualOffsets[start] || 0;
    if (topHeight > 0) {
      const topSpacer = document.createElement("div");
      topSpacer.className = "virtual-spacer";
      topSpacer.setAttribute("aria-hidden", "true");
      topSpacer.style.height = `${topHeight}px`;
      frag.appendChild(topSpacer);
    }

    for (let i = start; i < end; i++) {
      const row = state.results[i];
      const sectionHeader = getCommandSectionHeader(row);
      if (sectionHeader) {
        const headerEl = document.createElement("div");
        headerEl.className = "palette-section-header";
        headerEl.setAttribute("role", "presentation");
        headerEl.textContent = sectionHeader;
        frag.appendChild(headerEl);
      }
      frag.appendChild(
        createResultRowNode(row, i, i === state.selectedIndex, false)
      );
    }

    const bottomHeight = Math.max(0, totalHeight - (virtualOffsets[end] || 0));
    if (bottomHeight > 0) {
      const bottomSpacer = document.createElement("div");
      bottomSpacer.className = "virtual-spacer";
      bottomSpacer.setAttribute("aria-hidden", "true");
      bottomSpacer.style.height = `${bottomHeight}px`;
      frag.appendChild(bottomSpacer);
    }

    dom.resultsList.textContent = "";
    dom.resultsList.appendChild(frag);
  }

  function scrollSelectedRowIntoView() {
    if (!isLocalQuickSwitchMode() && state.results.length > 0) {
      const idx = Math.max(0, Math.min(state.results.length - 1, state.selectedIndex));
      if (virtualOffsets.length !== state.results.length + 1) {
        rebuildVirtualMetrics(state.results);
      }
      const rowTop = virtualOffsets[idx] || 0;
      const rowBottom = virtualOffsets[idx + 1] || rowTop + getVirtualRowHeight(state.results[idx]);
      const viewTop = dom.resultsPane.scrollTop || 0;
      const viewHeight = dom.resultsPane.clientHeight || 360;
      if (rowTop < viewTop) {
        dom.resultsPane.scrollTop = rowTop;
      } else if (rowBottom > viewTop + viewHeight) {
        dom.resultsPane.scrollTop = Math.max(0, rowBottom - viewHeight);
      }
      renderVirtualWindow(false);
      return;
    }
    const selectedEl = dom.resultsList.querySelector(".result-row.is-selected");
    if (selectedEl && typeof selectedEl.scrollIntoView === "function") {
      selectedEl.scrollIntoView({ block: "nearest" });
    }
  }

  function syncMountedRowSelectionClasses() {
    const localQuickSwitch = isLocalQuickSwitchMode();
    const targetIndex = localQuickSwitch ? state.localQuickSwitchIndex : state.selectedIndex;
    const rows = dom.resultsList.querySelectorAll(".result-row");
    const clipMultiSet =
      !localQuickSwitch &&
      state.panelMode === "clipboard" &&
      state.clipboardSelectedIds.length > 1
        ? new Set(state.clipboardSelectedIds.map(String))
        : null;
    rows.forEach((rowEl) => {
      const idx = Number(rowEl.dataset.index);
      const row = state.results[idx];
      const isSel = clipMultiSet && row && row.kind === "clipboard_item"
        ? clipMultiSet.has(String(getClipboardIdForRow(row)))
        : idx === targetIndex;
      rowEl.classList.toggle("is-selected", isSel);
      rowEl.setAttribute("aria-selected", isSel ? "true" : "false");
    });
  }

  function updateSelectedRowHighlight() {
    scrollSelectedRowIntoView();
    syncMountedRowSelectionClasses();
    renderBrowserTabDetailPane();
  }

  function serializeHighlightRanges(ranges) {
    if (!Array.isArray(ranges) || ranges.length === 0) return "";
    let out = "";
    for (let i = 0; i < ranges.length; i++) {
      const pair = ranges[i];
      if (Array.isArray(pair) && pair.length >= 2) {
        if (out) out += ",";
        out += `${pair[0]}:${pair[1]}`;
      }
    }
    return out;
  }

  function computeRowsRenderSig() {
    const rows = state.results;
    const count = rows.length;
    if (count === 0) return "";
    const clipMultiSig =
      state.panelMode === "clipboard" && state.clipboardMultiSelect
        ? state.clipboardSelectedIds.join("\0")
        : "";
    const fileMultiSig =
      state.selectedFilePaths.length > 0
        ? state.selectedFilePaths.map((p) => String(p).toLowerCase()).join("\0")
        : "";
    const clipExpiringSig =
      state.panelMode === "clipboard" && Array.isArray(state.clipboardItems)
        ? state.clipboardItems
            .filter((it) => isExpiringClipboardItem(it))
            .map((it) => `${it.id}:${it.expires_at_ms}`)
            .join("\0")
        : "";
    const parts = new Array(count + 1);
    parts[0] = `${activeLocaleSig()}|${activeKbSig()}|${state.panelMode}|${normalizeSearchSort(state.fileSort)}|${state.clipboardMultiSelect ? 1 : 0}|${clipMultiSig}|${clipExpiringSig}|${fileMultiSig}`;
    for (let i = 0; i < count; i++) {
      const r = rows[i];
      if (!r) {
        parts[i + 1] = "";
        continue;
      }
      parts[i + 1] = `${r.id ?? ""}\x1f${r.kind ?? ""}\x1f${r.title ?? ""}\x1f${r.subtitle ?? ""}\x1f${r.path ?? ""}\x1f${r.availability ?? ""}\x1f${r.category_badge ?? ""}\x1f${r.icon_data_uri ?? ""}\x1f${r.symbol ?? ""}\x1f${r.has_preview ? 1 : 0}\x1f${r.snippet ?? ""}\x1f${r.pdf_page ?? ""}\x1f${r.mtime ?? ""}\x1f${r.size_bytes ?? ""}\x1f${serializeHighlightRanges(r.highlight_ranges)}`;
    }
    return parts.join("\x1e");
  }

  function renderResults() {
    hotPathRenderCounts.results += 1;
    const cardActive =
      isAiStreamOpen() ||
      isScriptOutputOpen() ||
      isScriptArgPromptOpen() ||
      isOnboardingVisible();
    dom.resultsPane.hidden = cardActive;
    if (cardActive) {
      lastRowsRenderSig = "";
      if (lastResultsModeSig === "cardActive") {
        hotPathRenderCounts.skipped += 1;
        return;
      }
      lastResultsModeSig = "cardActive";
      dom.resultsPane.classList.remove("is-empty", "is-split", "is-clipboard-split", "is-tab-split");
      if (dom.launcherShell) dom.launcherShell.classList.remove("is-empty");
      return;
    }
    const splitOpen = isInlinePreviewOpen();
    const clipSplitOpen = isClipboardSplitOpen();
    const tabSplitOpen = isBrowserTabSplitOpen();
    dom.resultsPane.classList.toggle("is-split", splitOpen);
    dom.resultsPane.classList.toggle("is-clipboard-split", clipSplitOpen);
    dom.resultsPane.classList.toggle("is-tab-split", tabSplitOpen);

    const localQuickSwitch = isLocalQuickSwitchMode();
    if (localQuickSwitch) {
      lastRowsRenderSig = "";
      const maxIndex = state.quickSwitchFolders.length - 1;
      if (state.localQuickSwitchIndex > maxIndex) state.localQuickSwitchIndex = 0;
      const qsSlice = state.quickSwitchFolders.slice(0, INITIAL_RENDER_LIMIT);
      const qsSig = `qs|${activeLocaleSig()}|${activeKbSig()}|${qsSlice
        .map((f) => `${f.path}\t${f.name}\t${f.pinned ? 1 : 0}`)
        .join("\n")}`;
      if (lastResultsModeSig === qsSig) {
        hotPathRenderCounts.skipped += 1;
        updateSelectedRowHighlight();
        return;
      }
      lastResultsModeSig = qsSig;
      virtualWindowStart = -1;
      virtualWindowEnd = -1;
      dom.resultsList.textContent = "";
      dom.resultsPane.classList.remove("is-empty");
      if (dom.launcherShell) dom.launcherShell.classList.remove("is-empty");
      dom.emptyState.hidden = true;

      qsSlice.forEach((folder, idx) => {
        const synthRow = {
          id: `qs:${folder.path}`,
          title: folder.name,
          subtitle: folder.path,
          path: folder.path,
          kind: "quick_switch_folder",
          availability: "local",
          category_badge: folder.pinned ? t("置顶目录", "Pinned") : t("文件夹", "Folder"),
          icon_data_uri: null,
          symbol: "folder",
          snippet: null,
          has_preview: false,
          highlight_ranges: [],
        };
        dom.resultsList.appendChild(
          createResultRowNode(synthRow, idx, idx === state.localQuickSwitchIndex, true)
        );
      });
      scrollSelectedRowIntoView();
      return;
    }

    if (state.results.length === 0) {
      lastRowsRenderSig = "";
      const hasQuery = dom.searchInput.value.trim().length > 0 || state.scopeStack.length > 0;
      const diag = state.searchDiagnostic;
      const emptySig = `empty|${activeLocaleSig()}|${hasQuery ? 1 : 0}|${hasQuery && diag ? JSON.stringify(diag) : ""}`;
      if (lastResultsModeSig === emptySig) {
        hotPathRenderCounts.skipped += 1;
        return;
      }
      lastResultsModeSig = emptySig;
      virtualOffsets = [0];
      virtualWindowStart = -1;
      virtualWindowEnd = -1;
      dom.resultsList.textContent = "";
      dom.resultsPane.classList.add("is-empty");
      if (dom.launcherShell) dom.launcherShell.classList.add("is-empty");
      const existingAction = dom.emptyState.querySelector(".empty-state-action");
      if (existingAction) existingAction.remove();
      let copyEl = dom.emptyState.querySelector(".empty-state-copy");
      if (!copyEl) {
        copyEl = document.createElement("div");
        copyEl.className = "empty-state-copy";
        dom.emptyState.appendChild(copyEl);
      }
      if (dom.emptyStateTitle.parentNode !== copyEl) {
        copyEl.appendChild(dom.emptyStateTitle);
      }
      if (dom.emptyStateHint.parentNode !== copyEl) {
        copyEl.appendChild(dom.emptyStateHint);
      }
      if (hasQuery) {
        dom.emptyState.hidden = false;
        if (diag && diag.title) {
          dom.emptyStateTitle.textContent = diag.title;
          dom.emptyStateHint.textContent = diag.detail || "";
          if (diag.action_tab) {
            const actionBtn = document.createElement("button");
            actionBtn.type = "button";
            actionBtn.className = "panel-btn empty-state-action";
            actionBtn.textContent =
              diag.kind === "engine_error"
                ? t("查看索引状态", "Inspect Index Status")
                : t("前往索引设置", "Open Index Settings");
            actionBtn.addEventListener("click", () => {
              postToHost({ type: "open_settings", tab: diag.action_tab });
            });
            dom.emptyState.appendChild(actionBtn);
          }
        } else {
          dom.emptyStateTitle.textContent = t("未找到匹配结果", "No matching results");
          dom.emptyStateHint.textContent = t(
            "可尝试 ext:pdf、kind:folder、img <关键词>、@别名，或缩短关键词。",
            "Try ext:pdf, kind:folder, img <keywords>, @alias, or a shorter query."
          );
        }
      } else {
        dom.emptyState.hidden = true;
      }
      return;
    }

    dom.resultsPane.classList.remove("is-empty");
    if (dom.launcherShell) dom.launcherShell.classList.remove("is-empty");
    dom.emptyState.hidden = true;

    const skipScrollIntoView = preserveNextResultsScroll;
    preserveNextResultsScroll = false;
    const rowsSig = computeRowsRenderSig();
    if (lastResultsModeSig === "rows" && rowsSig === lastRowsRenderSig && virtualWindowStart >= 0) {
      hotPathRenderCounts.skipped += 1;
      if (skipScrollIntoView) {
        renderVirtualWindow(false);
        syncMountedRowSelectionClasses();
      } else {
        updateSelectedRowHighlight();
      }
      return;
    }

    lastResultsModeSig = "rows";
    lastRowsRenderSig = rowsSig;
    hotPathRenderCounts.resultsVirtualRebuild += 1;
    const savedScrollTop = dom.resultsPane.scrollTop;

    rebuildVirtualMetrics(state.results);
    if (skipScrollIntoView) {
      dom.resultsPane.scrollTop = savedScrollTop;
    } else {
      scrollSelectedRowIntoView();
    }
    renderVirtualWindow(true);
  }

  function applyPatchedIcons(icons) {
    if (!Array.isArray(icons) || icons.length === 0) return;

    const patchMap = new Map();
    for (const entry of icons) {
      if (!Array.isArray(entry) || entry.length < 2) continue;
      const id = entry[0] === undefined || entry[0] === null ? "" : String(entry[0]);
      const uri = sanitizeIconUri(entry[1]);
      if (id && uri) {
        patchMap.set(id, uri);
      }
    }
    if (patchMap.size === 0) return;

    const rowsById = new Map();
    for (let i = 0; i < state.results.length; i++) {
      const row = state.results[i];
      if (!row || row.id === undefined || row.id === null) continue;
      const rowId = String(row.id);
      const uri = patchMap.get(rowId);
      if (uri) {
        row.icon_data_uri = uri;
        rowsById.set(rowId, row);
      }
    }

    if (!dom.resultsList) return;
    const children = dom.resultsList.children;
    for (let i = 0; i < children.length; i++) {
      const rowEl = children[i];
      if (!rowEl || !rowEl.classList || !rowEl.classList.contains("result-row")) continue;
      const rowId = rowEl.dataset ? rowEl.dataset.rowId : "";
      if (!rowId || !patchMap.has(rowId)) continue;

      const uri = patchMap.get(rowId);
      const row = rowsById.get(rowId) || state.results[Number(rowEl.dataset.index)] || null;
      const isClipImg = isClipboardImageRow(row, uri);
      const iconWrap = rowEl.querySelector(".row-icon");
      if (!iconWrap) continue;

      iconWrap.classList.add("has-img");
      iconWrap.classList.toggle("row-icon--thumb", isClipImg);
      rowEl.classList.toggle("is-clipboard-image", isClipImg);

      let img = iconWrap.querySelector("img.row-icon-img");
      if (img) {
        img.classList.toggle("row-icon-img--thumb", isClipImg);
        if (img.src !== uri) {
          img.src = uri;
        }
      } else {
        iconWrap.textContent = "";
        img = document.createElement("img");
        img.className = "row-icon-img" + (isClipImg ? " row-icon-img--thumb" : "");
        img.draggable = false;
        img.src = uri;
        img.alt = "";
        iconWrap.appendChild(img);
      }
    }
    if (lastResultsModeSig === "rows") {
      rebuildVirtualMetrics(state.results);
      lastRowsRenderSig = computeRowsRenderSig();
    }
  }

  function computeInlinePreviewSig() {
    const aiHasCitations = Boolean(
      state.aiStream && Array.isArray(state.aiStream.citations) && state.aiStream.citations.length > 0
    );
    const open =
      isInlinePreviewOpen() &&
      (!isAiStreamOpen() || aiHasCitations) &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen();
    if (!open) return "closed";
    return `${activeLocaleSig()}|${activeKbSig()}|${(state.overlay && state.overlay.path) || ""}|${JSON.stringify(state.inlinePreview || null)}`;
  }

  function renderInlinePreview() {
    trackRender("inlinePreview", computeInlinePreviewSig, () => {
      const aiHasCitations = Boolean(
        state.aiStream && Array.isArray(state.aiStream.citations) && state.aiStream.citations.length > 0
      );
      const open =
        isInlinePreviewOpen() &&
        (!isAiStreamOpen() || aiHasCitations) &&
        !isScriptOutputOpen() &&
        !isScriptArgPromptOpen();
      dom.previewPane.hidden = !open;
      if (!open) {
        if (currentIframeUrl) {
          currentIframeUrl = "";
          dom.previewFrame.removeAttribute("src");
        }
        return;
      }

      const pState = state.inlinePreview || { type: "hidden" };
      dom.previewPopoutLabel.textContent = t("独立预览", "Pop Out");
      const floatPreviewKey = kbLabel("panel.toggle_floating_preview", "F4");
      dom.previewPopoutBtn.title = floatPreviewKey
        ? t(`独立窗口预览 (Space / ${floatPreviewKey})`, `Open Floating Preview (Space / ${floatPreviewKey})`)
        : t("独立窗口预览 (Space)", "Open Floating Preview (Space)");
      dom.previewCloseBtn.title = t("关闭内嵌预览 (Esc)", "Close Inline Preview (Esc)");

      dom.previewLoading.hidden = true;
      dom.previewLoading.classList.remove("is-overlay");
      dom.previewFrame.hidden = true;
      dom.previewPlaceholder.hidden = true;
      dom.previewDownloading.hidden = true;
      dom.previewUnavailable.hidden = true;
      dom.previewSheets.hidden = true;
      if (dom.previewPages) {
        dom.previewPages.hidden = true;
      }
      dom.previewMatchBadge.hidden = true;
      dom.previewFormatBadge.hidden = true;

      if (pState.type === "ready") {
        dom.previewTitle.textContent = pState.title || pState.path || t("预览", "Preview");
        if (pState.format) {
          dom.previewFormatBadge.hidden = false;
          dom.previewFormatBadge.textContent = String(pState.format).toUpperCase();
        }
        if (typeof pState.match_count === "number" && pState.match_count > 0) {
          dom.previewMatchBadge.hidden = false;
          dom.previewMatchBadge.textContent = t(
            `${pState.match_count} 处命中`,
            `${pState.match_count} matches`
          );
        }

        const sheets = Array.isArray(pState.sheet_names) ? pState.sheet_names : [];
        if (sheets.length > 1) {
          dom.previewSheets.hidden = false;
          dom.previewSheets.setAttribute("aria-label", t("工作表", "Sheets"));
          dom.previewSheets.textContent = "";
          sheets.forEach((name, idx) => {
            const tab = document.createElement("button");
            tab.type = "button";
            tab.className = "sheet-tab" + (idx === pState.active_sheet ? " is-active" : "");
            tab.setAttribute("role", "tab");
            tab.setAttribute("aria-selected", idx === pState.active_sheet ? "true" : "false");
            tab.textContent = name;
            tab.addEventListener("click", () => {
              postToHost({ type: "preview_sheet_select", index: idx });
            });
            dom.previewSheets.appendChild(tab);
          });
        }

        const totalPages = Number(pState.total_pages) || 0;
        const isPdf = String(pState.format || "").toLowerCase() === "pdf";
        if (dom.previewPages && isPdf && totalPages > 0) {
          const rawCur = Number(pState.current_page);
          const currentPage = Number.isFinite(rawCur) && rawCur >= 1
            ? Math.min(totalPages, Math.floor(rawCur))
            : 1;
          dom.previewPages.hidden = false;
          dom.previewPages.setAttribute("aria-label", t("PDF 页码导航", "PDF page navigation"));
          if (dom.previewPagePrev) {
            dom.previewPagePrev.disabled = currentPage <= 1;
            dom.previewPagePrev.title = t("上一页", "Previous page");
            dom.previewPagePrev.setAttribute("aria-label", t("上一页", "Previous page"));
          }
          if (dom.previewPageNext) {
            dom.previewPageNext.disabled = currentPage >= totalPages;
            dom.previewPageNext.title = t("下一页", "Next page");
            dom.previewPageNext.setAttribute("aria-label", t("下一页", "Next page"));
          }
          if (dom.previewPageIndicator) {
            dom.previewPageIndicator.textContent = t(
              `第 ${currentPage} / ${totalPages} 页`,
              `Page ${currentPage} / ${totalPages}`
            );
          }
        }

        if (isAllowedPreviewUrl(pState.url)) {
          dom.previewFrame.hidden = false;
          if (currentIframeUrl !== pState.url) {
            currentIframeUrl = pState.url;
            state.inlinePdfContinuousReady = false;
            iframePendingRevealUrl = pState.url;
            clearIframeRevealTimer();
            dom.previewLoading.classList.add("is-overlay");
            dom.previewLoading.hidden = false;
            dom.previewLoadingText.textContent = t("正在渲染预览…", "Rendering preview…");
            dom.previewLoadingPath.textContent = pState.path || "";
            dom.previewFrame.src = pState.url;
            iframeRevealTimer = setTimeout(() => {
              revealReadyIframe(pState.url);
            }, 600);
          } else if (iframePendingRevealUrl === pState.url) {
            dom.previewLoading.classList.add("is-overlay");
            dom.previewLoading.hidden = false;
          }
        } else {
          dom.previewUnavailable.hidden = false;
          dom.previewUnavailableTitle.textContent = t("无法加载预览", "Preview blocked");
          dom.previewUnavailableReason.textContent = t("预览来源未通过本地隔离校验。", "Preview origin failed isolation check.");
          dom.previewUnavailablePath.textContent = pState.path || "";
        }
        return;
      }

      if (currentIframeUrl) {
        currentIframeUrl = "";
        iframePendingRevealUrl = "";
        clearIframeRevealTimer();
        state.inlinePdfContinuousReady = false;
        dom.previewFrame.removeAttribute("src");
      }

      if (pState.type === "placeholder") {
        state.currentPlaceholderPath = pState.path || "";
        dom.previewTitle.textContent = pState.name || t("云端占位文件", "Cloud Placeholder");
        dom.previewPlaceholder.hidden = false;
        dom.previewPlaceholderBadge.textContent = t("仅云端占位 · 零下载", "Cloud Only · Zero Download");
        dom.previewPlaceholderName.textContent = pState.name || "";
        dom.previewPlaceholderProvider.textContent = pState.provider || "OneDrive";
        dom.previewPlaceholderPath.textContent = pState.path || "";
        dom.previewPlaceholderNote.textContent = t(
          "该文件当前仅保存在云端。Lumen 不会自动触发下载，避免占用本地空间或流量。",
          "This file is stored online-only. Lumen will not hydrate or download it automatically."
        );
        dom.previewHydrateBtn.textContent = t("同步并预览", "Download & Preview");
        const inlineKey = kbLabel("panel.toggle_inline_preview", "Ctrl+Y");
        dom.previewPlaceholderHint.textContent = inlineKey
          ? t(`${inlineKey} / 空格 将同步云端副本`, `${inlineKey} / Space will sync a cloud copy`)
          : t("空格 将同步云端副本", "Space will sync a cloud copy");
        return;
      }

      if (pState.type === "downloading") {
        dom.previewTitle.textContent = pState.name || t("正在下载云端副本", "Downloading Cloud Copy");
        dom.previewDownloading.hidden = false;
        dom.previewDownloadingProvider.textContent = pState.provider || "OneDrive";
        dom.previewDownloadingName.textContent = pState.name || "";
        dom.previewDownloadingPath.textContent = pState.path || "";
        if (typeof pState.progress === "number" && Number.isFinite(pState.progress)) {
          const clamped = Math.max(0, Math.min(100, Math.round(pState.progress)));
          dom.previewDownloadingProgress.value = clamped;
          dom.previewDownloadingPct.textContent = `${clamped}%`;
        } else {
          dom.previewDownloadingProgress.removeAttribute("value");
          dom.previewDownloadingPct.textContent = t("同步中…", "Syncing…");
        }
        dom.previewCancelDownloadBtn.textContent = t("取消", "Cancel");
        return;
      }

      if (pState.type === "unavailable") {
        dom.previewTitle.textContent = t("暂不支持预览", "Preview Unavailable");
        dom.previewUnavailable.hidden = false;
        dom.previewUnavailableTitle.textContent = t("无法内嵌预览", "Cannot preview inline");
        dom.previewUnavailableReason.textContent = pState.reason || "";
        dom.previewUnavailablePath.textContent = pState.path || "";
        return;
      }

      const loadingPath = (pState.path || (state.overlay && state.overlay.path) || "");
      const parts = loadingPath.split(/[\\/]/);
      dom.previewTitle.textContent = parts[parts.length - 1] || t("预览", "Preview");
      dom.previewLoading.hidden = false;
      dom.previewLoadingText.textContent = t("正在准备本地预览…", "Preparing local preview…");
      dom.previewLoadingPath.textContent = loadingPath;
    });
  }

  function appendMarkdownInline(parent, text) {
    let i = 0;
    const n = text.length;
    let buf = "";

    function flush() {
      if (buf.length > 0) {
        parent.appendChild(document.createTextNode(buf));
        buf = "";
      }
    }

    function findSingle(start, delim) {
      for (let j = start; j < n; j += 1) {
        if (text[j] === delim && j > start) return j;
      }
      return -1;
    }

    function findRepeat(start, ch, count) {
      const needle = ch.repeat(count);
      const pos = text.indexOf(needle, start);
      return pos > start ? pos : -1;
    }

    function parseLink(openBracket) {
      const closeBracket = text.indexOf("]", openBracket + 1);
      if (closeBracket < 0 || text[closeBracket + 1] !== "(") return null;
      let k = closeBracket + 2;
      let depth = 1;
      while (k < n && depth > 0) {
        const ch = text[k];
        if (ch === "(") depth += 1;
        else if (ch === ")") depth -= 1;
        else if (ch === "\n") return null;
        if (depth > 0) k += 1;
      }
      if (depth !== 0 || k >= n) return null;
      return { label: text.slice(openBracket + 1, closeBracket), next: k + 1 };
    }

    while (i < n) {
      const c = text[i];

      if (c === "\\" && i + 1 < n && "\\`*_{}[]()#+-.!~|".includes(text[i + 1])) {
        buf += text[i + 1];
        i += 2;
        continue;
      }

      if (c === "`") {
        const end = findSingle(i + 1, "`");
        if (end > i + 1) {
          flush();
          const el = document.createElement("code");
          el.textContent = text.slice(i + 1, end);
          parent.appendChild(el);
          i = end + 1;
          continue;
        }
      }

      if (c === "*" && text.slice(i, i + 3) === "***") {
        const end = findRepeat(i + 3, "*", 3);
        if (end > i + 3) {
          flush();
          const strong = document.createElement("strong");
          const em = document.createElement("em");
          appendMarkdownInline(em, text.slice(i + 3, end));
          strong.appendChild(em);
          parent.appendChild(strong);
          i = end + 3;
          continue;
        }
      }

      if ((c === "*" || c === "_") && text[i + 1] === c) {
        const end = findRepeat(i + 2, c, 2);
        if (end > i + 2) {
          flush();
          const strong = document.createElement("strong");
          appendMarkdownInline(strong, text.slice(i + 2, end));
          parent.appendChild(strong);
          i = end + 2;
          continue;
        }
      }

      if (c === "~" && text[i + 1] === "~") {
        const end = findRepeat(i + 2, "~", 2);
        if (end > i + 2) {
          flush();
          const del = document.createElement("del");
          appendMarkdownInline(del, text.slice(i + 2, end));
          parent.appendChild(del);
          i = end + 2;
          continue;
        }
      }

      if (c === "*" && i + 1 < n && text[i + 1] !== " " && text[i + 1] !== "*") {
        const end = findSingle(i + 1, "*");
        if (end > i + 1 && text[end - 1] !== " ") {
          flush();
          const em = document.createElement("em");
          appendMarkdownInline(em, text.slice(i + 1, end));
          parent.appendChild(em);
          i = end + 1;
          continue;
        }
      }

      if (c === "!" && text[i + 1] === "[") {
        const parsed = parseLink(i + 1);
        if (parsed) {
          flush();
          const span = document.createElement("span");
          span.className = "md-img-alt";
          span.textContent = parsed.label ? `[${parsed.label}]` : "[image]";
          parent.appendChild(span);
          i = parsed.next;
          continue;
        }
      }

      if (c === "[") {
        const parsed = parseLink(i);
        if (parsed) {
          flush();
          const span = document.createElement("span");
          span.className = "md-link";
          span.textContent = parsed.label;
          parent.appendChild(span);
          i = parsed.next;
          continue;
        }
        const citeMatch = text.slice(i).match(/^\[(\d{1,3})\]/);
        if (citeMatch) {
          flush();
          const span = document.createElement("span");
          span.className = "md-cite";
          span.textContent = citeMatch[0];
          parent.appendChild(span);
          i += citeMatch[0].length;
          continue;
        }
      }

      buf += c;
      i += 1;
    }
    flush();
  }

  const qaMarkdownStreamState = {
    container: null,
    frozenOffset: 0,
    frozenPrefix: "",
    frozenCount: 0,
    lastText: "",
    rafId: null,
    pendingText: null,
  };

  function resetQaMarkdownStreamState() {
    if (qaMarkdownStreamState.rafId !== null) {
      cancelAnimationFrame(qaMarkdownStreamState.rafId);
      qaMarkdownStreamState.rafId = null;
    }
    qaMarkdownStreamState.pendingText = null;
    qaMarkdownStreamState.container = null;
    qaMarkdownStreamState.frozenOffset = 0;
    qaMarkdownStreamState.frozenPrefix = "";
    qaMarkdownStreamState.frozenCount = 0;
    qaMarkdownStreamState.lastText = "";
  }

  function qaFenceOf(trimmed) {
    if (trimmed.startsWith("```")) return "```";
    if (trimmed.startsWith("~~~")) return "~~~";
    return null;
  }

  function qaParseHeading(trimmed) {
    const m = trimmed.match(/^(#{1,6})\s+(.+?)\s*#*$/);
    return m ? { level: Math.min(m[1].length, 4), text: m[2].trim() } : null;
  }

  function qaIsRule(trimmed) {
    const compact = trimmed.replace(/[ \t]/g, "");
    return compact.length >= 3 && (/^-+$/.test(compact) || /^\*+$/.test(compact) || /^_+$/.test(compact));
  }

  function qaIsTableRow(trimmed) {
    let pipes = 0;
    for (let k = 0; k < trimmed.length; k += 1) {
      if (trimmed[k] === "|") pipes += 1;
    }
    return pipes >= 2;
  }

  function qaParseTableCells(trimmed) {
    let s = trimmed;
    if (s.startsWith("|")) s = s.slice(1);
    if (s.endsWith("|")) s = s.slice(0, -1);
    return s.split("|").map((cell) => cell.trim());
  }

  function qaIsTableSep(trimmed) {
    const cells = qaParseTableCells(trimmed);
    return cells.length > 0 && cells.every((c) => /^:?-{2,}:?$/.test(c));
  }

  function qaParseListLine(line) {
    const mU = line.match(/^(\s*)[-*+]\s+(.+)$/);
    if (mU) return { ordered: false, text: mU[2].trim() };
    const mO = line.match(/^(\s*)\d+[.)]\s+(.+)$/);
    if (mO) return { ordered: true, text: mO[2].trim() };
    return null;
  }

  function appendQaMarkdownBlocks(frag, rawText) {
    const lines = rawText.split("\n");
    let idx = 0;

    while (idx < lines.length) {
      const line = lines[idx];
      const trimmed = line.trim();
      if (!trimmed) {
        idx += 1;
        continue;
      }

      const fence = qaFenceOf(trimmed);
      if (fence) {
        const codeLines = [];
        idx += 1;
        while (idx < lines.length) {
          const ct = lines[idx].trim();
          if (ct.startsWith(fence) && ct.slice(fence.length).trim() === "") {
            idx += 1;
            break;
          }
          codeLines.push(lines[idx]);
          idx += 1;
        }
        const pre = document.createElement("pre");
        const code = document.createElement("code");
        code.textContent = codeLines.join("\n");
        pre.appendChild(code);
        frag.appendChild(pre);
        continue;
      }

      const heading = qaParseHeading(trimmed);
      if (heading) {
        const h = document.createElement("h" + heading.level);
        appendMarkdownInline(h, heading.text);
        frag.appendChild(h);
        idx += 1;
        continue;
      }

      if (qaIsRule(trimmed)) {
        frag.appendChild(document.createElement("hr"));
        idx += 1;
        continue;
      }

      if (idx + 1 < lines.length && qaIsTableRow(trimmed) && qaIsTableSep(lines[idx + 1].trim())) {
        const headers = qaParseTableCells(trimmed);
        idx += 2;
        const rows = [];
        while (idx < lines.length) {
          const rt = lines[idx].trim();
          if (!rt || !qaIsTableRow(rt)) break;
          rows.push(qaParseTableCells(rt));
          idx += 1;
        }
        const table = document.createElement("table");
        const thead = document.createElement("thead");
        const trHead = document.createElement("tr");
        for (const cell of headers) {
          const th = document.createElement("th");
          appendMarkdownInline(th, cell);
          trHead.appendChild(th);
        }
        thead.appendChild(trHead);
        table.appendChild(thead);
        if (rows.length > 0) {
          const tbody = document.createElement("tbody");
          for (const row of rows) {
            const tr = document.createElement("tr");
            for (let c = 0; c < headers.length; c += 1) {
              const td = document.createElement("td");
              appendMarkdownInline(td, row[c] || "");
              tr.appendChild(td);
            }
            tbody.appendChild(tr);
          }
          table.appendChild(tbody);
        }
        frag.appendChild(table);
        continue;
      }

      if (trimmed.startsWith(">")) {
        const qLines = [];
        while (idx < lines.length && lines[idx].trim().startsWith(">")) {
          qLines.push(lines[idx].trim().replace(/^>\s?/, ""));
          idx += 1;
        }
        const bq = document.createElement("blockquote");
        qLines.forEach((ql, qi) => {
          if (qi > 0) bq.appendChild(document.createElement("br"));
          appendMarkdownInline(bq, ql);
        });
        frag.appendChild(bq);
        continue;
      }

      const listFirst = qaParseListLine(line);
      if (listFirst) {
        const listEl = document.createElement(listFirst.ordered ? "ol" : "ul");
        while (idx < lines.length) {
          const cur = qaParseListLine(lines[idx]);
          if (!cur || cur.ordered !== listFirst.ordered) break;
          const li = document.createElement("li");
          appendMarkdownInline(li, cur.text);
          listEl.appendChild(li);
          idx += 1;
        }
        frag.appendChild(listEl);
        continue;
      }

      const paraLines = [line];
      idx += 1;
      while (idx < lines.length) {
        const nt = lines[idx].trim();
        if (
          !nt ||
          qaFenceOf(nt) ||
          qaParseHeading(nt) ||
          qaIsRule(nt) ||
          nt.startsWith(">") ||
          qaParseListLine(lines[idx]) ||
          (idx + 1 < lines.length && qaIsTableRow(nt) && qaIsTableSep(lines[idx + 1].trim()))
        ) {
          break;
        }
        paraLines.push(lines[idx]);
        idx += 1;
      }
      const p = document.createElement("p");
      paraLines.forEach((pl, pi) => {
        if (pi > 0) p.appendChild(document.createElement("br"));
        appendMarkdownInline(p, pl);
      });
      frag.appendChild(p);
    }
  }

  function splitClosedQaMarkdownPrefix(tailText) {
    const infos = [];
    let pos = 0;
    while (pos <= tailText.length) {
      const nl = tailText.indexOf("\n", pos);
      if (nl === -1) {
        if (pos < tailText.length) {
          infos.push({ text: tailText.slice(pos), start: pos, end: tailText.length, hasNl: false });
        }
        break;
      }
      infos.push({ text: tailText.slice(pos, nl), start: pos, end: nl + 1, hasNl: true });
      pos = nl + 1;
      if (pos === tailText.length) break;
    }

    let consumedLen = 0;
    let i = 0;
    while (i < infos.length) {
      const info = infos[i];
      const trimmed = info.text.trim();
      if (!trimmed) {
        if (info.hasNl) {
          consumedLen = info.end;
          i += 1;
          continue;
        }
        break;
      }

      const fence = qaFenceOf(trimmed);
      if (fence) {
        let j = i + 1;
        let closedAt = -1;
        while (j < infos.length) {
          const ct = infos[j].text.trim();
          if (ct.startsWith(fence) && ct.slice(fence.length).trim() === "") {
            if (infos[j].hasNl) {
              closedAt = j;
            }
            break;
          }
          j += 1;
        }
        if (closedAt >= 0) {
          consumedLen = infos[closedAt].end;
          i = closedAt + 1;
          continue;
        }
        break;
      }

      if (qaParseHeading(trimmed) || qaIsRule(trimmed)) {
        if (info.hasNl) {
          consumedLen = info.end;
          i += 1;
          continue;
        }
        break;
      }

      if (i + 1 < infos.length && qaIsTableRow(trimmed) && qaIsTableSep(infos[i + 1].text.trim())) {
        let j = i + 2;
        while (j < infos.length) {
          const rt = infos[j].text.trim();
          if (!rt || !qaIsTableRow(rt)) break;
          j += 1;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      if (trimmed.startsWith(">")) {
        let j = i + 1;
        while (j < infos.length && infos[j].text.trim().startsWith(">")) {
          j += 1;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      const listFirst = qaParseListLine(info.text);
      if (listFirst) {
        let j = i + 1;
        while (j < infos.length) {
          const cur = qaParseListLine(infos[j].text);
          if (!cur || cur.ordered !== listFirst.ordered) break;
          j += 1;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      let j = i + 1;
      while (j < infos.length) {
        const nt = infos[j].text.trim();
        if (
          !nt ||
          qaFenceOf(nt) ||
          qaParseHeading(nt) ||
          qaIsRule(nt) ||
          nt.startsWith(">") ||
          qaParseListLine(infos[j].text) ||
          (j + 1 < infos.length && qaIsTableRow(nt) && qaIsTableSep(infos[j + 1].text.trim()))
        ) {
          break;
        }
        j += 1;
      }
      if (j < infos.length && infos[j].hasNl) {
        consumedLen = infos[j - 1].end;
        i = j;
        continue;
      }
      break;
    }

    return {
      closedText: consumedLen > 0 ? tailText.slice(0, consumedLen) : "",
      consumedLen,
      activeTail: tailText.slice(consumedLen),
    };
  }

  function renderQaMarkdown(container, rawText) {
    const savedScroll = container.scrollTop;
    const normalized = String(rawText || "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    const st = qaMarkdownStreamState;
    if (
      st.container === container &&
      st.lastText === normalized &&
      container.childNodes.length >= st.frozenCount
    ) {
      return;
    }
    if (
      st.container !== container ||
      st.frozenOffset > normalized.length ||
      normalized.slice(0, st.frozenOffset) !== st.frozenPrefix
    ) {
      st.container = container;
      st.frozenOffset = 0;
      st.frozenPrefix = "";
      st.frozenCount = 0;
      container.textContent = "";
    }

    // Remove only the trailing unclosed active block(s); frozen prefix DOM nodes remain stable.
    while (container.childNodes.length > st.frozenCount) {
      container.lastChild.remove();
    }

    const tail = normalized.slice(st.frozenOffset);
    const { closedText, consumedLen, activeTail } = splitClosedQaMarkdownPrefix(tail);
    if (consumedLen > 0) {
      const frozenFrag = document.createDocumentFragment();
      appendQaMarkdownBlocks(frozenFrag, closedText);
      container.appendChild(frozenFrag);
      st.frozenCount = container.childNodes.length;
      st.frozenOffset += consumedLen;
      st.frozenPrefix = normalized.slice(0, st.frozenOffset);
    }
    if (activeTail) {
      const tailFrag = document.createDocumentFragment();
      appendQaMarkdownBlocks(tailFrag, activeTail);
      container.appendChild(tailFrag);
    }
    st.lastText = normalized;
    if (savedScroll > 0) {
      container.scrollTop = savedScroll;
    }
  }

  function scheduleQaMarkdownRender(container, rawText, isStreaming) {
    if (!isStreaming) {
      if (qaMarkdownStreamState.rafId !== null) {
        cancelAnimationFrame(qaMarkdownStreamState.rafId);
        qaMarkdownStreamState.rafId = null;
      }
      qaMarkdownStreamState.pendingText = null;
      renderQaMarkdown(container, rawText);
      return;
    }
    qaMarkdownStreamState.pendingText = rawText;
    if (qaMarkdownStreamState.rafId !== null) return;
    qaMarkdownStreamState.rafId = requestAnimationFrame(() => {
      qaMarkdownStreamState.rafId = null;
      const next = qaMarkdownStreamState.pendingText;
      qaMarkdownStreamState.pendingText = null;
      if (typeof next === "string") {
        renderQaMarkdown(container, next);
      }
    });
  }

  function computeAiStreamCardSig() {
    const ai = state.aiStream;
    if (!ai) return "closed";
    return `${activeLocaleSig()}|${JSON.stringify(ai)}`;
  }

  function renderAiStreamCard() {
    trackRender("aiStreamCard", computeAiStreamCardSig, () => {
      const ai = state.aiStream;
      dom.aiStreamCard.hidden = !ai;
      if (!ai) return;

      const modeLower = String(ai.mode || "translate").toLowerCase();
      const isTranslate = modeLower.startsWith("tr");
      dom.aiModeBadge.textContent = isTranslate ? t("AI 翻译", "AI Translate") : t("AI 问答", "AI Q&A");

      if (ai.provider_name || ai.model) {
        dom.aiProviderBadge.hidden = false;
        dom.aiProviderBadge.textContent = [ai.provider_name, ai.model].filter(Boolean).join(" · ");
      } else {
        dom.aiProviderBadge.hidden = true;
        dom.aiProviderBadge.textContent = "";
      }

      const statusLower = String(ai.status || "").toLowerCase();
      const isBusy = statusLower === "streaming" || statusLower === "loading";
      const isCanceled = statusLower === "canceled" || statusLower === "cancelled";
      const isErr = statusLower === "error" || Boolean(ai.error);
      const isDone = statusLower === "done" || statusLower === "completed";

      dom.aiStatusPill.className = "panel-status-pill";
      if (isBusy) {
        dom.aiStatusPill.classList.add("is-busy");
        dom.aiStatusPill.textContent = t("生成中…", "Streaming…");
      } else if (isErr) {
        dom.aiStatusPill.classList.add("is-err");
        dom.aiStatusPill.textContent = t("失败", "Error");
      } else if (isCanceled) {
        dom.aiStatusPill.textContent = t("已取消", "Canceled");
      } else if (isDone || ai.output) {
        dom.aiStatusPill.classList.add("is-ok");
        dom.aiStatusPill.textContent = t("已完成", "Done");
      } else {
        dom.aiStatusPill.textContent = t("就绪", "Ready");
      }

      dom.aiTargetLang.hidden = !isTranslate;
      if (isTranslate && ai.target_lang) {
        dom.aiTargetLang.value = normalizeTargetLang(ai.target_lang);
      }

      const hasOutput = Boolean(ai.output && ai.output.length > 0);
      const hasSource = Boolean(ai.source_text && ai.source_text.trim().length > 0);
      dom.aiCancelBtn.hidden = !isBusy;
      dom.aiCancelBtn.textContent = t("取消", "Cancel");

      dom.aiRetryBtn.hidden = isBusy || !hasSource || (!isErr && !isCanceled);
      dom.aiRetryBtn.textContent = t("重试", "Retry");

      dom.aiReplaceBtn.hidden = isBusy || !hasOutput || !ai.can_replace;
      dom.aiReplaceBtn.textContent = t("替换原文本", "Replace");

      if (dom.aiOpenWindowBtn) {
        dom.aiOpenWindowBtn.hidden = isTranslate;
        dom.aiOpenWindowBtn.textContent = tKey("agent.open_window_short");
      }

      dom.aiCopyBtn.hidden = !hasOutput;
      dom.aiCopyBtn.textContent = t("复制", "Copy");

      if (hasSource) {
        dom.aiSourceLine.hidden = false;
        dom.aiSourceLine.textContent = `${t("输入：", "Source: ")}${String(ai.source_text).replace(/\s+/g, " ").trim()}`;
      } else {
        dom.aiSourceLine.hidden = true;
        dom.aiSourceLine.textContent = "";
      }

      if (ai.error) {
        dom.aiErrorBanner.hidden = false;
        dom.aiErrorBanner.textContent = ai.error;
      } else {
        dom.aiErrorBanner.hidden = true;
        dom.aiErrorBanner.textContent = "";
      }

      if (!isTranslate && hasOutput) {
        dom.aiOutputText.classList.add("is-markdown");
        if (dom.aiOutputText.dataset.mdSource !== ai.output || !isBusy) {
          dom.aiOutputText.dataset.mdSource = ai.output;
          scheduleQaMarkdownRender(dom.aiOutputText, ai.output, isBusy);
        }
      } else {
        resetQaMarkdownStreamState();
        dom.aiOutputText.classList.remove("is-markdown");
        delete dom.aiOutputText.dataset.mdSource;
        dom.aiOutputText.textContent = ai.output || (isBusy ? t("正在等待模型响应…", "Waiting for model response…") : "");
      }
      if (dom.aiCitationsBar && dom.aiCitationsHeader && dom.aiCitationsList) {
        const citations = Array.isArray(ai.citations) ? ai.citations : [];
        const hasNotice = typeof ai.rag_notice === "string" && ai.rag_notice.trim().length > 0;
        if (citations.length > 0 || hasNotice) {
          dom.aiCitationsBar.hidden = false;
          dom.aiCitationsHeader.textContent =
            ai.rag_notice ||
            (window.LumenI18n
              ? window.LumenI18n.tKey("rag.sources_header", { count: String(citations.length) })
              : `Local sources (${citations.length})`);
          dom.aiCitationsList.textContent = "";
          dom.aiCitationsList.hidden = citations.length === 0;
          const hint = window.LumenI18n
            ? window.LumenI18n.tKey("rag.citation_open_hint")
            : "Click to open inline preview";
          for (const c of citations) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "ai-citation-pill";
            btn.title = `${hint}\n${c.path || ""}`;
            const pageSuffix =
              typeof c.pdf_page === "number" && c.pdf_page > 0
                ? ` · ${window.LumenI18n ? window.LumenI18n.tKey("rag.page_label", { page: String(c.pdf_page) }) : `P.${c.pdf_page}`}`
                : "";
            btn.textContent = `[${c.index}] ${c.name || ""}${pageSuffix}`;
            btn.addEventListener("click", () => {
              postToHost({
                type: "open_citation_preview",
                path: c.path,
                query: ai.source_text || "",
                pdf_page: typeof c.pdf_page === "number" ? c.pdf_page : null,
              });
            });
            dom.aiCitationsList.appendChild(btn);
          }
        } else {
          dom.aiCitationsBar.hidden = true;
          dom.aiCitationsList.textContent = "";
        }
      }
      dom.aiCloseBtn.title = t("关闭 (Esc)", "Close (Esc)");
    });
  }

  function computeScriptOutputCardSig() {
    const script = state.scriptOutput;
    if (!script) return "closed";
    return `${activeLocaleSig()}|${script.script_id || ""}|${script.title || ""}|${script.exit_code}|${script.truncated ? 1 : 0}|${script.stdout || ""}|${script.stderr || ""}`;
  }

  function renderScriptOutputCard() {
    trackRender("scriptOutputCard", computeScriptOutputCardSig, () => {
      const script = state.scriptOutput;
      dom.scriptOutputCard.hidden = !script;
      if (!script) return;

      dom.scriptTitle.textContent = script.title || script.script_id || t("脚本输出", "Script Output");
      const exitOk = Number(script.exit_code) === 0;
      dom.scriptExitBadge.className = "panel-status-pill " + (exitOk ? "is-ok" : "is-err");
      dom.scriptExitBadge.textContent = `exit ${script.exit_code}`;

      if (script.truncated) {
        dom.scriptTruncatedBadge.hidden = false;
        dom.scriptTruncatedBadge.textContent = t("输出已截断", "Truncated");
      } else {
        dom.scriptTruncatedBadge.hidden = true;
        dom.scriptTruncatedBadge.textContent = "";
      }

      const stdoutText = String(script.stdout || "");
      const stderrText = String(script.stderr || "");
      dom.scriptStdout.hidden = stdoutText.length === 0;
      dom.scriptStdout.textContent = stdoutText;
      dom.scriptStderr.hidden = stderrText.length === 0;
      dom.scriptStderr.textContent = stderrText;
      dom.scriptEmptyNote.hidden = stdoutText.length > 0 || stderrText.length > 0;
      dom.scriptEmptyNote.textContent = t("脚本执行完成，无输出内容。", "Script finished with no output.");

      dom.scriptCopyBtn.textContent = t("复制输出", "Copy Output");
      dom.scriptCopyBtn.hidden = stdoutText.length === 0 && stderrText.length === 0;
      dom.scriptCloseBtn.title = t("关闭 (Esc)", "Close (Esc)");
    });
  }

  function computeScriptArgPromptCardSig() {
    if (!dom.scriptArgCard) return "none";
    const prompt = state.scriptArgPrompt;
    if (!prompt) return "closed";
    return `${activeLocaleSig()}|${prompt.script_id || ""}|${prompt.title || ""}|${prompt.alias || ""}|${prompt.placeholder || ""}`;
  }

  function renderScriptArgPromptCard() {
    trackRender("scriptArgPromptCard", computeScriptArgPromptCardSig, () => {
      if (!dom.scriptArgCard) return;
      const prompt = state.scriptArgPrompt;
      dom.scriptArgCard.hidden = !prompt;
      if (!prompt) return;

      dom.scriptArgBadge.textContent = t("脚本参数", "Script Argument");
      dom.scriptArgTitle.textContent = prompt.title || prompt.script_id || t("运行脚本", "Run Script");
      if (prompt.alias) {
        dom.scriptArgAlias.hidden = false;
        dom.scriptArgAlias.textContent = prompt.alias;
      } else {
        dom.scriptArgAlias.hidden = true;
        dom.scriptArgAlias.textContent = "";
      }
      dom.scriptArgInput.placeholder =
        prompt.placeholder || t("输入参数后按 Enter 运行…", "Enter argument and press Enter…");
      dom.scriptArgHint.textContent = t("Enter 运行 · Esc 取消", "Enter to run · Esc to cancel");
      dom.scriptArgCancelBtn.textContent = t("取消", "Cancel");
      dom.scriptArgSubmitBtn.textContent = t("运行", "Run");
      dom.scriptArgCloseBtn.title = t("取消 (Esc)", "Cancel (Esc)");
    });
  }

  function formatClipboardTime(rawTs) {
    const num = Number(rawTs);
    if (!Number.isFinite(num) || num <= 0) return "";
    const ms = num < 1e12 ? num * 1000 : num;
    const date = new Date(ms);
    if (Number.isNaN(date.getTime())) return "";
    const now = new Date();
    const sameDay =
      date.getFullYear() === now.getFullYear() &&
      date.getMonth() === now.getMonth() &&
      date.getDate() === now.getDate();
    try {
      const locale = isZh() ? "zh-CN" : "en-US";
      if (sameDay) {
        return date.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
      }
      return date.toLocaleString(locale, {
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return date.toISOString().slice(0, 16).replace("T", " ");
    }
  }

  function resolveClipboardDetailSelection() {
    if (!isClipboardSplitOpen()) return [];
    const selectedSet =
      state.clipboardSelectedIds.length > 1
        ? new Set(state.clipboardSelectedIds.map(String))
        : null;
    if (!selectedSet) {
      return [findSelectedClipboardItem()].filter(Boolean);
    }
    if (state.clipboardMultiSelect) {
      const byClipId = new Map();
      for (let index = 0; index < state.results.length; index++) {
        const row = state.results[index];
        if (row && row.kind === "clipboard_item") {
          const found = findSelectedClipboardItem(index);
          if (found) byClipId.set(String(getClipboardIdForRow(row)), found);
        }
      }
      return state.clipboardSelectedIds
        .map((id) => byClipId.get(String(id)))
        .filter(Boolean);
    }
    return state.results
      .flatMap((row, index) =>
        row && row.kind === "clipboard_item" && selectedSet.has(String(getClipboardIdForRow(row)))
          ? [findSelectedClipboardItem(index)]
          : []
      )
      .filter(Boolean);
  }

  function computeClipboardDetailPaneSig() {
    if (!dom.clipboardDetailPane) return "none";
    const selection = resolveClipboardDetailSelection();
    if (selection.length === 0) return "closed";
    const clipsSig = selection
      .map((c) =>
        [
          c.id || "",
          c.kind || "",
          c.source_app || "",
          c.pinned ? 1 : 0,
          c.expires_at_ms || 0,
          c.alias || "",
          c.captured_at || "",
          c.text || "",
          c.ocr_text || "",
          c.match_kind || "",
          c.match_excerpt || "",
          c.preview || "",
          c.image_data_uri || "",
          Array.isArray(c.paths) ? c.paths.join("\0") : "",
        ].join("\t")
      )
      .join("\n");
    return `${activeLocaleSig()}|${activeKbSig()}|${state.clipboardMultiSelect ? 1 : 0}|${state.clipboardEditingId || ""}|${clipsSig}`;
  }

  function renderClipboardDetailPane() {
    trackRender("clipboardDetailPane", computeClipboardDetailPaneSig, () => {
      if (!dom.clipboardDetailPane) return;
      const selection = resolveClipboardDetailSelection();
      const item = selection[0] || null;
      dom.clipboardDetailPane.hidden = !item;
      if (dom.resultsPane) {
        dom.resultsPane.classList.toggle("is-clipboard-split", Boolean(item));
      }
      if (!item) return;

      const actionsEl =
        dom.clipboardDetailActions ||
        (dom.clipboardDetailPane.querySelector
          ? dom.clipboardDetailPane.querySelector(".clipboard-detail-actions")
          : null);
      if (actionsEl) {
        actionsEl.hidden = selection.length > 1;
      }

      dom.clipboardDetailText.hidden = true;
      if (dom.clipboardDetailMatchExcerpt) {
        dom.clipboardDetailMatchExcerpt.hidden = true;
        dom.clipboardDetailMatchExcerpt.textContent = "";
      }
      if (dom.clipboardDetailOcrBlock) {
        dom.clipboardDetailOcrBlock.hidden = true;
      }
      if (dom.clipboardEditWrap) {
        dom.clipboardEditWrap.hidden = true;
      }
      dom.clipboardDetailImageWrap.hidden = true;
      dom.clipboardDetailFiles.hidden = true;
      dom.clipboardDetailFiles.textContent = "";

      if (selection.length > 1) {
        if (dom.clipboardDetailSourceIcon) {
          dom.clipboardDetailSourceIcon.hidden = true;
          dom.clipboardDetailSourceIcon.removeAttribute("src");
        }
        dom.clipboardDetailSource.textContent = t(
          `已选 ${selection.length} 项`,
          `${selection.length} selected`
        );
        dom.clipboardDetailTime.textContent = "";
        dom.clipboardDetailAlias.hidden = true;
        dom.clipboardDetailPinned.hidden = true;
        if (dom.clipboardDetailExpiring) {
          dom.clipboardDetailExpiring.hidden = true;
        }
        dom.clipboardDetailText.hidden = false;
        dom.clipboardDetailText.replaceChildren();
        for (const clip of selection) {
          const uri = sanitizeIconUri(clip.image_data_uri);
          const node = document.createElement(uri ? "img" : "div");
          if (uri) {
            node.className = "clipboard-detail-image";
            node.draggable = false;
            node.src = uri;
            node.alt = clip.preview || t("图片", "Image");
          } else {
            node.textContent =
              clip.text ||
              (Array.isArray(clip.paths) ? clip.paths.join("\n") : "") ||
              clip.preview ||
              "";
          }
          dom.clipboardDetailText.appendChild(node);
        }
        return;
      }

      const kindLower = String(item.kind || "").toLowerCase();
      const fallbackSource = kindLower.includes("img") || kindLower.includes("image")
        ? t("剪贴板图片", "Clipboard Image")
        : kindLower.includes("file")
        ? t("剪贴板文件", "Clipboard Files")
        : t("剪贴板文本", "Clipboard Text");
      if (dom.clipboardDetailSourceIcon) {
        const detailIconUri = sanitizeIconUri(item.source_app_icon);
        if (detailIconUri) {
          dom.clipboardDetailSourceIcon.src = detailIconUri;
          dom.clipboardDetailSourceIcon.hidden = false;
        } else {
          dom.clipboardDetailSourceIcon.hidden = true;
          dom.clipboardDetailSourceIcon.removeAttribute("src");
        }
      }
      dom.clipboardDetailSource.textContent = item.source_app || fallbackSource;
      dom.clipboardDetailPinned.hidden = !item.pinned;
      dom.clipboardDetailPinned.textContent = t("已置顶", "Pinned");
      if (dom.clipboardDetailExpiring) {
        const expiring = isExpiringClipboardItem(item);
        dom.clipboardDetailExpiring.hidden = !expiring;
        if (expiring) {
          dom.clipboardDetailExpiring.textContent = tKeyWithFallback(
            "clipboard.badge.expiring",
            "敏感 · 自动过期",
            "Auto-expires"
          );
        }
      }

      if (item.alias) {
        dom.clipboardDetailAlias.hidden = false;
        dom.clipboardDetailAlias.textContent = item.alias;
      } else {
        dom.clipboardDetailAlias.hidden = true;
        dom.clipboardDetailAlias.textContent = "";
      }

      dom.clipboardDetailTime.textContent = formatClipboardTime(item.captured_at);

      const imgUri = sanitizeIconUri(item.image_data_uri);
      const paths = Array.isArray(item.paths) ? item.paths.filter(Boolean) : [];
      const isImageKind = kindLower.includes("img") || kindLower.includes("image");
      const isFilesKind = paths.length > 0 || kindLower.includes("file");
      const isTextKind = isClipboardTextItem(item);
      if (state.clipboardEditingId && (state.clipboardEditingId !== item.id || !isTextKind)) {
        state.clipboardEditingId = null;
      }
      const editingThis = isClipboardEditing() && state.clipboardEditingId === item.id && isTextKind;

      if (dom.clipboardDetailMatchExcerpt) {
        const excerptText =
          !editingThis && item.match_excerpt ? String(item.match_excerpt).trim() : "";
        if (excerptText) {
          dom.clipboardDetailMatchExcerpt.hidden = false;
          dom.clipboardDetailMatchExcerpt.textContent = excerptText;
        } else {
          dom.clipboardDetailMatchExcerpt.hidden = true;
          dom.clipboardDetailMatchExcerpt.textContent = "";
        }
      }

      if (editingThis && dom.clipboardEditWrap) {
        dom.clipboardEditWrap.hidden = false;
        if (dom.clipboardEditHint) {
          dom.clipboardEditHint.textContent = t(
            "Ctrl+Enter 保存 · Esc 取消",
            "Ctrl+Enter Save · Esc Cancel"
          );
        }
        if (dom.clipboardEditSaveBtn) {
          dom.clipboardEditSaveBtn.textContent = t("保存", "Save");
        }
        if (dom.clipboardEditCancelBtn) {
          dom.clipboardEditCancelBtn.textContent = t("取消", "Cancel");
        }
      } else if (imgUri) {
        dom.clipboardDetailImageWrap.hidden = false;
        dom.clipboardDetailImage.draggable = false;
        dom.clipboardDetailImage.src = imgUri;
        dom.clipboardDetailImage.alt = item.preview || t("剪贴板图片预览", "Clipboard image preview");
      }
      if (dom.clipboardDetailOcrBlock) {
        const ocrText =
          !editingThis && (isImageKind || Boolean(imgUri)) && item.ocr_text
            ? String(item.ocr_text).trim()
            : "";
        if (ocrText) {
          dom.clipboardDetailOcrBlock.hidden = false;
          if (dom.clipboardDetailOcrTitle) {
            dom.clipboardDetailOcrTitle.textContent = tKeyWithFallback(
              "clipboard.ocr.recognized_title",
              "识别文字（离线 OCR）",
              "Recognized Text (OCR)"
            );
          }
          if (dom.clipboardDetailOcrCopyBtn) {
            dom.clipboardDetailOcrCopyBtn.textContent = tKeyWithFallback(
              "clipboard.ocr.copy_text",
              "复制文字",
              "Copy Text"
            );
          }
          if (dom.clipboardDetailOcrText) {
            dom.clipboardDetailOcrText.textContent = ocrText;
          }
        } else {
          dom.clipboardDetailOcrBlock.hidden = true;
          if (dom.clipboardDetailOcrText) {
            dom.clipboardDetailOcrText.textContent = "";
          }
        }
      }
      if (!editingThis && paths.length > 0) {
        dom.clipboardDetailFiles.hidden = false;
        for (const filePath of paths) {
          const li = document.createElement("li");
          li.className = "clipboard-detail-file-item";
          const parts = String(filePath).split(/[\\/]/);
          const nameEl = document.createElement("span");
          nameEl.className = "clipboard-detail-file-name";
          nameEl.textContent = parts[parts.length - 1] || String(filePath);
          const pathEl = document.createElement("span");
          pathEl.className = "clipboard-detail-file-path";
          pathEl.textContent = String(filePath);
          pathEl.title = String(filePath);
          li.appendChild(nameEl);
          li.appendChild(pathEl);
          dom.clipboardDetailFiles.appendChild(li);
        }
      } else if (!editingThis && !imgUri) {
        dom.clipboardDetailText.hidden = false;
        const inlineClipKey = kbLabel("panel.toggle_inline_preview", "Ctrl+Y");
        dom.clipboardDetailText.textContent = isImageKind
          ? (inlineClipKey
              ? t(`剪贴板图片已保存，按 ${inlineClipKey} 或点击下方「放大预览」查看完整图像。`, `Clipboard image captured. Press ${inlineClipKey} or click Preview below for full view.`)
              : t("剪贴板图片已保存，点击下方「放大预览」查看完整图像。", "Clipboard image captured. Click Preview below for full view."))
          : (item.text || item.preview || "");
      }

      const snippetContent =
        item.text ||
        (paths.length > 0 ? paths.join("\n") : "") ||
        item.preview ||
        "";
      const clipCopyKey = kbLabel("panel.clipboard_quick_action", "Shift+↵");
      const clipPreviewKey = kbLabel("panel.toggle_inline_preview", "Ctrl+Y");
      dom.clipboardCopyBtn.textContent = clipCopyKey
        ? t(`复制 (${clipCopyKey})`, `Copy (${clipCopyKey})`)
        : t("复制", "Copy");
      if (dom.clipboardOcrBtn) {
        const showOcr = canRunClipboardOcrOnItem(item) && !editingThis;
        dom.clipboardOcrBtn.hidden = !showOcr;
        if (showOcr) {
          dom.clipboardOcrBtn.textContent = tKeyWithFallback(
            "clipboard.action.ocr",
            "识别图片文字（离线 OCR）",
            "Copy Text from Image (OCR)"
          );
        }
      }
      if (dom.clipboardEditBtn) {
        dom.clipboardEditBtn.hidden = !isTextKind || editingThis;
        dom.clipboardEditBtn.textContent = t("编辑", "Edit");
      }
      if (dom.clipboardSelectModeBtn) {
        dom.clipboardSelectModeBtn.textContent = state.clipboardMultiSelect
          ? t("完成多选", "Done")
          : t("多选", "Select");
        dom.clipboardSelectModeBtn.classList.toggle("is-active", state.clipboardMultiSelect);
      }
      if (dom.clipboardPreviewBtn) {
        dom.clipboardPreviewBtn.hidden = !(Boolean(imgUri) || isImageKind || isFilesKind);
        dom.clipboardPreviewBtn.textContent = clipPreviewKey
          ? t(`放大预览 (${clipPreviewKey})`, `Preview (${clipPreviewKey})`)
          : t("放大预览", "Preview");
      }
      dom.clipboardSaveSnippetBtn.textContent = t("存为短语…", "Save as Snippet…");
      dom.clipboardSaveSnippetBtn.disabled = !snippetContent.trim();
      dom.clipboardPinBtn.textContent = item.pinned
        ? t("取消置顶", "Unpin")
        : t("置顶", "Pin");
      dom.clipboardDeleteBtn.textContent = t("删除", "Delete");
      dom.clipboardClearUnpinnedBtn.textContent = t("清空未置顶", "Clear Unpinned");
    });
  }

  function renderBrowserTabDetailPane() {
    if (!dom.browserTabDetailPane) return;
    const open = isBrowserTabSplitOpen();
    const row = open ? findSelectedBrowserTabRow() : null;
    dom.browserTabDetailPane.hidden = !row;
    if (dom.resultsPane) {
      dom.resultsPane.classList.toggle("is-tab-split", Boolean(row));
    }
    if (!row) return;
    const subtitleParts = String(row.subtitle || "")
      .split("·")
      .map((s) => s.trim())
      .filter(Boolean);
    const browserName = subtitleParts[0] || t("浏览器", "Browser");
    const isActiveTab =
      String(row.category_badge || "").includes("当前") ||
      String(row.category_badge || "").toLowerCase().includes("active");
    if (dom.browserTabDetailBrowser) {
      dom.browserTabDetailBrowser.textContent = browserName;
    }
    if (dom.browserTabDetailActive) {
      dom.browserTabDetailActive.hidden = !isActiveTab;
      dom.browserTabDetailActive.textContent = t("当前活跃", "Active Tab");
    }
    if (dom.browserTabDetailMeta) {
      dom.browserTabDetailMeta.textContent = subtitleParts.slice(1).join(" · ");
    }
    if (dom.browserTabDetailTitle) {
      dom.browserTabDetailTitle.textContent = row.title || "";
    }
    const urlText = String(row.path || "").trim();
    if (dom.browserTabDetailUrlCard) {
      dom.browserTabDetailUrlCard.hidden = false;
    }
    if (dom.browserTabDetailDomain) {
      let hostLabel = browserName;
      if (urlText) {
        try {
          hostLabel = new URL(urlText).hostname.replace(/^www\./i, "") || urlText;
        } catch (_) {
          hostLabel = urlText;
        }
      }
      dom.browserTabDetailDomain.textContent = hostLabel;
    }
    if (dom.browserTabDetailUrl) {
      dom.browserTabDetailUrl.textContent =
        urlText ||
        t(
          "选中后按 Enter 或点击下方按钮直接切换到该浏览器标签页。",
          "Press Enter or click below to switch straight to this browser tab."
        );
    }
    if (dom.browserTabActivateBtn) {
      dom.browserTabActivateBtn.textContent = t("跳转到此标签页 (Enter)", "Switch to This Tab (Enter)");
    }
    if (dom.browserTabCopyUrlBtn) {
      dom.browserTabCopyUrlBtn.textContent = t("复制链接", "Copy URL");
    }
    if (dom.browserTabCloseBtn) {
      dom.browserTabCloseBtn.textContent = t("关闭标签页", "Close");
    }
  }

  function runSelectedBrowserTabContextAction(actionId) {
    const row = findSelectedBrowserTabRow();
    if (!row) return;
    postToHost({
      type: "run_context_action",
      action_id: actionId,
      index: state.selectedIndex,
      expected_id: row.id != null ? String(row.id) : null,
      results_gen: state.resultsGen,
    });
  }

  function currentContextTargetPath() {
    const selected = state.results[state.selectedIndex];
    if (selected && selected.path) return selected.path;
    if (selected && selected.id) return selected.id;
    return "";
  }

  function renderContextMenu() {
    const open = isContextMenuOpen();
    dom.contextOverlay.hidden = !open;
    if (dom.mainBody) {
      dom.mainBody.classList.toggle("is-context-open", open);
    }
    if (!open) return;

    dom.contextList.textContent = "";
    const items = state.contextItems || [];
    if (state.contextSelectedIndex >= items.length) {
      state.contextSelectedIndex = Math.max(0, items.length - 1);
    }

    items.forEach((item, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "context-row" +
        (idx === state.contextSelectedIndex ? " is-selected" : "") +
        (item.destructive ? " is-destructive" : "");
      btn.setAttribute("role", "menuitem");

      const label = document.createElement("span");
      label.className = "context-label";
      label.textContent = item.label;
      btn.appendChild(label);

      if (item.shortcut) {
        const kbd = document.createElement("kbd");
        kbd.textContent = item.shortcut;
        btn.appendChild(kbd);
      }

      btn.addEventListener("click", () => {
        postToHost({
          type: "run_context_action",
          action_id: item.id,
          path: currentContextTargetPath(),
        });
      });

      dom.contextList.appendChild(btn);
    });

    const activeRow = dom.contextList.querySelector(".context-row.is-selected");
    if (activeRow && typeof activeRow.scrollIntoView === "function") {
      activeRow.scrollIntoView({ block: "nearest" });
    }
  }

  function formatEta(etaMs) {
    const ms = Number(etaMs);
    if (!Number.isFinite(ms) || ms <= 0) return "";
    const totalSec = Math.max(1, Math.round(ms / 1000));
    if (totalSec < 60) {
      return isZh() ? `剩余 ${totalSec}s` : `ETA ${totalSec}s`;
    }
    const mins = Math.floor(totalSec / 60);
    const secs = totalSec % 60;
    return isZh()
      ? `剩余 ${mins}m${secs > 0 ? ` ${secs}s` : ""}`
      : `ETA ${mins}m${secs > 0 ? ` ${secs}s` : ""}`;
  }

  function formatScanPhase(phase) {
    const raw = String(phase || "").trim();
    const norm = raw.toLowerCase();
    if (!norm || norm === "scan" || norm === "scanning") return t("扫描中", "Scanning");
    if (norm === "walk" || norm === "walking") return t("遍历中", "Walking");
    if (norm === "commit" || norm === "committing" || norm === "write" || norm === "writing") {
      return t("写入索引", "Committing");
    }
    if (norm === "mft" || norm === "ntfs") return t("MFT 扫描", "MFT Scan");
    return raw;
  }

  function renderIndexStatus() {
    hotPathSigs.footer = null;
    const idxStatus = state.indexStatus || {};
    dom.statusDot.classList.remove("is-indexing", "is-pending");
    dom.statusText.title = "";
    dom.statusText.onclick = null;
    if (dom.statusText.style) {
      dom.statusText.style.cursor = "";
    }

    if (state.results.length > 0 && state.searchDiagnostic && state.searchDiagnostic.title) {
      const diag = state.searchDiagnostic;
      dom.statusDot.classList.add(diag.kind === "indexing" ? "is-indexing" : "is-pending");
      const actionSuffix = diag.action_tab ? t(" · 点击设置", " · Settings") : "";
      const summary = diag.title + actionSuffix;
      dom.statusText.textContent = summary;
      dom.statusText.title = diag.detail || diag.title;
      if (diag.action_tab) {
        if (dom.statusText.style) {
          dom.statusText.style.cursor = "pointer";
        }
        dom.statusText.onclick = () => {
          postToHost({ type: "open_settings", tab: diag.action_tab });
        };
      }
      return;
    }

    const scan = idxStatus.scan_progress || null;
    const content = idxStatus.content_coverage || null;
    const semantic = idxStatus.semantic_coverage || null;
    const image = idxStatus.image_coverage || null;
    const watcherState = String(idxStatus.watcher_state || "").toLowerCase();

    if (idxStatus.file_indexing_enabled === false) {
      const i18nVal = window.LumenI18n ? window.LumenI18n.tKey("status.file_indexing_off") : "";
      const text =
        i18nVal && i18nVal !== "status.file_indexing_off"
          ? i18nVal
          : t("文件索引已关闭", "File indexing off");
      dom.statusText.textContent = text;
      dom.statusText.title = text;
      return;
    }

    if (idxStatus.indexing_paused) {
      dom.statusDot.classList.add("is-pending");
      const countPart = idxStatus.total_items > 0 ? ` · ${idxStatus.total_items}` : "";
      const text = t(`索引已暂停${countPart}`, `Indexing paused${countPart}`);
      dom.statusText.textContent = text;
      dom.statusText.title = text;
      return;
    }

    const scanPhaseLower = scan ? String(scan.phase || "").trim().toLowerCase() : "";
    const scanActive = Boolean(
      scan && scanPhaseLower !== "done" && (scan.processed > 0 || scan.phase)
    );
    if (idxStatus.indexing || scanActive) {
      dom.statusDot.classList.add("is-indexing");
      if (scan) {
        const phaseLabel = formatScanPhase(scan.phase);
        const processed = Number(scan.processed) || 0;
        const total = Number(scan.total) || 0;
        const countPart = total > 0 ? ` ${processed}/${total}` : processed > 0 ? ` ${processed}` : "";
        const etaPart = formatEta(scan.eta_ms);
        const text = etaPart ? `${phaseLabel}${countPart} · ${etaPart}` : `${phaseLabel}${countPart}`;
        dom.statusText.textContent = text;
        dom.statusText.title = text;
      } else {
        const countPart = idxStatus.total_items > 0 ? ` · ${idxStatus.total_items}` : "";
        const text = idxStatus.message || t(`索引中${countPart}`, `Indexing${countPart}`);
        dom.statusText.textContent = text;
        dom.statusText.title = text;
      }
      return;
    }

    const activeParts = [];
    const contentActive = Boolean(
      content && !content.paused && (content.running || (Number(content.pending) || 0) > 0)
    );
    if (contentActive) {
      const checked = Number(content.checked) || 0;
      const total = Number(content.total) || 0;
      activeParts.push(
        total > 0
          ? t(`正文 ${checked}/${total}`, `Content ${checked}/${total}`)
          : t(`正文 ${checked}`, `Content ${checked}`)
      );
    }

    const semanticActive = Boolean(
      semantic &&
      !semantic.paused &&
      (semantic.running || (semantic.documents_enabled && semantic.pending))
    );
    if (semanticActive) {
      const embedded = Number(semantic.embedded_chunks) || 0;
      const limit = Number(semantic.chunk_limit) || 0;
      activeParts.push(
        limit > 0
          ? t(`语义 ${embedded}/${limit}`, `Semantic ${embedded}/${limit}`)
          : t(`语义 ${embedded}`, `Semantic ${embedded}`)
      );
    }

    const imageActive = Boolean(image && (image.running || image.pending));
    if (imageActive) {
      const vectors = Number(image.vectors) || 0;
      const limit = Number(image.vector_limit) || 0;
      activeParts.push(
        limit > 0
          ? t(`图片 ${vectors}/${limit}`, `Images ${vectors}/${limit}`)
          : t(`图片 ${vectors}`, `Images ${vectors}`)
      );
    }

    if (activeParts.length > 0) {
      dom.statusDot.classList.add("is-indexing");
      const text = activeParts.join(" · ");
      dom.statusText.textContent = text;
      dom.statusText.title = text;
      return;
    }

    if (watcherState === "error" || watcherState === "degraded") {
      dom.statusDot.classList.add("is-pending");
      const countPart = idxStatus.total_items > 0 ? ` · ${idxStatus.total_items}` : "";
      const text = t(`监控异常${countPart}`, `Watcher issue${countPart}`);
      dom.statusText.textContent = text;
      dom.statusText.title = idxStatus.watcher_error || text;
      return;
    }

    if (idxStatus.ready) {
      const countText = idxStatus.total_items > 0
        ? (window.LumenI18n
            ? window.LumenI18n.tKey("index.ready_count", { count: idxStatus.total_items })
            : t(`已就绪 · ${idxStatus.total_items} 项`, `Ready · ${idxStatus.total_items} items`))
        : t("已就绪", "Ready");
      const text = idxStatus.message || countText;
      dom.statusText.textContent = text;
      dom.statusText.title = text;
    } else {
      dom.statusDot.classList.add("is-pending");
      const text = idxStatus.message || t("准备索引…", "Preparing index…");
      dom.statusText.textContent = text;
      dom.statusText.title = text;
    }
  }

  let lastFooterLegendKey = "";

  function computeFooterSig() {
    const hasQueryText = Boolean(dom.searchInput && dom.searchInput.value.trim());
    const noResultsPanel =
      state.results.length === 0 &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen();
    const emptyPanel = noResultsPanel && !hasQueryText;
    const history = state.panelMode === "clipboard";
    const clipFooterDelVisible = Boolean(
      history && state.results.length > 0 && !isContextMenuOpen()
    );
    const fileDialogKind =
      !history && state.fileDialogBanner
        ? String(state.fileDialogBanner.kind || "").toLowerCase()
        : "";
    const hasResultsDiag =
      state.results.length > 0 && Boolean(state.searchDiagnostic && state.searchDiagnostic.title);
    const diagSig = hasResultsDiag ? JSON.stringify(state.searchDiagnostic) : "";
    const fileSortVisible = isFileSortControlVisible();
    const fileSortVal = normalizeSearchSort(state.fileSort);
    return `${activeLocaleSig()}|${activeKbSig()}|${noResultsPanel ? 1 : 0}|${emptyPanel ? 1 : 0}|${history ? 1 : 0}|${clipFooterDelVisible ? 1 : 0}|${fileSortVisible ? 1 : 0}|${fileSortVal}|${state.fileSortMenuOpen ? 1 : 0}|${fileDialogKind}|${diagSig}|${JSON.stringify(state.indexStatus || null)}`;
  }

  function renderFileSortControl() {
    if (!dom.fileSortControl || !dom.fileSortBtn) return;
    const visible = isFileSortControlVisible();
    dom.fileSortControl.hidden = !visible;
    if (!visible) {
      if (state.fileSortMenuOpen) {
        state.fileSortMenuOpen = false;
        postToHost({ type: "set_file_sort_menu_open", open: false });
      }
      dom.fileSortBtn.setAttribute("aria-expanded", "false");
      if (dom.fileSortMenu) {
        dom.fileSortMenu.hidden = true;
      }
      return;
    }

    const effective = normalizeSearchSort(state.fileSort);
    const pillLabels = {
      relevance: tKeyWithFallback("sort.label", "排序", "Sort"),
      time_desc: tKeyWithFallback("sort.pill.time_desc", "时间 ↓", "Time ↓"),
      time_asc: tKeyWithFallback("sort.pill.time_asc", "时间 ↑", "Time ↑"),
      size_desc: tKeyWithFallback("sort.pill.size_desc", "大小 ↓", "Size ↓"),
      size_asc: tKeyWithFallback("sort.pill.size_asc", "大小 ↑", "Size ↑"),
    };
    const optionLabels = {
      relevance: tKeyWithFallback("sort.relevance", "相关度", "Relevance"),
      time_desc: tKeyWithFallback("sort.time_desc", "修改时间：最新", "Modified: Newest"),
      time_asc: tKeyWithFallback("sort.time_asc", "修改时间：最早", "Modified: Oldest"),
      size_desc: tKeyWithFallback("sort.size_desc", "文件大小：从大到小", "Size: Largest"),
      size_asc: tKeyWithFallback("sort.size_asc", "文件大小：从小到大", "Size: Smallest"),
    };
    const sortTitle = tKeyWithFallback("sort.label", "排序", "Sort");
    const pillText = pillLabels[effective] || sortTitle;
    const menuOpen = Boolean(state.fileSortMenuOpen);

    dom.fileSortBtn.classList.toggle("is-active", effective !== "relevance");
    dom.fileSortBtn.dataset.sort = effective;
    dom.fileSortBtn.setAttribute("aria-expanded", menuOpen ? "true" : "false");
    dom.fileSortBtn.setAttribute("aria-label", `${sortTitle}: ${optionLabels[effective] || pillText}`);
    dom.fileSortBtn.title = `${sortTitle}: ${optionLabels[effective] || pillText}`;
    if (dom.fileSortLabel) {
      dom.fileSortLabel.textContent = pillText;
    }

    if (dom.fileSortMenu) {
      dom.fileSortMenu.hidden = !menuOpen;
      dom.fileSortMenu.setAttribute("aria-label", sortTitle);
      const options =
        typeof dom.fileSortMenu.querySelectorAll === "function"
          ? dom.fileSortMenu.querySelectorAll(".file-sort-option")
          : Array.isArray(dom.fileSortMenu.children)
          ? dom.fileSortMenu.children
          : [];
      for (const opt of options) {
        const key = normalizeSearchSort(
          (opt.dataset && opt.dataset.sort) ||
            (typeof opt.getAttribute === "function" && opt.getAttribute("data-sort")) ||
            ""
        );
        const active = key === effective;
        opt.textContent = optionLabels[key] || key;
        opt.classList.toggle("is-active", active);
        opt.setAttribute("aria-checked", active ? "true" : "false");
      }
    }
  }

  function renderFooter() {
    trackRender("footer", computeFooterSig, () => {
      renderIndexStatus();

      const hasQueryText = Boolean(dom.searchInput && dom.searchInput.value.trim());
      const noResultsPanel =
        state.results.length === 0 &&
        !isAiStreamOpen() &&
        !isScriptOutputOpen() &&
        !isScriptArgPromptOpen();
      const emptyPanel = noResultsPanel && !hasQueryText;

      const discoverLabel = window.LumenI18n
        ? window.LumenI18n.tKey("footer.commands_filters")
        : t("命令与筛选", "Commands & Filters");
      const discoverHelp = window.LumenI18n
        ? window.LumenI18n.tKey("footer.commands_filters_help")
        : t(
            "输入 ? 查看全部命令与筛选语法（s: 大小、m: 时间、kind: 类型、ext: 扩展名）",
            "Type ? to browse commands & filters (s: size, m: modified, kind:, ext:)"
          );
      const scopeLabel = window.LumenI18n ? window.LumenI18n.tKey("footer.scope") : t("进目录", "Scope");
      const floatLabel = window.LumenI18n ? window.LumenI18n.tKey("footer.float") : t("弹窗", "Float");
      const escActionLabel = emptyPanel ? t("关闭", "Close") : t("清空", "Clear");
      const kbSig = keybindings ? keybindings.signature() : "";
      const history = state.panelMode === "clipboard";
      const isOpenFileDialog = Boolean(
        !history &&
          state.fileDialogBanner &&
          String(state.fileDialogBanner.kind || "").toLowerCase() === "open"
      );
      const openDialogHint = isOpenFileDialog
        ? window.LumenI18n
          ? window.LumenI18n.tKey("quick_switch.open_hint")
          : t("回车或右键填入文件", "Enter or right-click to fill file")
        : "";
      if (dom.clipboardFooterDeleteBtn) {
        dom.clipboardFooterDeleteBtn.hidden = !history || !state.results.length || isContextMenuOpen();
        dom.clipboardFooterDeleteBtn.textContent = t("删除 Del", "Delete Del");
      }
      const footerKey = history
        ? `history|${state.locale || ""}`
        : noResultsPanel
        ? `nores|${emptyPanel ? "empty" : "zero"}|${discoverLabel}|${escActionLabel}|${kbSig}|${openDialogHint}`
        : `active|${state.locale || ""}|${scopeLabel}|${floatLabel}|${kbSig}|${openDialogHint}`;

      if (footerKey !== lastFooterLegendKey) {
        lastFooterLegendKey = footerKey;
        dom.footerLegend.textContent = "";
        if (history) {
          dom.footerLegend.textContent = t(
            "Ctrl 点选多项 · Shift 连选 · ↵ 粘贴/复制 · Ctrl+↵ 粘贴并返回",
            "Ctrl+click multi-select · Shift range · ↵ Paste/Copy · Ctrl+↵ Paste & return"
          );
        } else if (noResultsPanel) {
          const discoverBtn = document.createElement("button");
          discoverBtn.type = "button";
          discoverBtn.id = "footer-discover-btn";
          discoverBtn.className = "legend-btn";
          discoverBtn.title = discoverHelp;
          discoverBtn.setAttribute("aria-label", discoverLabel);
          discoverBtn.addEventListener("mousedown", (ev) => ev.preventDefault());
          discoverBtn.addEventListener("click", () => {
            if (!dom.searchInput) return;
            dom.searchInput.value = "?";
            dom.searchInput.focus();
            if (typeof dom.searchInput.setSelectionRange === "function") {
              dom.searchInput.setSelectionRange(1, 1);
            }
            state.navigatedSelection = false;
            emitQueryChanged();
          });
          const qKbd = document.createElement("kbd");
          qKbd.textContent = "?";
          const qSpan = document.createElement("span");
          qSpan.textContent = discoverLabel;
          discoverBtn.appendChild(qKbd);
          discoverBtn.appendChild(qSpan);
          dom.footerLegend.appendChild(discoverBtn);

          const sep = document.createElement("span");
          sep.className = "legend-sep";
          sep.textContent = "·";
          dom.footerLegend.appendChild(sep);

          if (openDialogHint) {
            const hintItem = document.createElement("span");
            hintItem.className = "legend-item";
            hintItem.textContent = openDialogHint;
            dom.footerLegend.appendChild(hintItem);

            const hintSep = document.createElement("span");
            hintSep.className = "legend-sep";
            hintSep.textContent = "·";
            dom.footerLegend.appendChild(hintSep);
          }

          const escItem = document.createElement("span");
          escItem.className = "legend-item";
          const escKbd = document.createElement("kbd");
          escKbd.textContent = "Esc";
          const escSpan = document.createElement("span");
          escSpan.textContent = escActionLabel;
          escItem.appendChild(escKbd);
          escItem.appendChild(escSpan);
          dom.footerLegend.appendChild(escItem);
        } else {
          const previewKey = kbLabel("panel.toggle_inline_preview", "Ctrl+Y");
          const menuKey = kbLabel("panel.toggle_context_menu", "Ctrl+K");
          const pairs = isOpenFileDialog
            ? [
                ["↑↓", t("选择", "Select")],
                ["↵", openDialogHint],
              ]
            : [
                ["↑↓", t("选择", "Select")],
                ["↵", isZh() ? "打开/定位" : t("打开", "Open")],
                ["Tab", scopeLabel],
              ];
          if (previewKey) {
            pairs.push([previewKey, t("预览", "Preview")]);
          }
          pairs.push([t("空格", "Space"), floatLabel]);
          if (menuKey) {
            pairs.push([menuKey, t("动作", "Actions")]);
          }

          pairs.forEach(([key, desc], idx) => {
            if (idx > 0) {
              const sep = document.createElement("span");
              sep.className = "legend-sep";
              sep.textContent = "·";
              dom.footerLegend.appendChild(sep);
            }
            const item = document.createElement("span");
            item.className = "legend-item";
            const kbd = document.createElement("kbd");
            kbd.textContent = key;
            const span = document.createElement("span");
            span.textContent = desc;
            item.appendChild(kbd);
            item.appendChild(span);
            dom.footerLegend.appendChild(item);
          });
        }
      }

      const settingsKey = kbLabel("panel.open_settings", "Ctrl+,");
      const settingsLabel = settingsKey
        ? t(`设置 (${settingsKey})`, `Settings (${settingsKey})`)
        : t("设置", "Settings");
      dom.openSettingsBtn.title = settingsLabel;
      dom.openSettingsBtn.setAttribute("aria-label", settingsLabel);
      renderFileSortControl();
    });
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
    }, 2600);
  }

  function syncSelectedRowId() {
    const row = state.results[state.selectedIndex];
    state.selectedRowId = row && row.id != null ? String(row.id) : null;
  }

  function hasPendingQueryAck() {
    return clientQueryGen > lastAckedQueryGen;
  }

  function postActivateRow(index, alternate) {
    if (hasPendingQueryAck()) {
      return false;
    }
    const row = state.results[index];
    if (!row) {
      return false;
    }
    if (
      !alternate &&
      row.kind === "command_hint" &&
      typeof row.path === "string" &&
      row.path.length > 0
    ) {
      syncQueryFromHost(row.path, true);
    }
    postToHost({
      type: "activate",
      index,
      alternate: Boolean(alternate),
      expected_id: row.id != null ? String(row.id) : null,
      results_gen: state.resultsGen,
    });
    return true;
  }

  function scopeStackMatches(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
      return false;
    }
    for (let i = 0; i < a.length; i++) {
      if ((a[i] && a[i].path) !== (b[i] && b[i].path)) {
        return false;
      }
    }
    return true;
  }

  function applyAmbientStateFields(msg) {
    state.overlay = msg.overlay || { type: "none" };
    state.fileDialogBanner = msg.file_dialog_banner || null;
    state.quickSwitchFolders = Array.isArray(msg.quick_switch_folders) ? msg.quick_switch_folders : [];
    state.hotkeyStatus = msg.hotkey_status || state.hotkeyStatus;
    if (keybindings && Array.isArray(msg.keybindings) && msg.keybindings.length > 0) {
      keybindings.update(msg.keybindings);
    }
    state.defaultFileAction = msg.default_file_action || "open";
    state.darkMode = typeof msg.dark_mode === "boolean" ? msg.dark_mode : null;
    state.themeMode = msg.theme_mode || state.themeMode || "system";
    state.backdropActive = Boolean(msg.backdrop_active);
    state.locale = msg.locale || state.locale;
    state.indexStatus = msg.index_status || state.indexStatus;
    state.capturedContext = msg.captured_context || null;
    state.pinnedSnippets = Array.isArray(msg.pinned_snippets) ? msg.pinned_snippets : [];
    state.clipboardMigrationPending = Boolean(msg.clipboard_migration_pending);
    if (typeof msg.skip_clip_delete_confirmation === "boolean") {
      state.skipClipDeleteConfirmation = msg.skip_clip_delete_confirmation;
    }
    if (typeof msg.show_onboarding === "boolean") {
      if (msg.show_onboarding) {
        state.quickTourOnly = false;
      }
      state.showOnboarding =
        (Boolean(msg.show_onboarding) || state.quickTourOnly) &&
        !dom.searchInput.value.trim() &&
        state.scopeStack.length === 0;
    }
    if (msg.panel_layout && typeof msg.panel_layout === "object") {
      applyPanelLayout(msg.panel_layout);
    }
    if (typeof msg.fayt_unindexed_folder === "string" && msg.fayt_unindexed_folder.trim()) {
      state.faytUnindexedFolder = msg.fayt_unindexed_folder;
    } else if (msg.fayt_unindexed_folder === null || msg.fayt_unindexed_folder === undefined) {
      state.faytUnindexedFolder = null;
    }
    if (state.overlay.type !== "context_menu") {
      state.contextMenuOpen = false;
    }
    if (state.overlay.type !== "inline_preview") {
      state.inlinePreview = { type: "hidden" };
    }
  }

  function syncQueryFromHost(hostQuery, forceSync = false) {
    const q = String(hostQuery || "");
    if (!forceSync) {
      return;
    }
    dom.searchInput.value = q;
    lastSentQuery = q;
    state.navigatedSelection = false;
    if (q.length > 0) {
      dom.searchInput.focus();
      if (typeof dom.searchInput.setSelectionRange === "function") {
        dom.searchInput.setSelectionRange(q.length, q.length);
      }
    }
  }

  // Wake timing telemetry strictly in the JS performance.now() clock domain (zero PII).
  // Double requestAnimationFrame is used purely as a paint proxy, never vsync ground truth.
  let activeWake = null;
  let lastTrackedWakeId = 0;

  function perfNow() {
    if (window.performance && typeof window.performance.now === "function") {
      return window.performance.now();
    }
    return Date.now();
  }

  function perfDeltaUs(start) {
    const deltaMs = perfNow() - start;
    if (!Number.isFinite(deltaMs) || deltaMs < 0) return null;
    return Math.min(0xffffffff, Math.round(deltaMs * 1000));
  }

  function cancelActiveWake() {
    if (!activeWake) return;
    if (activeWake.raf1 !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(activeWake.raf1);
    }
    if (activeWake.raf2 !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(activeWake.raf2);
    }
    activeWake = null;
  }

  function focusSearchInputIfEligible() {
    if (!dom.searchInput || typeof dom.searchInput.focus !== "function") {
      return false;
    }
    if (
      isComposing ||
      isScriptArgPromptOpen() ||
      isClipboardEditing() ||
      isContextMenuOpen() ||
      isAiStreamOpen() ||
      isScriptOutputOpen()
    ) {
      return false;
    }
    const active = document.activeElement;
    if (active === dom.searchInput) {
      return true;
    }
    if (
      active &&
      active !== document.body &&
      active !== document.documentElement &&
      (active.tagName === "INPUT" ||
        active.tagName === "TEXTAREA" ||
        active.tagName === "SELECT" ||
        active.isContentEditable)
    ) {
      return false;
    }
    const existingText = String(dom.searchInput.value || "");
    dom.searchInput.focus();
    if (existingText.length > 0 && typeof dom.searchInput.setSelectionRange === "function") {
      try {
        dom.searchInput.setSelectionRange(existingText.length, existingText.length);
      } catch (_) {}
    }
    return true;
  }

  function isWakeInputReady() {
    return (
      Boolean(dom.searchInput) &&
      !isComposing &&
      !isScriptArgPromptOpen() &&
      !isClipboardEditing() &&
      !isContextMenuOpen() &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      document.activeElement === dom.searchInput
    );
  }

  function beginWakeTracking(wakeId, tRecv, resultCount) {
    if (typeof wakeId !== "number" || !Number.isFinite(wakeId) || wakeId <= 0) {
      return;
    }
    if (wakeId <= lastTrackedWakeId) {
      return;
    }
    cancelActiveWake();
    lastTrackedWakeId = wakeId;
    const entry = {
      id: wakeId,
      tRecv,
      inputReadyUs: isWakeInputReady() ? perfDeltaUs(tRecv) : null,
      firstResultsUs: perfDeltaUs(tRecv),
      resultCount: typeof resultCount === "number" && resultCount >= 0 ? Math.floor(resultCount) : 0,
      raf1: null,
      raf2: null,
    };
    activeWake = entry;
    if (document.hidden || typeof requestAnimationFrame !== "function") {
      cancelActiveWake();
      return;
    }
    entry.raf1 = requestAnimationFrame(() => {
      if (!activeWake || activeWake.id !== wakeId || document.hidden) {
        if (activeWake && activeWake.id === wakeId) cancelActiveWake();
        return;
      }
      entry.raf1 = null;
      if (entry.inputReadyUs === null && isWakeInputReady()) {
        entry.inputReadyUs = perfDeltaUs(entry.tRecv);
      }
      entry.raf2 = requestAnimationFrame(() => {
        if (!activeWake || activeWake.id !== wakeId || document.hidden) {
          if (activeWake && activeWake.id === wakeId) cancelActiveWake();
          return;
        }
        entry.raf2 = null;
        if (entry.inputReadyUs === null && isWakeInputReady()) {
          entry.inputReadyUs = perfDeltaUs(entry.tRecv);
        }
        const firstFrameProxyUs = perfDeltaUs(entry.tRecv);
        activeWake = null;
        postToHost({
          type: "wake_metric",
          wake_id: entry.id,
          input_ready_us: entry.inputReadyUs,
          first_results_us: entry.firstResultsUs,
          first_frame_proxy_us: firstFrameProxyUs,
          result_count: entry.resultCount,
        });
      });
    });
  }

  function applyAcceptedQueryPayload(msg, forceSync) {
    const prevQuery = state.query;
    const prevScopeStack = state.scopeStack;
    const prevSelectedIndex = state.selectedIndex;
    const q = String(msg.query || "");
    const nextScopeStack = Array.isArray(msg.scope_stack) ? msg.scope_stack : [];
    const nextResults = Array.isArray(msg.results) ? msg.results : [];
    const msgQueryGen = typeof msg.query_gen === "number" ? msg.query_gen : 0;
    const msgResultsGen = typeof msg.results_gen === "number" ? msg.results_gen : 0;
    const sameActiveQuery =
      !forceSync && q === prevQuery && scopeStackMatches(prevScopeStack, nextScopeStack);
    const preserveScroll = msg.preserve_scroll === true && sameActiveQuery;

    state.query = q;
    state.scopeStack = nextScopeStack;
    state.results = nextResults;
    state.panelMode = msg.panel_mode || "search";
    if (forceSync) {
      state.directClipboard = state.panelMode === "clipboard" && q === "";
    }
    state.clipboardItems = Array.isArray(msg.clipboard_items) ? msg.clipboard_items : [];
    if (typeof msg.file_sort === "string" && msg.file_sort) {
      state.fileSort = normalizeSearchSort(msg.file_sort);
    } else if (forceSync || state.panelMode !== "search") {
      state.fileSort = "relevance";
    }
    if (forceSync || state.panelMode !== "search") {
      state.fileSortMenuOpen = false;
    }
    if (state.panelMode === "clipboard") {
      if (typeof msg.clipboard_filter === "string" && msg.clipboard_filter) {
        state.clipboardFilter = normalizeClipboardFilter(msg.clipboard_filter);
      } else if (forceSync) {
        state.clipboardFilter = "all";
      }
      state.clipboardExplicitFilter =
        typeof msg.clipboard_explicit_filter === "string" && msg.clipboard_explicit_filter
          ? normalizeClipboardFilter(msg.clipboard_explicit_filter)
          : null;
      if (typeof msg.clipboard_sort === "string" && msg.clipboard_sort) {
        state.clipboardSort = normalizeSearchSort(msg.clipboard_sort);
      } else if (forceSync) {
        state.clipboardSort = "relevance";
      }
      state.clipboardExplicitSort =
        typeof msg.clipboard_explicit_sort === "string" && msg.clipboard_explicit_sort
          ? normalizeSearchSort(msg.clipboard_explicit_sort)
          : null;
      state.clipboardRecentApps = Array.isArray(msg.clipboard_recent_apps)
        ? msg.clipboard_recent_apps
            .map((a) => String(a || "").trim())
            .filter(Boolean)
        : [];
      state.clipboardIndexingStatus =
        typeof msg.clipboard_indexing_status === "string" && msg.clipboard_indexing_status.trim()
          ? msg.clipboard_indexing_status.trim()
          : null;
    } else {
      state.clipboardFilter = "all";
      state.clipboardExplicitFilter = null;
      state.clipboardSort = "relevance";
      state.clipboardExplicitSort = null;
      state.clipboardRecentApps = [];
      state.clipboardIndexingStatus = null;
    }
    if (q !== "" || msg.show_onboarding) {
      state.quickTourOnly = false;
    }
    state.showOnboarding = Boolean(msg.show_onboarding) || (state.quickTourOnly && q === "");
    state.searchDiagnostic =
      msg.search_diagnostic && typeof msg.search_diagnostic === "object"
        ? msg.search_diagnostic
        : null;
    if (forceSync || !sameActiveQuery || q === "") {
      resetImagePaginationState();
    }
    state.hasMoreImages = Boolean(msg.has_more_images);
    state.loadingMoreImages = false;
    state.faytUnindexedFolder =
      typeof msg.fayt_unindexed_folder === "string" && msg.fayt_unindexed_folder.trim()
        ? msg.fayt_unindexed_folder
        : null;
    preserveNextResultsScroll = preserveScroll;

    if (forceSync) {
      clientQueryGen = Math.max(clientQueryGen, msgQueryGen);
      lastAckedQueryGen = Math.max(lastAckedQueryGen, msgQueryGen, clientQueryGen);
    } else if (msgQueryGen > 0) {
      lastAckedQueryGen = Math.max(lastAckedQueryGen, msgQueryGen);
    }
    if (msgResultsGen > 0) {
      state.resultsGen = msgResultsGen;
    }

    if (!preserveScroll && (forceSync || state.query !== prevQuery)) {
      dom.resultsPane.scrollTop = 0;
    }
    if (forceSync || !sameActiveQuery || state.results.length === 0) {
      state.navigatedSelection = false;
      state.multiSelectAnchorIndex = -1;
      state.clipAnchor = null;
      if (!state.clipboardMultiSelect) {
        state.clipboardSelectedIds = [];
      }
    } else if (state.clipboardSelectedIds.length > 0) {
      pruneClipboardSelectedIds();
      if (state.clipboardSelectedIds.length === 0) {
        state.clipAnchor = null;
      }
    }

    const hostSelectedIndex = typeof msg.selected_index === "number" ? msg.selected_index : 0;
    if (preserveScroll) {
      if (state.results.length === 0) {
        state.selectedIndex = 0;
      } else if (state.navigatedSelection && state.selectedRowId) {
        const relocatedIdx = state.results.findIndex(
          (r) => r && String(r.id) === state.selectedRowId
        );
        state.selectedIndex =
          relocatedIdx >= 0
            ? relocatedIdx
            : Math.max(0, Math.min(state.results.length - 1, prevSelectedIndex));
      } else {
        state.selectedIndex = Math.max(0, Math.min(state.results.length - 1, prevSelectedIndex));
      }
    } else if (
      sameActiveQuery &&
      state.navigatedSelection &&
      state.selectedRowId &&
      state.results.length > 0
    ) {
      const relocatedIdx = state.results.findIndex(
        (r) => r && String(r.id) === state.selectedRowId
      );
      if (relocatedIdx >= 0) {
        state.selectedIndex = relocatedIdx;
      } else {
        state.selectedIndex = Math.max(0, Math.min(state.results.length - 1, hostSelectedIndex));
      }
    } else {
      state.selectedIndex =
        state.results.length > 0
          ? Math.max(0, Math.min(state.results.length - 1, hostSelectedIndex))
          : 0;
    }
    syncSelectedRowId();

    if (
      state.query === "" &&
      state.scopeStack.length === 0 &&
      state.results.length === 0 &&
      !state.capturedContext
    ) {
      state.selectedFilePaths = [];
    }

    if (forceSync || state.panelMode !== "clipboard") {
      resetClipboardInteractiveState();
    } else {
      pruneClipboardSelectedIds();
    }

    if (forceSync) {
      syncQueryFromHost(q, true);
    }
  }

  function renderResultsHotPath() {
    renderIfDirty("scopeChips", computeScopeChipsSig, renderScopeChips);
    renderIfDirty("headerControls", computeHeaderControlsSig, renderHeaderControls);
    renderIfDirty("contextQuickActions", computeContextQuickActionsSig, renderContextQuickActions);
    renderIfDirty("multiSelectBar", computeMultiSelectBarSig, renderMultiSelectBar);
    renderIfDirty("clipboardFilterBar", computeClipboardFilterBarSig, renderClipboardFilterBar);
    renderIfDirty("clipboardMultiBar", computeClipboardMultiBarSig, renderClipboardMultiBar);
    renderIfDirty("pinnedSnippets", computePinnedSnippetsSig, renderPinnedSnippets);
    renderIfDirty("filterHints", computeFilterHintsSig, renderFilterHints);
    renderIfDirty("onboardingCard", computeOnboardingCardSig, renderOnboardingCard);
    renderResults();
    renderIfDirty("clipboardDetailPane", computeClipboardDetailPaneSig, renderClipboardDetailPane);
    renderBrowserTabDetailPane();
    renderQuickTourReturnBar();
    renderIfDirty("aiStreamCard", computeAiStreamCardSig, renderAiStreamCard);
    renderIfDirty("scriptArgPromptCard", computeScriptArgPromptCardSig, renderScriptArgPromptCard);
    renderIfDirty("scriptOutputCard", computeScriptOutputCardSig, renderScriptOutputCard);
    renderIfDirty("inlinePreview", computeInlinePreviewSig, renderInlinePreview);
    renderIfDirty("footer", computeFooterSig, renderFooter);
  }

  function renderAll() {
    applyTheme();
    applyLocale();
    renderQuickSwitchBanner();
    renderClipboardMigrationBanner();
    renderFaytUnindexedBanner();
    renderScopeChips();
    renderHeaderControls();
    renderContextStrip();
    renderContextQuickActions();
    renderMultiSelectBar();
    renderClipboardFilterBar();
    renderClipboardMultiBar();
    renderPinnedSnippets();
    renderFilterHints();
    renderOnboardingCard();
    renderResults();
    renderClipboardDetailPane();
    renderBrowserTabDetailPane();
    renderQuickTourReturnBar();
    renderAiStreamCard();
    renderScriptArgPromptCard();
    renderScriptOutputCard();
    renderInlinePreview();
    renderContextMenu();
    renderFooter();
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
      case "state_update": {
        const forceSync = msg.force_query_sync === true;
        const msgQueryGen = typeof msg.query_gen === "number" ? msg.query_gen : 0;
        const msgResultsGen = typeof msg.results_gen === "number" ? msg.results_gen : 0;
        const wakeId = typeof msg.wake_id === "number" && msg.wake_id > 0 ? msg.wake_id : 0;
        const wakeRecvAt = wakeId > 0 ? perfNow() : 0;
        const q = String(msg.query || "");

        applyAmbientStateFields(msg);
        if (forceSync) {
          if (pendingClipDeletion) finishClipDeletion(false);
          if (wakeId > 0 && isComposing) {
            // Never wipe an active IME composition or flash ambient results during a wake update.
            renderAll();
            beginWakeTracking(wakeId, wakeRecvAt, state.results.length);
            break;
          }
          applyAcceptedQueryPayload(msg, true);
          renderAll();
          if (wakeId > 0) {
            focusSearchInputIfEligible();
            beginWakeTracking(wakeId, wakeRecvAt, state.results.length);
          }
          break;
        }

        const isStaleQueryGen = msgQueryGen > 0 && msgQueryGen < clientQueryGen;
        const isAmbientMismatch =
          msgQueryGen === 0 &&
          (clientQueryGen > lastAckedQueryGen || isComposing || dom.searchInput.value !== q);
        const isStaleResultsGen = msgResultsGen > 0 && msgResultsGen < state.resultsGen;
        if (isStaleQueryGen || isAmbientMismatch || isStaleResultsGen) {
          renderAll();
          break;
        }

        applyAcceptedQueryPayload(msg, false);
        renderAll();
        if (wakeId > 0) {
          focusSearchInputIfEligible();
          beginWakeTracking(wakeId, wakeRecvAt, state.results.length);
        }
        break;
      }

      case "focus_search_input": {
        focusSearchInputIfEligible();
        break;
      }

      case "results_update": {
        const forceSync = msg.force_query_sync === true;
        const msgQueryGen = typeof msg.query_gen === "number" ? msg.query_gen : 0;
        const msgResultsGen = typeof msg.results_gen === "number" ? msg.results_gen : 0;
        const q = String(msg.query || "");

        if (!forceSync) {
          const isStaleQueryGen = msgQueryGen > 0 && msgQueryGen < clientQueryGen;
          const isAmbientMismatch =
            msgQueryGen === 0 &&
            (clientQueryGen > lastAckedQueryGen || isComposing || dom.searchInput.value !== q);
          const isStaleResultsGen = msgResultsGen > 0 && msgResultsGen < state.resultsGen;
          if (isStaleQueryGen || isAmbientMismatch || isStaleResultsGen) {
            break;
          }
        }

        applyAcceptedQueryPayload(msg, forceSync);
        renderFaytUnindexedBanner();
        renderResultsHotPath();
        break;
      }

      case "selection_update": {
        state.selectedIndex = typeof msg.selected_index === "number" ? msg.selected_index : 0;
        syncSelectedRowId();
        updateSelectedRowHighlight();
        renderHeaderControls();
        renderClipboardDetailPane();
        break;
      }

      case "icons_patched":
        applyPatchedIcons(msg.icons);
        break;

      case "inline_preview_update":
        state.inlinePreview = msg.state || { type: "hidden" };
        renderInlinePreview();
        renderClipboardDetailPane();
        break;

      case "script_argument_prompt": {
        state.scriptArgPrompt = {
          script_id: String(msg.script_id || ""),
          title: String(msg.title || ""),
          alias: String(msg.alias || ""),
          placeholder: String(msg.placeholder || ""),
        };
        state.aiStream = null;
        state.scriptOutput = null;
        renderAiStreamCard();
        renderScriptOutputCard();
        renderScriptArgPromptCard();
        renderPinnedSnippets();
        renderFilterHints();
        renderResults();
        renderClipboardDetailPane();
        renderInlinePreview();
        if (dom.scriptArgInput) {
          dom.scriptArgInput.value = "";
          dom.scriptArgInput.focus();
        }
        break;
      }

      case "ai_stream_update": {
        const statusLower = String(msg.status || "").toLowerCase();
        if (statusLower === "idle" && !msg.output && !msg.error && !msg.source_text) {
          state.aiStream = null;
        } else {
          state.aiStream = msg;
          state.scriptOutput = null;
          state.scriptArgPrompt = null;
        }
        renderAiStreamCard();
        renderScriptArgPromptCard();
        renderScriptOutputCard();
        renderPinnedSnippets();
        renderFilterHints();
        renderResults();
        renderClipboardDetailPane();
        renderInlinePreview();
        break;
      }

      case "script_output":
        state.scriptOutput = msg;
        state.aiStream = null;
        state.scriptArgPrompt = null;
        renderAiStreamCard();
        renderScriptArgPromptCard();
        renderScriptOutputCard();
        renderPinnedSnippets();
        renderFilterHints();
        renderResults();
        renderClipboardDetailPane();
        renderInlinePreview();
        break;

      case "context_menu_update":
        state.contextMenuOpen = Boolean(msg.open);
        state.contextItems = Array.isArray(msg.items) ? msg.items : [];
        state.contextSelectedIndex = 0;
        if (!state.contextMenuOpen && state.overlay && state.overlay.type === "context_menu") {
          state.overlay = { type: "none" };
        }
        renderHeaderControls();
        renderContextMenu();
        renderFileSortControl();
        break;

      case "show_quick_tour":
        if (dom.searchInput) {
          dom.searchInput.value = "";
          lastSentQuery = "";
        }
        state.query = "";
        state.scopeStack = [];
        state.aiStream = null;
        state.scriptOutput = null;
        state.scriptArgPrompt = null;
        state.quickTourOnly = true;
        state.showOnboarding = true;
        state.onboardingStep = 0;
        renderAll();
        focusSearchInputIfEligible();
        break;

      case "toast":
        showToast(msg.message, msg.is_error);
        break;

      default:
        break;
    }
  }

  function emitQueryChanged(options) {
    const force = Boolean(options && options.force);
    const query = dom.searchInput.value;
    state.navigatedSelection = false;
    state.selectedRowId = null;
    if (!force && query === lastSentQuery) {
      renderIfDirty("headerControls", computeHeaderControlsSig, renderHeaderControls);
      renderIfDirty("pinnedSnippets", computePinnedSnippetsSig, renderPinnedSnippets);
      renderIfDirty("filterHints", computeFilterHintsSig, renderFilterHints);
      return;
    }
    if (query.trim().length > 0 && state.quickTourOnly) {
      state.quickTourOnly = false;
      state.showOnboarding = false;
      renderIfDirty("onboardingCard", computeOnboardingCardSig, renderOnboardingCard);
    }
    lastSentQuery = query;
    clientQueryGen += 1;
    resetImagePaginationState();
    renderIfDirty("headerControls", computeHeaderControlsSig, renderHeaderControls);
    renderIfDirty("pinnedSnippets", computePinnedSnippetsSig, renderPinnedSnippets);
    renderIfDirty("filterHints", computeFilterHintsSig, renderFilterHints);
    postToHost({
      type: "query_changed",
      query,
      scope_stack: state.scopeStack,
      mode: state.directClipboard ? "clipboard" : null,
      query_gen: clientQueryGen,
    });
  }

  const FILTER_CMD_PREFIXES = new Set([
    "ai", "tr", "qa", "?", "cb", "clip", "sn", "win", "img", "bm", "tab", "tabs", "标签页",
    "g", "bd", "zh", "gh", "wiki", "map", "译", "翻译", "问",
  ]);

  function cleanRecentClipboardAppTokens(recentApps) {
    const seen = new Set();
    const out = [];
    for (const rawApp of Array.isArray(recentApps) ? recentApps : []) {
      const trimmed = String(rawApp || "").trim();
      if (!trimmed || /[\s:：]/.test(trimmed)) continue;
      const folded = trimmed.toLowerCase();
      if (seen.has(folded)) continue;
      seen.add(folded);
      out.push(trimmed);
    }
    return out;
  }

  function isClipboardFilterInputActive(raw) {
    if (
      state.panelMode === "clipboard" ||
      isClipboardSplitOpen() ||
      isClipboardFilterBarVisible()
    ) {
      return true;
    }
    return /^(?:cb|clip|剪贴板)\s+/i.test(String(raw || "").trimStart());
  }

  function computeClipboardFilterSuggestions(raw, recentApps) {
    if (!raw || /\s$/.test(raw)) {
      return [];
    }
    const lastSpace = raw.search(/\s[^\s]*$/);
    const prefixBase = lastSpace >= 0 ? raw.slice(0, lastSpace + 1) : "";
    const token = lastSpace >= 0 ? raw.slice(lastSpace + 1) : raw;
    const lower = token.toLowerCase();
    if (!lower || /^[a-z]:[\\/]/.test(lower)) {
      return [];
    }

    const labelKind = tKeyWithFallback("filter.hint_kind", "类型", "Type");
    const labelSize = tKeyWithFallback("filter.hint_size", "大小", "Size");
    const labelTime = tKeyWithFallback("filter.hint_time", "时间", "Time");
    const labelApp = tKeyWithFallback("filter.hint_app", "来源应用", "App");
    const labelNewest = tKeyWithFallback("clipboard.sort.newest", "最新优先", "Newest");
    const labelOldest = tKeyWithFallback("clipboard.sort.oldest", "最早优先", "Oldest");
    const labelImage = tKeyWithFallback("clipboard.filter.image", "图片", "Image");

    if (["k", "ki", "kin", "kind", "t", "ty", "typ", "type"].includes(lower)) {
      return [
        { code: "kind:", desc: labelKind, insert: `${prefixBase}kind:`, primary: true },
        { code: "kind:image", desc: "", insert: `${prefixBase}kind:image ` },
        { code: "kind:text", desc: "", insert: `${prefixBase}kind:text ` },
        { code: "kind:file", desc: "", insert: `${prefixBase}kind:file ` },
        { code: "kind:pin", desc: "", insert: `${prefixBase}kind:pin ` },
      ];
    }
    if (["s", "si", "siz", "size", "sz"].includes(lower)) {
      return [
        { code: "size:", desc: labelSize, insert: `${prefixBase}size:`, primary: true },
        { code: "size:>100kb", desc: "", insert: `${prefixBase}size:>100kb ` },
        { code: "size:>1mb", desc: "", insert: `${prefixBase}size:>1mb ` },
        { code: "size:<10kb", desc: "", insert: `${prefixBase}size:<10kb ` },
      ];
    }
    if (
      [
        "m", "mo", "mod", "modi", "modif", "modifi", "modifie", "modified",
        "mt", "mti", "mtim", "mtime",
        "ti", "tim", "time",
        "da", "dat", "date",
      ].includes(lower)
    ) {
      return [
        { code: "time:", desc: labelTime, insert: `${prefixBase}time:`, primary: true },
        { code: "time:today", desc: "", insert: `${prefixBase}time:today ` },
        { code: "time:7d", desc: "", insert: `${prefixBase}time:7d ` },
        { code: "time:30d", desc: "", insert: `${prefixBase}time:30d ` },
        { code: "time:desc", desc: labelNewest, insert: `${prefixBase}time:desc ` },
        { code: "time:asc", desc: labelOldest, insert: `${prefixBase}time:asc ` },
      ];
    }
    if (["a", "ap", "app"].includes(lower)) {
      const hints = [
        { code: "app:", desc: labelApp, insert: `${prefixBase}app:`, primary: true },
      ];
      for (const app of cleanRecentClipboardAppTokens(recentApps).slice(0, 3)) {
        hints.push({
          code: `app:${app}`,
          desc: "",
          insert: `${prefixBase}app:${app} `,
        });
      }
      return hints;
    }
    if (lower === "img") {
      return [
        { code: "kind:image", desc: labelImage, insert: `${prefixBase}kind:image `, primary: true },
      ];
    }
    if (lower === "new" || lower === "newest") {
      return [
        { code: "time:new", desc: labelNewest, insert: `${prefixBase}time:new `, primary: true },
      ];
    }
    if (lower === "old" || lower === "oldest") {
      return [
        { code: "time:old", desc: labelOldest, insert: `${prefixBase}time:old `, primary: true },
      ];
    }

    const normalized = lower.replace(/：/g, ":");
    const colonIdx = normalized.indexOf(":");
    if (colonIdx <= 0) {
      return [];
    }
    const key = normalized.slice(0, colonIdx);
    const val = normalized.slice(colonIdx + 1);
    if (["图片", "图", "文本", "文字", "文件", "置顶", "全部"].includes(key)) {
      return [];
    }
    const rawKey = `${key}:`;
    if (key === "app") {
      const matches = cleanRecentClipboardAppTokens(recentApps)
        .filter((app) => {
          const folded = app.toLowerCase();
          return folded.startsWith(val) && folded !== val;
        })
        .slice(0, 5);
      return matches.map((app, idx) => ({
        code: `${rawKey}${app}`,
        desc: "",
        insert: `${prefixBase}${rawKey}${app} `,
        primary: idx === 0,
      }));
    }

    if (key === "sort") {
      const sortPresets = [
        { v: "time", desc: labelNewest },
        { v: "time-asc", desc: labelOldest },
      ];
      return sortPresets
        .filter((p) => p.v.startsWith(val) && p.v !== val)
        .map((p, idx) => ({
          code: `${rawKey}${p.v}`,
          desc: p.desc,
          insert: `${prefixBase}${rawKey}${p.v} `,
          primary: idx === 0,
        }));
    }

    if (["time", "modified", "mtime", "date", "mod", "m"].includes(key)) {
      if (
        [
          "today", "yesterday", "week", "month", "7d", "30d",
          "desc", "asc", "new", "old", "newest", "oldest", "latest", "recent",
        ].includes(val)
      ) {
        return [];
      }
      const timePresets = [
        { v: "today", desc: "" },
        { v: "yesterday", desc: "" },
        { v: "week", desc: "" },
        { v: "7d", desc: "" },
        { v: "30d", desc: "" },
        { v: "desc", desc: labelNewest },
        { v: "asc", desc: labelOldest },
      ];
      if (val) {
        timePresets.push(
          { v: "new", desc: labelNewest },
          { v: "old", desc: labelOldest },
          { v: "newest", desc: labelNewest },
          { v: "oldest", desc: labelOldest },
          { v: "latest", desc: labelNewest },
          { v: "recent", desc: labelNewest }
        );
      }
      return timePresets
        .filter((p) => p.v.startsWith(val) && p.v !== val)
        .map((p, idx) => ({
          code: `${rawKey}${p.v}`,
          desc: p.desc,
          insert: `${prefixBase}${rawKey}${p.v} `,
          primary: idx === 0,
        }));
    }

    let presets = null;
    if (["kind", "type", "k", "t"].includes(key)) {
      presets = ["image", "text", "file", "pin"];
    } else if (["size", "sz", "s"].includes(key)) {
      presets = [">100kb", ">1mb", "<10kb", "1kb..100kb"];
    }
    if (!presets) {
      return [];
    }
    const matches = presets.filter((p) => p.startsWith(val) && p !== val);
    return matches.map((p, idx) => ({
      code: `${rawKey}${p}`,
      desc: "",
      insert: `${prefixBase}${rawKey}${p} `,
      primary: idx === 0,
    }));
  }

  function computeFilterSuggestions(raw) {
    if (!raw || /\s$/.test(raw) || isAiStreamOpen() || isScriptOutputOpen()) {
      return [];
    }
    if (isClipboardFilterInputActive(raw)) {
      return computeClipboardFilterSuggestions(raw, state.clipboardRecentApps);
    }
    const trimmedStart = raw.trimStart();
    const parts = trimmedStart.split(/\s+/);
    if (parts.length > 1 && FILTER_CMD_PREFIXES.has(parts[0].toLowerCase())) {
      return [];
    }
    const lastSpace = raw.lastIndexOf(" ");
    const prefixBase = lastSpace >= 0 ? raw.slice(0, lastSpace + 1) : "";
    const token = raw.slice(lastSpace + 1);
    const lower = token.toLowerCase();
    if (/^[a-z]:[\\/]/.test(lower)) {
      return [];
    }
    const labelSize = window.LumenI18n ? window.LumenI18n.tKey("filter.hint_size") : t("大小", "Size");
    const labelMod = window.LumenI18n ? window.LumenI18n.tKey("filter.hint_modified") : t("修改时间", "Modified");
    const labelKind = window.LumenI18n ? window.LumenI18n.tKey("filter.hint_kind") : t("类型", "Kind");
    const labelExt = window.LumenI18n ? window.LumenI18n.tKey("filter.hint_ext") : t("扩展名", "Ext");
    const labelSortTimeDesc = tKeyWithFallback("sort.pill.time_desc", "时间 ↓", "Time ↓");
    const labelSortTimeAsc = tKeyWithFallback("sort.pill.time_asc", "时间 ↑", "Time ↑");
    const labelSortSizeDesc = tKeyWithFallback("sort.pill.size_desc", "大小 ↓", "Size ↓");
    const labelSortSizeAsc = tKeyWithFallback("sort.pill.size_asc", "大小 ↑", "Size ↑");

    if (["s", "si", "siz", "size", "sz"].includes(lower)) {
      return [
        { code: "size:", desc: `${labelSize} (s:)`, insert: `${prefixBase}size:`, primary: true },
        { code: "size:>10mb", desc: "", insert: `${prefixBase}size:>10mb ` },
        { code: "size:>100mb", desc: "", insert: `${prefixBase}size:>100mb ` },
        { code: "size:<1mb", desc: "", insert: `${prefixBase}size:<1mb ` },
        { code: "size:desc", desc: labelSortSizeDesc, insert: `${prefixBase}size:desc ` },
        { code: "size:asc", desc: labelSortSizeAsc, insert: `${prefixBase}size:asc ` },
      ];
    }
    if (["m", "mo", "mod", "modi", "modif", "modifi", "modifie", "modified", "mt", "mti", "mtim", "mtime"].includes(lower)) {
      return [
        { code: "modified:", desc: `${labelMod} (m:)`, insert: `${prefixBase}modified:`, primary: true },
        { code: "modified:today", desc: "", insert: `${prefixBase}modified:today ` },
        { code: "modified:7d", desc: "", insert: `${prefixBase}modified:7d ` },
        { code: "modified:30d", desc: "", insert: `${prefixBase}modified:30d ` },
        { code: "modified:desc", desc: labelSortTimeDesc, insert: `${prefixBase}modified:desc ` },
        { code: "modified:asc", desc: labelSortTimeAsc, insert: `${prefixBase}modified:asc ` },
      ];
    }
    if (["ti", "tim", "time"].includes(lower)) {
      return [
        { code: "time:", desc: labelMod, insert: `${prefixBase}time:`, primary: true },
        { code: "time:today", desc: "", insert: `${prefixBase}time:today ` },
        { code: "time:7d", desc: "", insert: `${prefixBase}time:7d ` },
        { code: "time:30d", desc: "", insert: `${prefixBase}time:30d ` },
        { code: "time:desc", desc: labelSortTimeDesc, insert: `${prefixBase}time:desc ` },
        { code: "time:asc", desc: labelSortTimeAsc, insert: `${prefixBase}time:asc ` },
      ];
    }
    if (["k", "ki", "kin", "kind"].includes(lower)) {
      return [
        { code: "kind:", desc: labelKind, insert: `${prefixBase}kind:`, primary: true },
        { code: "kind:folder", desc: "", insert: `${prefixBase}kind:folder ` },
        { code: "kind:doc", desc: "", insert: `${prefixBase}kind:doc ` },
        { code: "kind:image", desc: "", insert: `${prefixBase}kind:image ` },
        { code: "kind:code", desc: "", insert: `${prefixBase}kind:code ` },
      ];
    }
    if (["e", "ex", "ext"].includes(lower)) {
      return [
        { code: "ext:", desc: labelExt, insert: `${prefixBase}ext:`, primary: true },
        { code: "ext:pdf", desc: "", insert: `${prefixBase}ext:pdf ` },
        { code: "ext:md", desc: "", insert: `${prefixBase}ext:md ` },
        { code: "ext:docx", desc: "", insert: `${prefixBase}ext:docx ` },
        { code: "ext:xlsx", desc: "", insert: `${prefixBase}ext:xlsx ` },
      ];
    }
    if (lower === "big" || lower === "largest") {
      return [
        { code: "size:big", desc: labelSortSizeDesc, insert: `${prefixBase}size:big `, primary: true },
      ];
    }
    if (lower === "small" || lower === "smallest") {
      return [
        { code: "size:small", desc: labelSortSizeAsc, insert: `${prefixBase}size:small `, primary: true },
      ];
    }
    if (lower === "new" || lower === "newest") {
      return [
        { code: "time:new", desc: labelSortTimeDesc, insert: `${prefixBase}time:new `, primary: true },
      ];
    }
    if (lower === "old" || lower === "oldest") {
      return [
        { code: "time:old", desc: labelSortTimeAsc, insert: `${prefixBase}time:old `, primary: true },
      ];
    }
    const normalized = lower.replace(/：/g, ":");
    const colonIdx = normalized.indexOf(":");
    if (colonIdx > 0) {
      const key = normalized.slice(0, colonIdx);
      const val = normalized.slice(colonIdx + 1);
      const rawKey = `${key}:`;
      if (key === "sort") {
        const sortPresets = [
          { v: "time", desc: labelSortTimeDesc },
          { v: "time-asc", desc: labelSortTimeAsc },
          { v: "size", desc: labelSortSizeDesc },
          { v: "size-asc", desc: labelSortSizeAsc },
        ];
        return sortPresets
          .filter((p) => p.v.startsWith(val) && p.v !== val)
          .map((p, idx) => ({
            code: `${rawKey}${p.v}`,
            desc: p.desc,
            insert: `${prefixBase}${rawKey}${p.v} `,
            primary: idx === 0,
          }));
      }
      if (key === "size" || key === "sz" || key === "s") {
        if (["desc", "asc", "big", "small", "large", "largest", "smallest", "max", "min"].includes(val)) {
          return [];
        }
        const sizePresets = [
          { v: ">10mb", desc: "" },
          { v: ">100mb", desc: "" },
          { v: "<1mb", desc: "" },
          { v: "1mb..50mb", desc: "" },
          { v: "desc", desc: labelSortSizeDesc },
          { v: "asc", desc: labelSortSizeAsc },
        ];
        if (val) {
          sizePresets.push(
            { v: "big", desc: labelSortSizeDesc },
            { v: "small", desc: labelSortSizeAsc },
            { v: "large", desc: labelSortSizeDesc },
            { v: "largest", desc: labelSortSizeDesc },
            { v: "smallest", desc: labelSortSizeAsc },
            { v: "max", desc: labelSortSizeDesc },
            { v: "min", desc: labelSortSizeAsc }
          );
        }
        return sizePresets
          .filter((p) => p.v.startsWith(val) && p.v !== val)
          .map((p, idx) => ({
            code: `${rawKey}${p.v}`,
            desc: p.desc,
            insert: `${prefixBase}${rawKey}${p.v} `,
            primary: idx === 0,
          }));
      }
      if (
        key === "modified" ||
        key === "mtime" ||
        key === "time" ||
        key === "date" ||
        key === "mod" ||
        key === "m"
      ) {
        if (
          [
            "today", "yesterday", "week", "month", "7d", "30d",
            "desc", "asc", "new", "old", "newest", "oldest", "latest", "recent",
          ].includes(val)
        ) {
          return [];
        }
        const modPresets = [
          { v: "today", desc: "" },
          { v: "yesterday", desc: "" },
          { v: "week", desc: "" },
          { v: "7d", desc: "" },
          { v: "30d", desc: "" },
          { v: "desc", desc: labelSortTimeDesc },
          { v: "asc", desc: labelSortTimeAsc },
        ];
        if (val) {
          modPresets.push(
            { v: "new", desc: labelSortTimeDesc },
            { v: "old", desc: labelSortTimeAsc },
            { v: "newest", desc: labelSortTimeDesc },
            { v: "oldest", desc: labelSortTimeAsc },
            { v: "latest", desc: labelSortTimeDesc },
            { v: "recent", desc: labelSortTimeDesc }
          );
        }
        return modPresets
          .filter((p) => p.v.startsWith(val) && p.v !== val)
          .map((p, idx) => ({
            code: `${rawKey}${p.v}`,
            desc: p.desc,
            insert: `${prefixBase}${rawKey}${p.v} `,
            primary: idx === 0,
          }));
      }
      let presets = null;
      if (key === "kind") {
        presets = ["folder", "doc", "image", "video", "code", "archive"];
      } else if (key === "ext") {
        presets = ["pdf", "md", "docx", "xlsx", "png"];
      }
      if (presets) {
        const matches = presets.filter((p) => p.startsWith(val) && p !== val);
        return matches.map((p, idx) => ({
          code: `${rawKey}${p}`,
          desc: "",
          insert: `${prefixBase}${rawKey}${p} `,
          primary: idx === 0,
        }));
      }
    }
    return [];
  }

  function applyFilterSuggestion(item) {
    if (!item || !dom.searchInput) return;
    dom.searchInput.value = item.insert;
    dom.searchInput.focus();
    if (typeof dom.searchInput.setSelectionRange === "function") {
      dom.searchInput.setSelectionRange(item.insert.length, item.insert.length);
    }
    state.navigatedSelection = false;
    emitQueryChanged();
  }

  function computeFilterHintsSig() {
    if (!dom.filterHintsStrip || !dom.filterHintsList) return "none";
    const suggestions = computeFilterSuggestions(dom.searchInput.value);
    if (suggestions.length === 0) return "empty";
    return `${activeLocaleSig()}|${suggestions
      .map((s) => `${s.code}\t${s.desc}\t${s.insert}\t${s.primary ? 1 : 0}`)
      .join("\n")}`;
  }

  function renderFilterHints() {
    trackRender("filterHints", computeFilterHintsSig, () => {
      if (!dom.filterHintsStrip || !dom.filterHintsList) return;
      const suggestions = computeFilterSuggestions(dom.searchInput.value);
      if (suggestions.length === 0) {
        dom.filterHintsStrip.hidden = true;
        dom.filterHintsList.textContent = "";
        return;
      }
      dom.filterHintsStrip.hidden = false;
      if (dom.filterHintsLabel) {
        dom.filterHintsLabel.textContent = window.LumenI18n
          ? window.LumenI18n.tKey("filter.hint_label")
          : t("筛选", "Filter");
      }
      dom.filterHintsList.textContent = "";
      const frag = document.createDocumentFragment();
      suggestions.forEach((item, idx) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "filter-chip" + (item.primary ? " filter-chip--primary" : "");
        btn.addEventListener("mousedown", (ev) => ev.preventDefault());
        btn.addEventListener("click", () => applyFilterSuggestion(item));

        const code = document.createElement("span");
        code.className = "filter-chip-code";
        code.textContent = item.code;
        btn.appendChild(code);

        if (item.desc) {
          const desc = document.createElement("span");
          desc.className = "filter-chip-desc";
          desc.textContent = item.desc;
          btn.appendChild(desc);
        }
        if (idx === 0) {
          const kbd = document.createElement("span");
          kbd.className = "filter-chip-kbd";
          kbd.textContent = "Tab";
          btn.appendChild(kbd);
        }
        frag.appendChild(btn);
      });
      dom.filterHintsList.appendChild(frag);
    });
  }

  function closeAiCard() {
    const ai = state.aiStream;
    const statusLower = String((ai && ai.status) || "").toLowerCase();
    if (statusLower === "streaming" || statusLower === "loading") {
      postToHost({ type: "cancel_ai_prompt" });
    }
    state.aiStream = null;
    renderAiStreamCard();
    renderContextStrip();
    renderContextQuickActions();
    renderMultiSelectBar();
    renderPinnedSnippets();
    renderOnboardingCard();
    renderResults();
    renderClipboardDetailPane();
    renderInlinePreview();
    postToHost({ type: "dismiss_card" });
  }

  function closeScriptCard() {
    state.scriptOutput = null;
    renderScriptOutputCard();
    renderContextStrip();
    renderContextQuickActions();
    renderMultiSelectBar();
    renderPinnedSnippets();
    renderOnboardingCard();
    renderResults();
    renderClipboardDetailPane();
    renderInlinePreview();
    postToHost({ type: "dismiss_card" });
  }

  function closeScriptArgPrompt() {
    state.scriptArgPrompt = null;
    if (dom.scriptArgInput) {
      dom.scriptArgInput.value = "";
    }
    renderScriptArgPromptCard();
    renderContextStrip();
    renderContextQuickActions();
    renderMultiSelectBar();
    renderPinnedSnippets();
    renderOnboardingCard();
    renderResults();
    renderClipboardDetailPane();
    renderInlinePreview();
    if (dom.searchInput) {
      dom.searchInput.focus();
    }
  }

  function submitScriptArgPrompt() {
    const prompt = state.scriptArgPrompt;
    if (!prompt || !prompt.script_id) return;
    const argument = dom.scriptArgInput ? dom.scriptArgInput.value : "";
    const scriptId = prompt.script_id;
    closeScriptArgPrompt();
    postToHost({
      type: "submit_script_argument",
      script_id: scriptId,
      argument,
    });
  }

  function activeContextSubmenuBackAction() {
    if (
      Array.isArray(state.contextItems) &&
      state.contextItems.length > 0 &&
      state.contextItems[0] &&
      typeof state.contextItems[0].id === "string" &&
      state.contextItems[0].id.endsWith("_back")
    ) {
      return state.contextItems[0].id;
    }
    return null;
  }

  function handleEscape() {
    if (state.fileSortMenuOpen) {
      setFileSortMenuOpen(false);
      return;
    }
    if (isContextMenuOpen()) {
      const backId = activeContextSubmenuBackAction();
      if (backId) {
        postToHost({
          type: "run_context_action",
          action_id: backId,
          path: currentContextTargetPath(),
        });
      } else {
        postToHost({ type: "toggle_context_menu" });
      }
      return;
    }
    if (isScriptArgPromptOpen()) {
      closeScriptArgPrompt();
      return;
    }
    if (isClipboardEditing()) {
      cancelClipboardEdit({ focusSearch: true });
      return;
    }
    if (state.clipboardMultiSelect || state.clipboardSelectedIds.length > 1) {
      toggleClipboardMultiSelect(false);
      return;
    }
    if (isInlinePreviewOpen()) {
      postToHost({ type: "close_inline_preview" });
      return;
    }
    if (isAiStreamOpen()) {
      closeAiCard();
      return;
    }
    if (isScriptOutputOpen()) {
      closeScriptCard();
      return;
    }
    if (state.quickTourOnly && state.showOnboarding) {
      finishOnboarding(true);
      return;
    }
    if (dom.searchInput && dom.searchInput.value.length > 0) {
      dom.searchInput.value = "";
      state.navigatedSelection = false;
      emitQueryChanged();
      dom.searchInput.focus();
      return;
    }
    if (state.panelMode === "search" && normalizeSearchSort(state.fileSort) !== "relevance") {
      setFileSort("relevance");
      return;
    }
    if (state.selectedFilePaths.length > 0) {
      clearSelectedFilePaths();
      return;
    }
    if (state.scopeStack.length > 0) {
      postToHost({ type: "pop_folder_scope" });
      return;
    }
    postToHost({ type: "close_panel" });
  }

  function isInteractiveFormControlFocused() {
    const active = document.activeElement;
    if (!active) return false;
    const tag = active.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || tag === "BUTTON";
  }

  // Bidirectional IME Composition Guard
  dom.searchInput.addEventListener("compositionstart", () => {
    isComposing = true;
    postToHost({ type: "ime_composition", active: true });
  });

  dom.searchInput.addEventListener("compositionend", () => {
    isComposing = false;
    postToHost({ type: "ime_composition", active: false });
    emitQueryChanged();
  });

  dom.searchInput.addEventListener("input", (e) => {
    state.navigatedSelection = false;
    if (isImeActive(e)) {
      isComposing = true;
      return;
    }
    emitQueryChanged();
  });

  // Prevent row clicks from stealing focus from #search-input (keeps IME, Backspace, Ctrl+V & dblclick intact)
  dom.resultsList.addEventListener("mousedown", (e) => {
    if (e.target.closest(".result-row")) {
      e.preventDefault();
    }
  });

  function isNonInteractiveHeaderTarget(target) {
    if (!target || typeof target.closest !== "function") return false;
    return !target.closest(
      "#search-input, button, a, input, select, textarea, .scope-chip, .alias-pill, .result-row, .icon-btn, .hint-pill-btn, .conflict-badge"
    );
  }

  if (dom.searchHeader) {
    dom.searchHeader.addEventListener("mousedown", (e) => {
      if (e.button !== 0 || e.detail !== 1) return;
      if (!isNonInteractiveHeaderTarget(e.target)) return;
      pendingHeaderDrag = { startX: e.clientX, startY: e.clientY };
    });

    dom.searchHeader.addEventListener("dblclick", (e) => {
      if (!isNonInteractiveHeaderTarget(e.target)) return;
      e.preventDefault();
      pendingHeaderDrag = null;
      postToHost({ type: "reset_panel_position" });
    });
  }

  document.addEventListener("mousemove", (e) => {
    if (!pendingHeaderDrag) return;
    if ((e.buttons & 1) === 0) {
      pendingHeaderDrag = null;
      return;
    }
    const dist = Math.hypot(
      e.clientX - pendingHeaderDrag.startX,
      e.clientY - pendingHeaderDrag.startY
    );
    if (dist >= 4) {
      pendingHeaderDrag = null;
      postToHost({ type: "start_panel_drag" });
    }
  });

  document.addEventListener("mouseup", () => {
    pendingHeaderDrag = null;
  });

  document.addEventListener("pointermove", (e) => {
    if (!pendingRowDrag) return;
    if ((e.buttons & 1) === 0) {
      pendingRowDrag = null;
      return;
    }
    const dist = Math.hypot(
      e.clientX - pendingRowDrag.startX,
      e.clientY - pendingRowDrag.startY
    );
    if (dist >= 6) {
      const dragIndex = pendingRowDrag.index;
      const dragRow = pendingRowDrag.row || state.results[dragIndex] || null;
      const dragExpectedId = pendingRowDrag.expectedId;
      const dragResultsGen = pendingRowDrag.resultsGen;
      const explicitPaths = pendingRowDrag.explicitPaths || null;
      pendingRowDrag = null;
      if (hasPendingQueryAck()) return;
      suppressRowClickUntil = Date.now() + 450;
      const dragPaths =
        Array.isArray(explicitPaths) && explicitPaths.length > 0
          ? explicitPaths
          : resolveDragPathsForRow(dragRow, dragIndex);
      const msg = {
        type: "start_file_drag",
        index: dragIndex,
        expected_id: dragExpectedId,
        results_gen: dragResultsGen,
      };
      if (Array.isArray(dragPaths) && dragPaths.length > 0) {
        msg.paths = dragPaths;
      }
      postToHost(msg);
    }
  });

  document.addEventListener("pointerup", () => {
    pendingRowDrag = null;
  });

  document.addEventListener("pointercancel", () => {
    pendingRowDrag = null;
  });

  // Header, context, preview, AI, script, and footer button wiring
  dom.quickSwitchDismiss.addEventListener("click", () => {
    postToHost({ type: "quick_switch_dismiss" });
    dom.searchInput.focus();
  });

  if (dom.clipboardMigrationKeepBtn) {
    dom.clipboardMigrationKeepBtn.addEventListener("click", () => {
      postToHost({
        type: "resolve_clipboard_migration",
        keep_enabled: true,
        clear_history: false,
      });
      dom.searchInput.focus();
    });
  }

  if (dom.clipboardMigrationClearBtn) {
    dom.clipboardMigrationClearBtn.addEventListener("click", () => {
      postToHost({
        type: "resolve_clipboard_migration",
        keep_enabled: false,
        clear_history: true,
      });
      dom.searchInput.focus();
    });
  }

  if (dom.clipboardMigrationDismissBtn) {
    dom.clipboardMigrationDismissBtn.addEventListener("click", () => {
      postToHost({
        type: "resolve_clipboard_migration",
        keep_enabled: false,
        clear_history: false,
      });
      dom.searchInput.focus();
    });
  }

  dom.clearQueryBtn.addEventListener("click", () => {
    dom.searchInput.value = "";
    state.navigatedSelection = false;
    emitQueryChanged();
    dom.searchInput.focus();
  });

  dom.headerPreviewBtn.addEventListener("click", () => {
    postToHost({ type: "toggle_inline_preview" });
  });

  dom.headerActionsBtn.addEventListener("click", () => {
    postToHost({ type: "toggle_context_menu" });
  });

  dom.contextTrBtn.addEventListener("click", () => {
    const text = state.capturedContext && state.capturedContext.text;
    if (text) {
      postToHost({ type: "run_ai_prompt", mode: "translate", text, target_lang: null });
    }
  });

  dom.contextQaBtn.addEventListener("click", () => {
    const text = state.capturedContext && state.capturedContext.text;
    if (text) {
      postToHost({ type: "run_ai_prompt", mode: "qa", text, target_lang: null });
    }
  });

  dom.contextClearBtn.addEventListener("click", () => {
    postToHost({ type: "strip_captured_context" });
    dom.searchInput.focus();
  });

  if (dom.quickTourReturnBtn) {
    dom.quickTourReturnBtn.addEventListener("click", () => {
      returnToQuickTour();
    });
  }

  if (dom.quickTourReturnDismissBtn) {
    dom.quickTourReturnDismissBtn.addEventListener("click", () => {
      state.quickTourReturnStep = null;
      renderQuickTourReturnBar();
      if (dom.searchInput) dom.searchInput.focus();
    });
  }

  if (dom.browserTabActivateBtn) {
    dom.browserTabActivateBtn.addEventListener("click", () => {
      postActivateRow(state.selectedIndex, false);
    });
  }

  if (dom.browserTabCopyUrlBtn) {
    dom.browserTabCopyUrlBtn.addEventListener("click", () => {
      runSelectedBrowserTabContextAction("tab_copy_url");
    });
  }

  if (dom.browserTabCopyMdBtn) {
    dom.browserTabCopyMdBtn.addEventListener("click", () => {
      runSelectedBrowserTabContextAction("tab_copy_markdown");
    });
  }

  if (dom.browserTabCloseBtn) {
    dom.browserTabCloseBtn.addEventListener("click", () => {
      runSelectedBrowserTabContextAction("tab_close");
    });
  }

  if (dom.multiSelectBar) {
    dom.multiSelectBar.addEventListener("pointerdown", (ev) => {
      if (
        ev.button !== 0 ||
        state.selectedFilePaths.length === 0 ||
        (ev.target &&
          typeof ev.target.closest === "function" &&
          ev.target.closest("button"))
      ) {
        return;
      }
      const dragPaths = dedupeDragPaths(state.selectedFilePaths);
      if (dragPaths.length === 0) return;
      pendingRowDrag = {
        index: 0,
        row: null,
        expectedId: "multi-select-bar",
        resultsGen: state.resultsGen,
        explicitPaths: dragPaths,
        startX: ev.clientX,
        startY: ev.clientY,
      };
    });
  }

  if (dom.multiSelectAskBtn) {
    dom.multiSelectAskBtn.addEventListener("click", () => {
      askAgentWithSelectedFiles(null);
    });
  }

  if (dom.multiSelectClearBtn) {
    dom.multiSelectClearBtn.addEventListener("click", () => {
      clearSelectedFilePaths();
      if (dom.searchInput) dom.searchInput.focus();
    });
  }

  if (dom.onboardingSkipBtn) {
    dom.onboardingSkipBtn.addEventListener("click", () => {
      finishOnboarding(true);
    });
  }

  if (dom.onboardingBackBtn) {
    dom.onboardingBackBtn.addEventListener("click", () => {
      state.onboardingStep = Math.max(0, (state.onboardingStep || 0) - 1);
      renderOnboardingCard();
    });
  }

  if (dom.onboardingNextBtn) {
    dom.onboardingNextBtn.addEventListener("click", () => {
      if ((state.onboardingStep || 0) < 2) {
        state.onboardingStep = (state.onboardingStep || 0) + 1;
        renderOnboardingCard();
      } else {
        finishOnboarding(false);
      }
    });
  }

  dom.previewPopoutBtn.addEventListener("click", () => {
    postToHost({ type: "open_floating_preview" });
  });

  dom.previewCloseBtn.addEventListener("click", () => {
    postToHost({ type: "close_inline_preview" });
    dom.searchInput.focus();
  });

  dom.previewHydrateBtn.addEventListener("click", () => {
    const path = state.currentPlaceholderPath || (state.inlinePreview && state.inlinePreview.path) || "";
    if (path) {
      postToHost({ type: "hydrate_and_preview", path, floating: false });
    }
  });

  dom.previewCancelDownloadBtn.addEventListener("click", () => {
    postToHost({ type: "cancel_preview_hydration" });
  });

  if (dom.previewPagePrev) {
    dom.previewPagePrev.addEventListener("click", () => {
      const p = state.inlinePreview;
      if (!p || p.type !== "ready") return;
      const total = Number(p.total_pages) || 0;
      if (total <= 0) return;
      const rawCur = Number(p.current_page);
      const cur = Number.isFinite(rawCur) && rawCur >= 1 ? Math.min(total, Math.floor(rawCur)) : 1;
      if (cur > 1) {
        if (state.inlinePdfContinuousReady && dom.previewFrame && dom.previewFrame.contentWindow) {
          dom.previewFrame.contentWindow.postMessage(
            { type: "lumen-pdf-scroll-to", page: cur - 1 },
            "*"
          );
        } else {
          postToHost({ type: "preview_pdf_page", page: cur - 1 });
        }
      }
    });
  }

  if (dom.previewPageNext) {
    dom.previewPageNext.addEventListener("click", () => {
      const p = state.inlinePreview;
      if (!p || p.type !== "ready") return;
      const total = Number(p.total_pages) || 0;
      if (total <= 0) return;
      const rawCur = Number(p.current_page);
      const cur = Number.isFinite(rawCur) && rawCur >= 1 ? Math.min(total, Math.floor(rawCur)) : 1;
      if (cur < total) {
        if (state.inlinePdfContinuousReady && dom.previewFrame && dom.previewFrame.contentWindow) {
          dom.previewFrame.contentWindow.postMessage(
            { type: "lumen-pdf-scroll-to", page: cur + 1 },
            "*"
          );
        } else {
          postToHost({ type: "preview_pdf_page", page: cur + 1 });
        }
      }
    });
  }

  window.addEventListener("message", (event) => {
    if (!dom.previewFrame || event.source !== dom.previewFrame.contentWindow) return;
    const msg = event.data;
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "lumen-pdf-state") {
      state.inlinePdfContinuousReady = true;
      const p = state.inlinePreview;
      if (!p || p.type !== "ready" || String(p.format || "").toLowerCase() !== "pdf") return;
      const total = Number(msg.total) || Number(p.total_pages) || 0;
      if (total <= 0) return;
      const page = Math.max(1, Math.min(total, Math.floor(Number(msg.page) || 1)));
      p.current_page = page;
      p.total_pages = total;
      if (dom.previewPagePrev) dom.previewPagePrev.disabled = page <= 1;
      if (dom.previewPageNext) dom.previewPageNext.disabled = page >= total;
      if (dom.previewPageIndicator) {
        dom.previewPageIndicator.textContent = t(
          `第 ${page} / ${total} 页`,
          `Page ${page} / ${total}`
        );
      }
      hotPathSigs.inlinePreview = computeInlinePreviewSig();
    } else if (msg.type === "lumen-preview-key") {
      if (msg.key === "Escape") {
        handleEscape();
        if (dom.searchInput) dom.searchInput.focus();
      } else if (msg.code === "Space" || msg.key === " ") {
        postToHost({ type: "open_floating_preview" });
      } else if (msg.key === "ArrowDown" && !msg.shiftKey) {
        state.navigatedSelection = true;
        postToHost({ type: "move_selection", delta: 1 });
        if (dom.searchInput) dom.searchInput.focus();
      } else if (msg.key === "ArrowUp" && !msg.shiftKey) {
        state.navigatedSelection = true;
        postToHost({ type: "move_selection", delta: -1 });
        if (dom.searchInput) dom.searchInput.focus();
      }
    }
  });

  dom.aiTargetLang.addEventListener("change", () => {
    const ai = state.aiStream;
    if (ai && ai.source_text) {
      postToHost({
        type: "run_ai_prompt",
        mode: ai.mode || "translate",
        text: ai.source_text,
        target_lang: dom.aiTargetLang.value,
      });
    }
  });

  dom.aiCancelBtn.addEventListener("click", () => {
    postToHost({ type: "cancel_ai_prompt" });
    if (state.aiStream) {
      state.aiStream = Object.assign({}, state.aiStream, { status: "cancelled" });
      renderAiStreamCard();
    }
  });

  dom.aiRetryBtn.addEventListener("click", () => {
    const ai = state.aiStream;
    if (ai && ai.source_text) {
      postToHost({
        type: "run_ai_prompt",
        mode: ai.mode || "translate",
        text: ai.source_text,
        target_lang: dom.aiTargetLang.hidden ? null : dom.aiTargetLang.value,
      });
    }
  });

  dom.aiReplaceBtn.addEventListener("click", () => {
    const text = state.aiStream && state.aiStream.output;
    if (text) {
      postToHost({ type: "apply_ai_result", action: "replace", text });
    }
  });

  if (dom.aiOpenWindowBtn) {
    dom.aiOpenWindowBtn.addEventListener("click", () => {
      postToHost({ type: "promote_qa_to_agent" });
    });
  }

  dom.aiCopyBtn.addEventListener("click", () => {
    const text = state.aiStream && state.aiStream.output;
    if (text) {
      postToHost({ type: "apply_ai_result", action: "copy", text });
    }
  });

  dom.aiCloseBtn.addEventListener("click", () => {
    closeAiCard();
    dom.searchInput.focus();
  });

  dom.scriptCopyBtn.addEventListener("click", () => {
    const script = state.scriptOutput;
    if (!script) return;
    const text = [script.stdout, script.stderr].filter(Boolean).join("\n");
    if (text) {
      postToHost({ type: "apply_ai_result", action: "copy", text });
    }
  });

  dom.scriptCloseBtn.addEventListener("click", () => {
    closeScriptCard();
    dom.searchInput.focus();
  });

  if (dom.scriptArgInput) {
    dom.scriptArgInput.addEventListener("compositionstart", () => {
      isComposing = true;
      postToHost({ type: "ime_composition", active: true });
    });
    dom.scriptArgInput.addEventListener("compositionend", () => {
      isComposing = false;
      postToHost({ type: "ime_composition", active: false });
    });
    dom.scriptArgInput.addEventListener("keydown", (e) => {
      if (isImeActive(e)) return;
      if (e.key === "Enter" && !e.altKey && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        e.stopPropagation();
        submitScriptArgPrompt();
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        closeScriptArgPrompt();
      }
    });
  }

  if (dom.scriptArgSubmitBtn) {
    dom.scriptArgSubmitBtn.addEventListener("click", () => {
      submitScriptArgPrompt();
    });
  }

  if (dom.scriptArgCancelBtn) {
    dom.scriptArgCancelBtn.addEventListener("click", () => {
      closeScriptArgPrompt();
    });
  }

  if (dom.scriptArgCloseBtn) {
    dom.scriptArgCloseBtn.addEventListener("click", () => {
      closeScriptArgPrompt();
    });
  }

  if (dom.clipboardDetailImageWrap) {
    dom.clipboardDetailImageWrap.addEventListener("pointerdown", (ev) => {
      if (
        ev.button !== 0 ||
        ev.ctrlKey ||
        ev.shiftKey ||
        ev.metaKey ||
        state.panelMode !== "clipboard"
      ) {
        return;
      }
      const idx = state.selectedIndex;
      const row = state.results[idx];
      if (!canDragResultRow(row)) return;
      pendingRowDrag = {
        index: idx,
        row,
        expectedId: row && row.id != null ? String(row.id) : null,
        resultsGen: state.resultsGen,
        startX: ev.clientX,
        startY: ev.clientY,
      };
    });
  }

  if (dom.faytAddIndexBtn) {
    dom.faytAddIndexBtn.addEventListener("click", () => {
      if (state.faytUnindexedFolder) {
        postToHost({ type: "add_folder_to_index", path: state.faytUnindexedFolder });
      }
    });
  }

  if (dom.clipboardFilterBar) {
    dom.clipboardFilterBar.addEventListener("mousedown", (e) => {
      if (e.target && typeof e.target.closest === "function" && e.target.closest(".clipboard-filter-pill")) {
        e.preventDefault();
      }
    });
    dom.clipboardFilterBar.addEventListener("click", (e) => {
      const target = e.target;
      const pill =
        (target &&
          typeof target.closest === "function" &&
          target.closest(".clipboard-filter-pill")) ||
        (target &&
          target.classList &&
          target.classList.contains("clipboard-filter-pill") &&
          target) ||
        null;
      if (!pill) return;
      const filter =
        (pill.dataset && pill.dataset.filter) ||
        (typeof pill.getAttribute === "function" && pill.getAttribute("data-filter")) ||
        "";
      if (!filter) return;
      setClipboardFilter(filter);
    });
  }

  if (dom.clipboardDetailOcrCopyBtn) {
    dom.clipboardDetailOcrCopyBtn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const item = findSelectedClipboardItem();
      const ocrText = item && item.ocr_text ? String(item.ocr_text).trim() : "";
      if (!ocrText) return;
      postToHost({ type: "copy_text", text: ocrText });
    });
  }

  if (dom.clipboardCopyBtn) {
    dom.clipboardCopyBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!item) return;
      postToHost({ type: "clipboard_action", action: "copy", id: item.id });
    });
  }

  if (dom.clipboardOcrBtn) {
    dom.clipboardOcrBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!item || !canRunClipboardOcrOnItem(item)) return;
      postToHost({ type: "clipboard_action", action: "ocr", id: item.id });
    });
  }

  if (dom.clipboardEditBtn) {
    dom.clipboardEditBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!isClipboardTextItem(item)) return;
      startClipboardEdit(item);
    });
  }

  if (dom.clipboardEditSaveBtn) {
    dom.clipboardEditSaveBtn.addEventListener("click", () => {
      saveClipboardEdit();
    });
  }

  if (dom.clipboardEditCancelBtn) {
    dom.clipboardEditCancelBtn.addEventListener("click", () => {
      cancelClipboardEdit({ focusSearch: true });
    });
  }

  if (dom.clipboardEditTextarea) {
    dom.clipboardEditTextarea.addEventListener("keydown", (e) => {
      if (isImeActive(e)) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        cancelClipboardEdit({ focusSearch: true });
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        saveClipboardEdit();
      }
    });
  }

  if (dom.clipboardSelectModeBtn) {
    dom.clipboardSelectModeBtn.addEventListener("click", () => {
      toggleClipboardMultiSelect();
    });
  }

  if (dom.clipboardMergeSep) {
    dom.clipboardMergeSep.addEventListener("change", () => {
      state.clipboardMergeSeparator = resolveClipboardSeparator(dom.clipboardMergeSep.value);
    });
  }

  if (dom.clipboardMergeBtn) {
    dom.clipboardMergeBtn.addEventListener("click", () => {
      pruneClipboardSelectedIds();
      const itemsById = new Map(
        (state.clipboardItems || []).filter(Boolean).map((it) => [String(it.id), it])
      );
      const textIds = state.clipboardSelectedIds.filter((id) =>
        isClipboardTextItem(itemsById.get(id))
      );
      if (textIds.length < 2) return;
      const separator = resolveClipboardSeparator(
        dom.clipboardMergeSep ? dom.clipboardMergeSep.value : state.clipboardMergeSeparator
      );
      state.clipboardMergeSeparator = separator;
      postToHost({
        type: "clipboard_merge",
        ids: textIds,
        separator,
        copy_after: true,
      });
      toggleClipboardMultiSelect(false);
    });
  }

  if (dom.clipboardDeleteManyBtn) {
    dom.clipboardDeleteManyBtn.addEventListener("click", () => {
      pruneClipboardSelectedIds();
      if (state.clipboardSelectedIds.length === 0) return;
      requestClipDeletion(state.clipboardSelectedIds.slice());
    });
  }

  if (dom.clipboardMultiDoneBtn) {
    dom.clipboardMultiDoneBtn.addEventListener("click", () => {
      toggleClipboardMultiSelect(false);
    });
  }

  if (dom.clipboardPreviewBtn) {
    dom.clipboardPreviewBtn.addEventListener("click", () => {
      postToHost({ type: "toggle_inline_preview" });
    });
  }

  if (dom.clipboardSaveSnippetBtn) {
    dom.clipboardSaveSnippetBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!item) return;
      const paths = Array.isArray(item.paths) ? item.paths.filter(Boolean) : [];
      const content = item.text || (paths.length > 0 ? paths.join("\n") : "") || item.preview || "";
      if (!content.trim()) return;
      postToHost({ type: "open_snippets_with_prefill", content });
    });
  }

  if (dom.clipboardPinBtn) {
    dom.clipboardPinBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!item) return;
      postToHost({ type: "clipboard_action", action: "toggle_pin", id: item.id });
    });
  }

  let pendingClipDeletion = null;

  function requestClipDeletion(explicitIds) {
    const ids = Array.isArray(explicitIds) ? explicitIds : selectedClipIdsInDisplayOrder();
    if (!ids.length || hasPendingQueryAck()) return;
    if (state.skipClipDeleteConfirmation || !dom.deleteDialog || typeof dom.deleteDialog.showModal !== "function") {
      postToHost({ type: "clipboard_delete_many", ids });
      if (state.clipboardMultiSelect) toggleClipboardMultiSelect(false);
      return;
    }
    pendingClipDeletion = ids;
    if (dom.deleteSkip) dom.deleteSkip.checked = false;
    if (dom.deleteTitle) {
      dom.deleteTitle.textContent = t(
        `删除选中的 ${ids.length} 条记录？`,
        `Delete ${ids.length} selected clip(s)?`
      );
    }
    if (dom.deleteLabel) dom.deleteLabel.textContent = t("下次不再提示", "Don’t ask again");
    if (dom.deleteAccept) dom.deleteAccept.textContent = t("删除", "Delete");
    if (dom.deleteCancel) dom.deleteCancel.textContent = t("取消", "Cancel");
    dom.deleteDialog.showModal();
  }

  function finishClipDeletion(confirm) {
    const ids = pendingClipDeletion;
    pendingClipDeletion = null;
    if (dom.deleteDialog && typeof dom.deleteDialog.close === "function") {
      dom.deleteDialog.close();
    }
    if (!confirm || !ids || !ids.length) return;
    if (dom.deleteSkip && dom.deleteSkip.checked) {
      postToHost({ type: "set_clip_delete_confirmation", enabled: false });
    }
    postToHost({ type: "clipboard_delete_many", ids });
    if (state.clipboardMultiSelect) {
      toggleClipboardMultiSelect(false);
    } else if (state.clipboardSelectedIds.length > 0) {
      state.clipboardSelectedIds = [];
      state.clipAnchor = null;
      renderClipboardMultiBar();
      renderResults();
      renderClipboardDetailPane();
    }
  }

  if (dom.clipboardFooterDeleteBtn) {
    dom.clipboardFooterDeleteBtn.addEventListener("click", () => requestClipDeletion());
  }
  if (dom.deleteAccept) {
    dom.deleteAccept.addEventListener("click", () => finishClipDeletion(true));
  }
  if (dom.deleteCancel) {
    dom.deleteCancel.addEventListener("click", () => finishClipDeletion(false));
  }
  if (dom.deleteDialog) {
    dom.deleteDialog.addEventListener("cancel", () => finishClipDeletion(false));
  }

  if (dom.clipboardDeleteBtn) {
    dom.clipboardDeleteBtn.addEventListener("click", () => {
      const item = findSelectedClipboardItem();
      if (!item) return;
      requestClipDeletion([String(item.id)]);
    });
  }

  if (dom.clipboardClearUnpinnedBtn) {
    dom.clipboardClearUnpinnedBtn.addEventListener("click", () => {
      postToHost({ type: "clipboard_action", action: "clear_unpinned", id: null });
    });
  }

  if (dom.clipboardSortBtn) {
    dom.clipboardSortBtn.addEventListener("mousedown", (ev) => ev.preventDefault());
    dom.clipboardSortBtn.addEventListener("click", () => {
      cycleClipboardSort();
    });
  }

  if (dom.fileSortBtn) {
    dom.fileSortBtn.addEventListener("mousedown", (ev) => ev.preventDefault());
    dom.fileSortBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      setFileSortMenuOpen(!state.fileSortMenuOpen);
    });
  }

  if (dom.fileSortMenu) {
    dom.fileSortMenu.addEventListener("mousedown", (ev) => ev.preventDefault());
    dom.fileSortMenu.addEventListener("click", (ev) => {
      const target = ev.target && typeof ev.target.closest === "function"
        ? ev.target.closest(".file-sort-option")
        : ev.target;
      if (!target) return;
      const chosen =
        (target.dataset && target.dataset.sort) ||
        (typeof target.getAttribute === "function" && target.getAttribute("data-sort")) ||
        "";
      if (chosen) {
        setFileSort(chosen);
      }
    });
  }

  document.addEventListener("click", (ev) => {
    if (!state.fileSortMenuOpen) return;
    if (
      dom.fileSortControl &&
      typeof dom.fileSortControl.contains === "function" &&
      dom.fileSortControl.contains(ev.target)
    ) {
      return;
    }
    setFileSortMenuOpen(false);
  });

  dom.openSettingsBtn.addEventListener("click", () => {
    postToHost({ type: "open_settings", tab: null });
  });

  dom.resultsPane.addEventListener("scroll", () => {
    if (isLocalQuickSwitchMode() || state.results.length === 0) return;
    maybeLoadMoreImagesOnScroll();
    if (virtualScrollRaf !== null) return;
    virtualScrollRaf = requestAnimationFrame(() => {
      virtualScrollRaf = null;
      renderVirtualWindow(false);
    });
  });

  // Global keyboard shortcuts (strictly guarded against IME composition)
  document.addEventListener("keydown", (e) => {
    if (isImeActive(e)) {
      return;
    }

    const key = e.key;
    if (pendingClipDeletion) {
      if (key === "Enter" || key === "Escape") {
        e.preventDefault();
        if (!e.repeat) finishClipDeletion(key === "Enter");
      }
      return;
    }
    // Clipboard item deletion uses Forward Delete (`Delete`) only — bare `Backspace` always
    // edits `#search-input` even after ArrowUp/ArrowDown browsing.
    const cursorAtInputEnd =
      !dom.searchInput ||
      !dom.searchInput.value ||
      (typeof dom.searchInput.selectionStart === "number" &&
        typeof dom.searchInput.selectionEnd === "number" &&
        dom.searchInput.selectionStart === dom.searchInput.value.length &&
        dom.searchInput.selectionEnd === dom.searchInput.value.length);
    if (
      state.panelMode === "clipboard" &&
      !isContextMenuOpen() &&
      !isClipboardEditing() &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      !e.shiftKey &&
      key === "Delete" &&
      (state.navigatedSelection || !(dom.searchInput && dom.searchInput.value) || cursorAtInputEnd)
    ) {
      e.preventDefault();
      if (!e.repeat) requestClipDeletion();
      return;
    }
    const matchedAction = kbMatch(e);

    // Open Settings (customizable, default Ctrl+,)
    if (matchedAction === "panel.open_settings") {
      e.preventDefault();
      postToHost({ type: "open_settings", tab: null });
      return;
    }

    // Context Quick Actions shortcuts (customizable, default Ctrl+1..4 when query empty & context captured)
    if (
      matchedAction === "panel.quick_action_1" ||
      matchedAction === "panel.quick_action_2" ||
      matchedAction === "panel.quick_action_3" ||
      matchedAction === "panel.quick_action_4"
    ) {
      const quickActions = getContextQuickActions();
      const actionIdx = Number(matchedAction.slice(-1)) - 1;
      if (quickActions[actionIdx]) {
        e.preventDefault();
        quickActions[actionIdx].run();
        return;
      }
    }

    // Multi-file handoff to AI Agent (customizable, default Ctrl+Shift+A)
    if (
      matchedAction === "panel.ask_ai_selected" &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen()
    ) {
      if (state.selectedFilePaths.length > 0) {
        e.preventDefault();
        askAgentWithSelectedFiles(null);
        return;
      }
      const selectedRow = state.results[state.selectedIndex];
      if (isSelectableFileRow(selectedRow)) {
        e.preventDefault();
        postToHost({
          type: "ask_agent_with_files",
          paths: [selectedRow.path],
          prompt: null,
        });
        return;
      }
    }

    // Strip captured context (customizable, default Ctrl+Shift+Backspace)
    if (matchedAction === "panel.strip_context") {
      if (state.capturedContext) {
        e.preventDefault();
        postToHost({ type: "strip_captured_context" });
      }
      return;
    }

    // Context menu keyboard navigation
    if (isContextMenuOpen()) {
      if (key === "ArrowDown") {
        e.preventDefault();
        if (state.contextItems.length > 0) {
          state.contextSelectedIndex = (state.contextSelectedIndex + 1) % state.contextItems.length;
          renderContextMenu();
        }
        return;
      }
      if (key === "ArrowUp") {
        e.preventDefault();
        if (state.contextItems.length > 0) {
          state.contextSelectedIndex =
            (state.contextSelectedIndex - 1 + state.contextItems.length) % state.contextItems.length;
          renderContextMenu();
        }
        return;
      }
      if (key === "Enter" && !e.altKey) {
        e.preventDefault();
        const item = state.contextItems[state.contextSelectedIndex];
        if (item) {
          postToHost({
            type: "run_context_action",
            action_id: item.id,
            path: currentContextTargetPath(),
          });
        }
        return;
      }
      if (key === "ArrowLeft" || key === "Backspace") {
        e.preventDefault();
        e.stopPropagation();
        const backId = activeContextSubmenuBackAction();
        if (backId) {
          postToHost({
            type: "run_context_action",
            action_id: backId,
            path: currentContextTargetPath(),
          });
        } else if (key === "ArrowLeft") {
          postToHost({ type: "toggle_context_menu" });
        }
        return;
      }
      if (key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        const backId = activeContextSubmenuBackAction();
        if (backId) {
          postToHost({
            type: "run_context_action",
            action_id: backId,
            path: currentContextTargetPath(),
          });
        } else {
          postToHost({ type: "toggle_context_menu" });
        }
        return;
      }
      if (
        matchedAction === "panel.toggle_context_menu" ||
        (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && key === "Enter" && !matchedAction)
      ) {
        e.preventDefault();
        postToHost({ type: "toggle_context_menu" });
        return;
      }
      return;
    }

    // Script argument inline prompt card keyboard guard
    if (isScriptArgPromptOpen()) {
      if (key === "Escape") {
        e.preventDefault();
        closeScriptArgPrompt();
        return;
      }
      if (key === "Enter" && !e.altKey && !e.metaKey && !e.ctrlKey && document.activeElement === dom.scriptArgInput) {
        e.preventDefault();
        submitScriptArgPrompt();
        return;
      }
      return;
    }

    // Clipboard inline edit keyboard guard (Esc cancels edit without hiding launcher; Ctrl+Enter saves)
    if (isClipboardEditing()) {
      if (key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        cancelClipboardEdit({ focusSearch: true });
        return;
      }
      if ((e.ctrlKey || e.metaKey) && key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        saveClipboardEdit();
        return;
      }
      return;
    }

    // AI / Translation card & Script output card keyboard shortcuts and scrolling
    if (isAiStreamOpen() && dom.aiStreamCard && !dom.aiStreamCard.hidden) {
      if (key === "PageDown" || key === "PageUp") {
        if (dom.aiOutputText) {
          e.preventDefault();
          const step = Math.max(120, Math.floor(dom.aiOutputText.clientHeight * 0.85));
          dom.aiOutputText.scrollTop += key === "PageDown" ? step : -step;
        }
        return;
      }
      const ai = state.aiStream;
      const statusLower = String((ai && ai.status) || "").toLowerCase();
      const isStreaming = statusLower === "streaming" || statusLower === "loading";
      const hasOutput = Boolean(ai && ai.output && ai.output.length > 0);
      if (
        matchedAction === "panel.alternate_action" &&
        ai &&
        ai.can_replace &&
        hasOutput &&
        !isStreaming
      ) {
        e.preventDefault();
        postToHost({ type: "apply_ai_result", action: "replace", text: ai.output });
        return;
      }
      if (key === "Enter" && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) {
        if (!isInteractiveFormControlFocused()) {
          e.preventDefault();
          if (hasOutput && !isStreaming) {
            postToHost({ type: "apply_ai_result", action: "copy", text: ai.output });
          }
          return;
        }
        if (document.activeElement === dom.searchInput) {
          e.preventDefault();
          return;
        }
      }
    }

    if (isScriptOutputOpen() && dom.scriptOutputCard && !dom.scriptOutputCard.hidden) {
      if (key === "PageDown" || key === "PageUp") {
        if (dom.scriptMonoScroll) {
          e.preventDefault();
          const step = Math.max(120, Math.floor(dom.scriptMonoScroll.clientHeight * 0.85));
          dom.scriptMonoScroll.scrollTop += key === "PageDown" ? step : -step;
        }
        return;
      }
      if (key === "Enter" && !e.altKey && !e.metaKey && (!isInteractiveFormControlFocused() || document.activeElement === dom.searchInput)) {
        e.preventDefault();
        return;
      }
    }

    // Quick copy name (default Ctrl+Shift+C) / copy path (default Ctrl+Alt+C)
    if (!isAiStreamOpen() && !isScriptOutputOpen()) {
      if (matchedAction === "panel.copy_name") {
        e.preventDefault();
        postToHost({ type: "run_quick_action", action_id: "copy_name" });
        return;
      }
      if (matchedAction === "panel.copy_path") {
        e.preventDefault();
        postToHost({ type: "run_quick_action", action_id: "copy_path" });
        return;
      }
    }

    // Focus search input cleanly (default Ctrl+L)
    if (matchedAction === "panel.focus_search") {
      e.preventDefault();
      dom.searchInput.focus();
      dom.searchInput.select();
      return;
    }

    // Toggle inline preview (default Ctrl+Y)
    if (matchedAction === "panel.toggle_inline_preview") {
      e.preventDefault();
      postToHost({ type: "toggle_inline_preview" });
      return;
    }

    // Toggle context menu (default Ctrl+K, plus implicit Alt+Enter when unbound elsewhere)
    if (
      matchedAction === "panel.toggle_context_menu" ||
      (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && key === "Enter" && !matchedAction)
    ) {
      e.preventDefault();
      postToHost({ type: "toggle_context_menu" });
      return;
    }

    // Open floating preview: Space when navigated onto a previewable row (or outside inputs),
    // customizable shortcut (default F4), or implicit Ctrl+Shift+Space fallback when unbound elsewhere.
    const isSpaceKey = e.code === "Space" || key === " ";
    const inputFocused = document.activeElement === dom.searchInput;
    const noModifiers = !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey;
    if (
      state.panelMode === "clipboard" &&
      state.clipboardSelectedIds.length > 1 &&
      ((isSpaceKey && noModifiers && state.navigatedSelection) ||
        matchedAction === "panel.toggle_floating_preview")
    ) {
      e.preventDefault();
      return;
    }
    const canSpacePreview =
      noModifiers &&
      isSpaceKey &&
      hasSelectedPreviewableRow() &&
      ((inputFocused && state.navigatedSelection) || !isInteractiveFormControlFocused());
    if (
      matchedAction === "panel.toggle_floating_preview" ||
      (e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey && isSpaceKey && !matchedAction) ||
      canSpacePreview
    ) {
      e.preventDefault();
      postToHost({ type: "open_floating_preview" });
      return;
    }

    // 30-Second Quick Tour keyboard navigation (ArrowLeft / ArrowRight when search input is empty)
    if (
      state.quickTourOnly &&
      isOnboardingVisible() &&
      noModifiers &&
      (!dom.searchInput || dom.searchInput.value.length === 0) &&
      (key === "ArrowRight" || key === "ArrowLeft")
    ) {
      e.preventDefault();
      const curStep = Math.max(0, Math.min(2, state.onboardingStep || 0));
      const nextStep = key === "ArrowRight" ? Math.min(2, curStep + 1) : Math.max(0, curStep - 1);
      if (nextStep !== curStep) {
        state.onboardingStep = nextStep;
        renderOnboardingCard();
      }
      return;
    }

    // Right-Arrow (`→`) opens Context Action Menu when caret is at end of search input
    // (or search input is not focused), not composing IME, and a result row is selected (#174).
    if (
      key === "ArrowRight" &&
      noModifiers &&
      !isImeActive(e) &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isOnboardingVisible() &&
      !isClipboardEditing() &&
      !isLocalQuickSwitchMode() &&
      state.results.length > 0
    ) {
      const inputEl = dom.searchInput;
      const valLen = inputEl ? String(inputEl.value || "").length : 0;
      const selStart = inputEl && typeof inputEl.selectionStart === "number" ? inputEl.selectionStart : valLen;
      const selEnd = inputEl && typeof inputEl.selectionEnd === "number" ? inputEl.selectionEnd : valLen;
      const caretAtEnd = !inputEl || document.activeElement !== inputEl || (selStart === valLen && selEnd === valLen);
      if (caretAtEnd) {
        e.preventDefault();
        postToHost({ type: "toggle_context_menu" });
        return;
      }
    }

    // Local Quick Switch fallback navigation when query empty and host returned banner folders
    if (isLocalQuickSwitchMode()) {
      if (key === "ArrowDown") {
        e.preventDefault();
        state.navigatedSelection = true;
        state.localQuickSwitchIndex =
          (state.localQuickSwitchIndex + 1) % state.quickSwitchFolders.length;
        updateSelectedRowHighlight();
        return;
      }
      if (key === "ArrowUp") {
        e.preventDefault();
        state.navigatedSelection = true;
        state.localQuickSwitchIndex =
          (state.localQuickSwitchIndex - 1 + state.quickSwitchFolders.length) %
          state.quickSwitchFolders.length;
        updateSelectedRowHighlight();
        return;
      }
      if (key === "Enter") {
        e.preventDefault();
        const folder = state.quickSwitchFolders[state.localQuickSwitchIndex];
        if (folder) {
          postToHost({ type: "quick_switch_select", path: folder.path, is_dir: true });
        }
        return;
      }
      if (key === "Tab" && !e.shiftKey) {
        const folder = state.quickSwitchFolders[state.localQuickSwitchIndex];
        if (folder) {
          e.preventDefault();
          postToHost({ type: "push_folder_scope", path: folder.path, name: folder.name });
        }
        return;
      }
    }

    // PDF inline preview pagination (PageUp / PageDown)
    if (
      (key === "PageDown" || key === "PageUp") &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      !e.shiftKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      state.inlinePreview &&
      state.inlinePreview.type === "ready" &&
      String(state.inlinePreview.format || "").toLowerCase() === "pdf"
    ) {
      const total = Number(state.inlinePreview.total_pages) || 0;
      if (total > 1) {
        const rawCur = Number(state.inlinePreview.current_page);
        const cur =
          Number.isFinite(rawCur) && rawCur >= 1
            ? Math.min(total, Math.floor(rawCur))
            : 1;
        const target =
          key === "PageDown" ? Math.min(total, cur + 1) : Math.max(1, cur - 1);
        e.preventDefault();
        if (target !== cur) {
          if (state.inlinePdfContinuousReady && dom.previewFrame && dom.previewFrame.contentWindow) {
            dom.previewFrame.contentWindow.postMessage(
              { type: "lumen-pdf-scroll-to", page: target },
              "*"
            );
          } else {
            postToHost({ type: "preview_pdf_page", page: target });
          }
        }
        return;
      }
    }

    // Toggle multi-select on highlighted file/folder (Ctrl+Space)
    if (
      (e.code === "Space" || key === " ") &&
      e.ctrlKey &&
      !e.shiftKey &&
      !e.altKey &&
      !e.metaKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isOnboardingVisible() &&
      state.results.length > 0
    ) {
      const curIdx = Math.max(0, Math.min(state.results.length - 1, state.selectedIndex));
      const curRow = state.results[curIdx];
      if (isSelectableFileRow(curRow)) {
        e.preventDefault();
        state.navigatedSelection = true;
        toggleSelectedFilePath(curRow.path);
        state.multiSelectAnchorIndex = curIdx;
        return;
      }
    }

    // Multi-file range selection (Shift+ArrowDown / Shift+ArrowUp)
    const isArrowDown = key === "ArrowDown" || e.code === "ArrowDown";
    const isArrowUp = key === "ArrowUp" || e.code === "ArrowUp";
    if (
      (isArrowDown || isArrowUp) &&
      state.panelMode !== "clipboard" &&
      e.shiftKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      !isOnboardingVisible() &&
      state.results.length > 0
    ) {
      e.preventDefault();
      state.navigatedSelection = true;
      const delta = isArrowDown ? 1 : -1;
      const curIdx = Math.max(0, Math.min(state.results.length - 1, state.selectedIndex));
      const nextIdx = Math.max(0, Math.min(state.results.length - 1, curIdx + delta));
      const curRow = state.results[curIdx];
      const nextRow = state.results[nextIdx];
      if (state.multiSelectAnchorIndex < 0) {
        state.multiSelectAnchorIndex = curIdx;
      }
      if (isSelectableFileRow(curRow) && !hasSelectedFilePath(curRow.path)) {
        addSelectedFilePath(curRow.path);
      } else if (
        nextIdx !== curIdx &&
        isSelectableFileRow(curRow) &&
        isSelectableFileRow(nextRow) &&
        hasSelectedFilePath(curRow.path) &&
        hasSelectedFilePath(nextRow.path)
      ) {
        removeSelectedFilePath(curRow.path);
      }
      if (nextIdx !== curIdx) {
        if (isSelectableFileRow(nextRow) && !hasSelectedFilePath(nextRow.path)) {
          addSelectedFilePath(nextRow.path);
        }
        state.selectedIndex = nextIdx;
        syncSelectedRowId();
        updateSelectedRowHighlight();
        renderHeaderControls();
        renderClipboardDetailPane();
        postToHost({ type: "move_selection", delta });
        if (isArrowDown) {
          maybeLoadMoreImagesForSelection();
        }
      }
      return;
    }

    if (state.panelMode === "clipboard" && !isClipboardEditing() && state.results.length > 0) {
      const reopen = Boolean(e.ctrlKey || e.metaKey);
      if (
        key === "Enter" &&
        !e.altKey &&
        !e.shiftKey &&
        (reopen || state.clipboardSelectedIds.length > 1 || state.clipboardMultiSelect)
      ) {
        e.preventDefault();
        if (state.clipboardMultiSelect && state.clipboardSelectedIds.length === 0) {
          return;
        }
        const ids = selectedClipIdsInDisplayOrder();
        if (!e.repeat && ids.length > 0 && !hasPendingQueryAck()) {
          postToHost({ type: "paste_clips", ids, results_gen: state.resultsGen, reopen });
        }
        return;
      }
      if (e.shiftKey && (isArrowDown || isArrowUp) && !e.ctrlKey && !e.altKey && !e.metaKey) {
        const next = state.selectedIndex + (isArrowDown ? 1 : -1);
        if (!state.results[next]) {
          e.preventDefault();
          return;
        }
        selectClip(next, e);
      } else if (
        !e.shiftKey &&
        !state.clipboardMultiSelect &&
        ["ArrowDown", "ArrowUp", "PageUp", "PageDown", "Home", "End"].includes(key) &&
        state.clipboardSelectedIds.length > 0
      ) {
        state.clipboardSelectedIds = [];
        state.clipAnchor = null;
        renderClipboardMultiBar();
      }
    }

    // Selection navigation (ArrowUp / ArrowDown / PageUp / PageDown / Home / End)
    if (key === "ArrowDown") {
      e.preventDefault();
      state.navigatedSelection = true;
      if (state.results.length > 0) {
        state.selectedIndex = (state.selectedIndex + 1) % state.results.length;
        syncSelectedRowId();
        updateSelectedRowHighlight();
        renderHeaderControls();
        renderClipboardDetailPane();
      }
      postToHost({ type: "move_selection", delta: 1 });
      maybeLoadMoreImagesForSelection();
      return;
    }
    if (key === "ArrowUp") {
      e.preventDefault();
      state.navigatedSelection = true;
      if (state.results.length > 0) {
        state.selectedIndex = (state.selectedIndex - 1 + state.results.length) % state.results.length;
        syncSelectedRowId();
        updateSelectedRowHighlight();
        renderHeaderControls();
        renderClipboardDetailPane();
      }
      postToHost({ type: "move_selection", delta: -1 });
      return;
    }
    if (
      (key === "PageDown" || key === "PageUp") &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      !e.shiftKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      state.results.length > 0
    ) {
      e.preventDefault();
      state.navigatedSelection = true;
      const delta = key === "PageDown" ? 8 : -8;
      state.selectedIndex = Math.max(0, Math.min(state.results.length - 1, state.selectedIndex + delta));
      syncSelectedRowId();
      updateSelectedRowHighlight();
      renderHeaderControls();
      renderClipboardDetailPane();
      postToHost({ type: "move_selection", delta });
      if (key === "PageDown") {
        maybeLoadMoreImagesForSelection();
      }
      return;
    }
    if (
      (key === "Home" || key === "End") &&
      !e.altKey &&
      !e.metaKey &&
      !e.shiftKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      state.results.length > 0 &&
      (e.ctrlKey || !inputFocused || state.navigatedSelection || !dom.searchInput.value)
    ) {
      e.preventDefault();
      state.navigatedSelection = true;
      state.selectedIndex = key === "End" ? state.results.length - 1 : 0;
      syncSelectedRowId();
      updateSelectedRowHighlight();
      renderHeaderControls();
      renderClipboardDetailPane();
      postToHost({ type: "move_selection", delta: key === "End" ? 1000000 : -1000000 });
      if (key === "End") {
        maybeLoadMoreImagesForSelection();
      }
      return;
    }

    // Run selected app or local executable as Administrator (customizable, default Ctrl+Shift+Enter)
    if (
      matchedAction === "panel.run_as_admin" &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      (!isInteractiveFormControlFocused() || inputFocused)
    ) {
      const selectedRow = state.results[state.selectedIndex];
      const rowPath = (selectedRow && selectedRow.path ? String(selectedRow.path) : "").trim();
      const lowerPath = rowPath.toLowerCase();
      const elevatableExtRe = /\.(exe|lnk|bat|cmd|ps1|msi|msc)$/i;
      const canRunAdmin =
        Boolean(selectedRow && rowPath && selectedRow.availability !== "placeholder") &&
        ((selectedRow.kind === "app" &&
          (lowerPath.startsWith("shell:")
            ? lowerPath.startsWith("shell:appsfolder\\microsoft.windowsterminal_") ||
              lowerPath.startsWith("shell:appsfolder\\microsoft.windowsterminalpreview_") ||
              lowerPath.startsWith("shell:appsfolder\\microsoft.powershell_")
            : elevatableExtRe.test(lowerPath))) ||
          (selectedRow.kind === "file" &&
            !isFolderRow(selectedRow) &&
            elevatableExtRe.test(lowerPath)));
      if (canRunAdmin) {
        e.preventDefault();
        postToHost({
          type: "run_context_action",
          action_id: "run_as_admin",
          path: rowPath,
        });
        return;
      }
    }

    // Quick-copy for clipboard items and snippets (customizable, default Shift+Enter)
    if (
      matchedAction === "panel.clipboard_quick_action" &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      (!isInteractiveFormControlFocused() || inputFocused)
    ) {
      const selectedRow = state.results[state.selectedIndex];
      if (selectedRow && (selectedRow.kind === "clipboard_item" || selectedRow.kind === "snippet")) {
        e.preventDefault();
        postToHost({
          type: "run_context_action",
          action_id: selectedRow.kind === "clipboard_item" ? "copy_clipboard" : "copy_snippet",
          path: selectedRow.path || selectedRow.id,
        });
        return;
      }
    }

    // Alternate action on selected row (customizable, default Ctrl+Enter)
    if (
      matchedAction === "panel.alternate_action" &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      (!isInteractiveFormControlFocused() || inputFocused)
    ) {
      e.preventDefault();
      if (state.results.length > 0) {
        postActivateRow(state.selectedIndex, true);
      }
      return;
    }

    // Activate selected row (locked bare Enter)
    if (
      key === "Enter" &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      !e.shiftKey &&
      !isAiStreamOpen() &&
      !isScriptOutputOpen() &&
      !isScriptArgPromptOpen() &&
      (!isInteractiveFormControlFocused() || inputFocused)
    ) {
      e.preventDefault();
      if (state.results.length > 0) {
        postActivateRow(state.selectedIndex, false);
      }
      return;
    }

    // Clipboard mode Tab: first accept active clipboard filter hint (forward Tab only);
    // otherwise cycle clipboard type filter pills (Tab / Shift+Tab).
    if (
      key === "Tab" &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      (isClipboardFilterBarVisible() || isClipboardSplitOpen()) &&
      !isClipboardEditing() &&
      !isContextMenuOpen()
    ) {
      e.preventDefault();
      if (!e.shiftKey) {
        const clipSuggestions = computeFilterSuggestions(dom.searchInput.value);
        if (clipSuggestions.length > 0) {
          applyFilterSuggestion(clipSuggestions[0]);
          return;
        }
      }
      cycleClipboardFilter(e.shiftKey ? -1 : 1);
      return;
    }

    // Scope into folder, complete command hint, or accept filter suggestion (Tab)
    if (key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      const selected = state.results[state.selectedIndex];
      if (selected && selected.kind === "command_hint") {
        e.preventDefault();
        postActivateRow(state.selectedIndex, false);
        return;
      }
      const filterSuggestions = !state.navigatedSelection
        ? computeFilterSuggestions(dom.searchInput.value)
        : [];
      const trailingToken = (dom.searchInput.value.split(/\s+/).pop() || "").toLowerCase();
      const explicitFilter =
        trailingToken.includes(":") ||
        dom.searchInput.value.includes(" ") ||
        trailingToken.length >= 2 ||
        !isFolderRow(selected);
      if (filterSuggestions.length > 0 && explicitFilter) {
        e.preventDefault();
        applyFilterSuggestion(filterSuggestions[0]);
        return;
      }
      if (isFolderRow(selected)) {
        e.preventDefault();
        postToHost({
          type: "push_folder_scope",
          path: selected.path,
          name: selected.title || selected.path,
        });
        return;
      }
    }

    // Pop folder scope when Backspace pressed at start of input with empty selection
    if (
      key === "Backspace" &&
      inputFocused &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      state.scopeStack.length > 0 &&
      dom.searchInput.selectionStart === 0 &&
      dom.searchInput.selectionEnd === 0
    ) {
      e.preventDefault();
      postToHost({ type: "pop_folder_scope" });
      return;
    }

    // Layered Escape dismiss
    if (key === "Escape") {
      e.preventDefault();
      handleEscape();
      return;
    }

    // If user starts typing printable text while results list has browse focus, hand focus back to searchInput
    if (
      !isInteractiveFormControlFocused() &&
      !isSpaceKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      key.length === 1
    ) {
      dom.searchInput.focus();
    }
  });

  window.addEventListener("focus", () => {
    if (isScriptArgPromptOpen() && dom.scriptArgInput) {
      dom.scriptArgInput.focus();
      return;
    }
    if (isClipboardEditing() && dom.clipboardEditTextarea) {
      dom.clipboardEditTextarea.focus();
      return;
    }
    focusSearchInputIfEligible();
  });

  if (dom.searchInput && typeof dom.searchInput.addEventListener === "function") {
    dom.searchInput.addEventListener("focus", () => {
      if (activeWake && activeWake.inputReadyUs === null && isWakeInputReady()) {
        activeWake.inputReadyUs = perfDeltaUs(activeWake.tRecv);
      }
    });
  }

  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      cancelActiveWake();
    }
    if (document.hidden && (state.clipboardEditingId || state.clipboardMultiSelect)) {
      resetClipboardInteractiveState();
      renderClipboardMultiBar();
      renderClipboardDetailPane();
    }
  });

  window.addEventListener("blur", () => {
    pendingHeaderDrag = null;
    pendingRowDrag = null;
    if (isComposing) {
      isComposing = false;
      postToHost({ type: "ime_composition", active: false });
    }
  });

  if (window.chrome && window.chrome.webview && typeof window.chrome.webview.addEventListener === "function") {
    window.chrome.webview.addEventListener("message", (event) => {
      handleHostMessage(event.data);
    });
  } else {
    window.addEventListener("message", (event) => {
      handleHostMessage(event.data);
    });
  }

  // Initial static render & bridge ready handshake
  renderAll();
  if (dom.searchInput) {
    dom.searchInput.focus();
  }
  if (window.__LUMEN_TEST__) {
    window.__LUMEN_TEST__.app = {
      splitClosedQaMarkdownPrefix,
      renderQaMarkdown,
      scheduleQaMarkdownRender,
      selectFileRange,
      clearSelectedFilePaths,
      startClipboardEdit,
      cancelClipboardEdit,
      saveClipboardEdit,
      toggleClipboardMultiSelect,
      toggleClipboardSelectedId,
      renderClipboardDetailPane,
      renderClipboardFilterBar,
      setClipboardFilter,
      cycleClipboardFilter,
      setClipboardSort,
      cycleClipboardSort,
      setFileSort,
      setFileSortMenuOpen,
      isFileSortControlVisible,
      renderFooter,
      renderFilterHints,
      computeFilterSuggestions,
      formatFileSortSize,
      formatFileSortTime,
      renderClipboardMultiBar,
      renderBrowserTabDetailPane,
      renderQuickTourReturnBar,
      returnToQuickTour,
      prefillFromTour,
      handleEscape,
      emitQueryChanged,
      handleHostMessage,
      syncQueryFromHost,
      cancelActiveWake,
      focusSearchInputIfEligible,
      renderIndexStatus,
      getHotPathRenderCounts,
      resetHotPathRenderCounts,
      getActiveWakeId: () => (activeWake ? activeWake.id : 0),
      getQueryGenState: () => ({
        clientQueryGen,
        lastAckedQueryGen,
        lastSentQuery,
        isComposing,
      }),
      state,
      dom,
      keybindings,
    };
  }
  postToHost({ type: "ready" });
})();
