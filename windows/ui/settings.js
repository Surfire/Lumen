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

  const VK_LABELS = {
    0x20: "Space",
    0x0d: "Enter",
    0x09: "Tab",
    0x1b: "Esc",
    0x08: "Backspace",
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
    hotkeyConflictBanner: document.getElementById("hotkey-conflict-banner"),
    themeSegmented: document.getElementById("theme-segmented"),
    localeSelect: document.getElementById("locale-select"),
    fileActionSegmented: document.getElementById("file-action-segmented"),
    selectionEnabledToggle: document.getElementById("selection-enabled-toggle"),
    clipboardEnabledToggle: document.getElementById("clipboard-enabled-toggle"),
    clipboardLimitRange: document.getElementById("clipboard-limit-range"),
    clipboardLimitInput: document.getElementById("clipboard-limit-input"),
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
    indexReindexBtn: document.getElementById("index-reindex-btn"),
    indexStatusDot: document.getElementById("index-status-dot"),
    indexStatusSummary: document.getElementById("index-status-summary"),
    indexTotalPill: document.getElementById("index-total-pill"),
    indexStatusMsg: document.getElementById("index-status-msg"),
    scopeDocumentsToggle: document.getElementById("scope-documents-toggle"),
    scopeEnableImagesToggle: document.getElementById("scope-enable-images-toggle"),
    scopeImageOcrToggle: document.getElementById("scope-image-ocr-toggle"),
    ocrLanguagesList: document.getElementById("ocr-languages-list"),
    addScopeContentBtn: document.getElementById("add-scope-content-btn"),
    addScopeAllowBtn: document.getElementById("add-scope-allow-btn"),
    addScopeDenyBtn: document.getElementById("add-scope-deny-btn"),
    scopeContentList: document.getElementById("scope-content-list"),
    scopeAllowList: document.getElementById("scope-allow-list"),
    scopeDenyList: document.getElementById("scope-deny-list"),
    scopeRootsWrap: document.getElementById("scope-roots-wrap"),
    scopeRootsList: document.getElementById("scope-roots-list"),
    scopeDirtyPill: document.getElementById("scope-dirty-pill"),
    scopeRevertBtn: document.getElementById("scope-revert-btn"),
    scopeApplyBtn: document.getElementById("scope-apply-btn"),
    externalVolumesList: document.getElementById("external-volumes-list"),
    mftDisclosure: document.getElementById("mft-disclosure"),
    mftVolumesList: document.getElementById("mft-volumes-list"),
    gemmaBackendBadge: document.getElementById("gemma-backend-badge"),
    gemmaVramBadge: document.getElementById("gemma-vram-badge"),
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
    gemmaIndexBtn: document.getElementById("gemma-index-btn"),
    gemmaDownloadBtn: document.getElementById("gemma-download-btn"),
    gemmaImportBtn: document.getElementById("gemma-import-btn"),
    gemmaOpenDirBtn: document.getElementById("gemma-open-dir-btn"),
    gemmaRefreshBtn: document.getElementById("gemma-refresh-btn"),
    localOpenAiDisclosure: document.getElementById("local-openai-disclosure"),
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
    aboutIndexMsgWrap: document.getElementById("about-index-msg-wrap"),
    aboutIndexMsg: document.getElementById("about-index-msg"),
    diagnosisPickBtn: document.getElementById("diagnosis-pick-btn"),
    diagnosisResultWell: document.getElementById("diagnosis-result-well"),
    diagnosisPath: document.getElementById("diagnosis-path"),
    diagnosisNameVal: document.getElementById("diagnosis-name-val"),
    diagnosisTextVal: document.getElementById("diagnosis-text-val"),
    diagnosisSemanticVal: document.getElementById("diagnosis-semantic-val"),
    diagnosisErrorBanner: document.getElementById("diagnosis-error-banner"),
    updateStatusBadge: document.getElementById("update-status-badge"),
    updateCurrentVersion: document.getElementById("update-current-version"),
    autoCheckUpdatesToggle: document.getElementById("auto-check-updates-toggle"),
    updateChannelSelect: document.getElementById("update-channel-select"),
    updateNotesWrap: document.getElementById("update-notes-wrap"),
    updateNotesBody: document.getElementById("update-notes-body"),
    updateShaWrap: document.getElementById("update-sha-wrap"),
    updateShaText: document.getElementById("update-sha-text"),
    updateErrorBanner: document.getElementById("update-error-banner"),
    updateCheckBtn: document.getElementById("update-check-btn"),
    updateDownloadBtn: document.getElementById("update-download-btn"),
    updateInstallBtn: document.getElementById("update-install-btn"),
    updateReleasesBtn: document.getElementById("update-releases-btn"),
    openDataDirBtn: document.getElementById("open-data-dir-btn"),
    aboutMeta: document.getElementById("about-meta"),
    aboutColophon: document.getElementById("about-colophon"),
    aboutColophonSuffix: document.getElementById("about-colophon-suffix"),
    aboutDataDir: document.getElementById("about-data-dir"),
    aboutPortableBadge: document.getElementById("about-portable-badge"),
    cheatGlobalHotkey: document.getElementById("cheat-global-hotkey"),
    toast: document.getElementById("settings-toast"),
  };

  let activeTab = "general";
  let snapshot = {
    app_version: "1.0.0",
    theme_mode: "system",
    dark_mode: null,
    locale: null,
    launch_at_login: false,
    default_file_action: "open",
    hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    hotkey_modifiers: MOD_ALT,
    hotkey_vk: 0x20,
    folder_aliases: {},
    quick_switch_folders: [],
    clipboard_enabled: true,
    clipboard_limit: 200,
    clipboard_items: [],
    selection_enabled: true,
    bookmarks_enabled: true,
    currency_auto_refresh: true,
    currency_updated_at: null,
    snippets: [],
    index_scope: {
      roots: [],
      allow: [],
      deny: [],
      documents: true,
      content_roots: [],
      image_ocr: false,
      enable_images: true,
    },
    index_status: null,
    file_diagnosis: null,
    external_volumes: [],
    ocr_status: { available: false, languages: [] },
    mft_status: { enabled: false, volumes: [] },
    mft_acceleration_enabled: false,
    gemma_semantic_enabled: false,
    auto_check_updates: true,
    update_channel: "stable",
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
      semantic_chunks: 0,
      image_vectors: 0,
      downloading: false,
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
    gemma_mirror: "huggingface",
    local_openai_test_result: null,
  };

  let scopeDraft = cloneScope(snapshot.index_scope);
  let scopeDirty = false;
  let recordingHotkey = false;
  let isComposing = false;
  let confirmClearClipboard = false;
  let editingProviderId = null;
  let editingSnippetId = null;
  let localOpenAiDisclosureTouched = false;
  let clipboardDebounceTimer = null;
  let toastTimer = null;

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
    const loc = snapshot.locale || navigator.language || "zh-CN";
    return /^zh/i.test(loc);
  }

  function t(zhText, enText) {
    return isZh() ? zhText : enText;
  }

  function isImeActive(e) {
    return (
      isComposing ||
      Boolean(e && (e.isComposing || e.key === "Process" || e.keyCode === 229 || e.which === 229))
    );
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
    };
  }

  function normalizedAppVersion() {
    const raw = String(snapshot.app_version || "1.0.0").trim().replace(/^v/i, "");
    return raw || "1.0.0";
  }

  function normalizeTab(rawHash) {
    const cleaned = String(rawHash || "").replace(/^#/, "").trim().toLowerCase();
    const mapped = TAB_ALIASES[cleaned] || cleaned;
    return VALID_TABS.includes(mapped) ? mapped : "general";
  }

  function stopHotkeyRecording() {
    if (!recordingHotkey) return;
    recordingHotkey = false;
    renderHotkeySection();
  }

  function setActiveTab(tabName, updateHash) {
    stopHotkeyRecording();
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

    dom.root.lang = isZh() ? "zh-CN" : "en";
    document.title = t("Lumen 偏好设置", "Lumen Settings");
    dom.sidebarHeading.textContent = t("偏好设置", "Preferences");

    document.querySelectorAll("[data-i18n-zh]").forEach((el) => {
      const zhVal = el.getAttribute("data-i18n-zh");
      const enVal = el.getAttribute("data-i18n-en");
      el.textContent = isZh() ? zhVal : enVal;
    });

    const ver = normalizedAppVersion();
    if (dom.sidebarVersion) {
      dom.sidebarVersion.textContent = "v" + ver;
    }
    if (dom.aboutMeta) {
      dom.aboutMeta.textContent = t(
        `版本 ${ver} · Windows 原生搜索启动器 · MIT 许可证`,
        `Version ${ver} · Native Windows Launcher · MIT License`
      );
    }

    if (dom.aboutColophonSuffix) {
      dom.aboutColophonSuffix.hidden = !isZh();
    }
    if (dom.aboutColophon) {
      dom.aboutColophon.setAttribute("aria-label", t("用爱和 Gemini 打造", "Built with love and Gemini"));
    }

    dom.aiApikeyInput.placeholder = t("留空则保留已保存的密钥", "Leave blank to keep saved key");
    dom.snippetTitleInput.placeholder = t("留空则取正文首行", "Optional; defaults to first line");
    dom.snippetContentInput.placeholder = t(
      "输入短语正文，点击上方变量按钮可插入动态占位符…",
      "Enter snippet body. Click variable chips above to insert placeholders…"
    );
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
    const shortcutText =
      (snapshot.hotkey_status && snapshot.hotkey_status.shortcut) ||
      formatHotkeyString(snapshot.hotkey_modifiers || MOD_ALT, snapshot.hotkey_vk || 0x20);

    dom.hotkeyKeycaps.textContent = "";
    if (recordingHotkey) {
      dom.hotkeyKeycaps.classList.add("is-recording");
      dom.hotkeyKeycaps.textContent = t("请按下组合键（Esc 取消）", "Press Shortcut (Esc Cancels)");
      dom.hotkeyRecordBtn.textContent = t("取消录制", "Cancel");
    } else {
      dom.hotkeyKeycaps.classList.remove("is-recording");
      const tokens = shortcutText.split("+").filter(Boolean);
      for (const tok of tokens) {
        const kbd = document.createElement("kbd");
        kbd.textContent = tok;
        dom.hotkeyKeycaps.appendChild(kbd);
      }
      dom.hotkeyRecordBtn.textContent = t("录制…", "Record…");
    }

    const conflict = snapshot.hotkey_status && snapshot.hotkey_status.conflict;
    if (conflict) {
      dom.hotkeyConflictBanner.hidden = false;
      dom.hotkeyConflictBanner.textContent = `${t("快捷键冲突：", "Shortcut conflict: ")}${conflict}`;
    } else {
      dom.hotkeyConflictBanner.hidden = true;
      dom.hotkeyConflictBanner.textContent = "";
    }

    if (dom.cheatGlobalHotkey) {
      dom.cheatGlobalHotkey.textContent = shortcutText;
    }
  }

  function formatTimestamp(rawTs) {
    if (!rawTs) return t("内置基准汇率", "Built-in baseline rates");
    const ms = rawTs > 1e12 ? rawTs : rawTs * 1000;
    try {
      return new Date(ms).toLocaleString(isZh() ? "zh-CN" : "en-US", {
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

    const activeTheme = String(snapshot.theme_mode || "system").toLowerCase();
    dom.themeSegmented.querySelectorAll(".seg-btn").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.theme === activeTheme);
    });

    dom.localeSelect.value = snapshot.locale || "";

    const activeFileAction = String(snapshot.default_file_action || "open").toLowerCase();
    dom.fileActionSegmented.querySelectorAll(".seg-btn").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.fileAction === activeFileAction);
    });

    dom.selectionEnabledToggle.checked = Boolean(snapshot.selection_enabled);
    dom.clipboardEnabledToggle.checked = Boolean(snapshot.clipboard_enabled);

    const limit = Math.max(20, Math.min(1000, Number(snapshot.clipboard_limit) || 200));
    if (document.activeElement !== dom.clipboardLimitRange && document.activeElement !== dom.clipboardLimitInput) {
      dom.clipboardLimitRange.value = String(limit);
      dom.clipboardLimitInput.value = String(limit);
    }

    const clipItems = Array.isArray(snapshot.clipboard_items) ? snapshot.clipboard_items : [];
    dom.clipboardCountLabel.textContent = t(
      `当前已记录 ${clipItems.length} 条`,
      `${clipItems.length} recorded entries`
    );
    dom.clipboardItemsSummary.textContent = t(
      `查看最近剪贴板记录 (${clipItems.length})`,
      `Inspect Recent Clipboard Entries (${clipItems.length})`
    );

    dom.clipboardClearBtn.hidden = confirmClearClipboard;
    dom.clipboardClearBtn.disabled = clipItems.length === 0;
    dom.clipboardClearConfirmBtn.hidden = !confirmClearClipboard;
    dom.clipboardClearCancelBtn.hidden = !confirmClearClipboard;

    dom.clipboardItemsList.textContent = "";
    if (clipItems.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = t("暂无剪贴板记录。", "No clipboard history yet.");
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
          thumb.alt = t("剪贴板图片预览", "Clipboard image thumbnail");
          row.appendChild(thumb);
        }

        const main = document.createElement("div");
        main.className = "list-item-main";
        const top = document.createElement("div");
        top.className = "list-item-top";

        if (isFiles) {
          const filesBadge = document.createElement("span");
          filesBadge.className = "badge";
          filesBadge.textContent = t("文件", "FILES");
          top.appendChild(filesBadge);
        } else if (hasImageThumb || kindLower === "image") {
          const imgBadge = document.createElement("span");
          imgBadge.className = "badge";
          imgBadge.textContent = t("图片", "IMAGE");
          top.appendChild(imgBadge);
        }

        const title = document.createElement("span");
        title.className = "list-item-title";
        if (isFiles) {
          const firstPath = paths[0] || String(item.file_path || "").trim();
          const firstName = firstPath ? firstPath.split(/[\\/]/).filter(Boolean).pop() || firstPath : "";
          if (paths.length > 1 && firstName) {
            title.textContent = t(
              `${firstName} 等 ${paths.length} 个文件`,
              `${firstName} (+${paths.length - 1} files)`
            );
          } else {
            title.textContent = item.preview || firstName || item.file_path || t("文件", "Files");
          }
        } else {
          title.textContent = item.preview || item.text || item.file_path || item.kind;
        }
        top.appendChild(title);
        if (item.pinned) {
          const pin = document.createElement("span");
          pin.className = "badge badge-accent";
          pin.textContent = t("已置顶", "Pinned");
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
        pinBtn.textContent = item.pinned ? t("取消置顶", "Unpin") : t("置顶", "Pin");
        pinBtn.addEventListener("click", () => {
          postToHost({
            type: "clipboard_action",
            action: item.pinned ? "unpin" : "pin",
            id: item.id,
          });
        });

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "btn btn-secondary btn-sm";
        delBtn.textContent = t("删除", "Delete");
        delBtn.addEventListener("click", () => {
          postToHost({ type: "clipboard_action", action: "delete", id: item.id });
        });

        actions.appendChild(pinBtn);
        actions.appendChild(delBtn);
        row.appendChild(actions);
        dom.clipboardItemsList.appendChild(row);
      }
    }

    dom.bookmarksEnabledToggle.checked = Boolean(snapshot.bookmarks_enabled);
    dom.currencyAutoToggle.checked = Boolean(snapshot.currency_auto_refresh);
    dom.currencyUpdatedLabel.textContent = t(
      `最近更新：${formatTimestamp(snapshot.currency_updated_at)}`,
      `Last updated: ${formatTimestamp(snapshot.currency_updated_at)}`
    );
  }

  function renderIndexStatusUI() {
    const idx = snapshot.index_status || { ready: true, indexing: false, total_items: 0, message: null };
    const dotClass = idx.indexing ? "is-indexing" : idx.ready ? "" : "is-pending";
    const summaryText = idx.indexing
      ? t("正在建立索引…", "Indexing in progress…")
      : idx.ready
        ? t("索引已就绪", "Index ready")
        : t("索引准备中", "Preparing index");

    dom.sidebarStatusDot.className = "status-dot " + dotClass;
    dom.indexStatusDot.className = "status-dot " + dotClass;
    dom.indexStatusSummary.textContent = summaryText;
    dom.indexTotalPill.textContent = t(`${idx.total_items || 0} 项`, `${idx.total_items || 0} items`);

    if (idx.message) {
      dom.indexStatusMsg.hidden = false;
      dom.indexStatusMsg.textContent = idx.message;
    } else {
      dom.indexStatusMsg.hidden = true;
      dom.indexStatusMsg.textContent = "";
    }

    dom.aboutIndexState.className = "badge " + (idx.indexing ? "badge-warn" : idx.ready ? "badge-ok" : "");
    dom.aboutIndexState.textContent = summaryText;
    dom.aboutIndexCount.textContent = String(idx.total_items || 0);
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
      removeBtn.textContent = t("移除", "Remove");
      removeBtn.addEventListener("click", () => {
        scopeDraft[groupKey] = scopeDraft[groupKey].filter((item) => item !== p);
        scopeDirty = true;
        renderIndexTab();
      });
      row.appendChild(pathSpan);
      row.appendChild(removeBtn);
      container.appendChild(row);
    }
  }

  function renderIndexTab() {
    renderIndexStatusUI();
    dom.scopeDocumentsToggle.checked = Boolean(scopeDraft.documents);
    dom.scopeEnableImagesToggle.checked = scopeDraft.enable_images !== false;
    dom.scopeImageOcrToggle.checked = Boolean(scopeDraft.image_ocr);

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
        ? t("系统 OCR 可用，暂未列出语言包。", "System OCR available; no languages reported.")
        : t("未检测到 Windows OCR 语言包（可在系统语言设置中添加）。", "No Windows OCR language packs detected (add in Windows Language settings).");
      dom.ocrLanguagesList.appendChild(fallback);
    }

    renderScopeFolderList(
      dom.scopeContentList,
      scopeDraft.content_roots,
      "content_roots",
      t("尚未选择内容索引目录。", "No content folders selected.")
    );
    renderScopeFolderList(
      dom.scopeAllowList,
      scopeDraft.allow,
      "allow",
      t("留空则索引用户主目录与系统默认可访问位置。", "Leave empty to scan default user locations.")
    );
    renderScopeFolderList(
      dom.scopeDenyList,
      scopeDraft.deny,
      "deny",
      t("尚未添加手动排除目录。", "No excluded folders added.")
    );

    if (Array.isArray(scopeDraft.roots) && scopeDraft.roots.length > 0) {
      dom.scopeRootsWrap.hidden = false;
      dom.scopeRootsList.textContent = "";
      for (const r of scopeDraft.roots) {
        const el = document.createElement("div");
        el.className = "mono-path";
        el.textContent = r;
        dom.scopeRootsList.appendChild(el);
      }
    } else {
      dom.scopeRootsWrap.hidden = true;
    }

    dom.scopeDirtyPill.hidden = !scopeDirty;
    dom.scopeRevertBtn.hidden = !scopeDirty;

    // External Volumes
    const vols = Array.isArray(snapshot.external_volumes) ? snapshot.external_volumes : [];
    dom.externalVolumesList.textContent = "";
    if (vols.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = t("未检测到可索引的外置卷或网络共享。", "No external or network volumes detected.");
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
        mountBadge.textContent = vol.available ? t("已挂载", "Mounted") : t("未挂载", "Offline");
        top.appendChild(mountBadge);

        const idxBadge = document.createElement("span");
        idxBadge.className = "badge " + (vol.indexed ? "badge-accent" : "");
        idxBadge.textContent = vol.indexed ? t("已索引", "Indexed") : t("未索引", "Not Indexed");
        top.appendChild(idxBadge);

        if (vol.needs_refresh) {
          const refBadge = document.createElement("span");
          refBadge.className = "badge badge-warn";
          refBadge.textContent = t("待刷新", "Needs Refresh");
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
        indexBtn.textContent = vol.indexed ? t("刷新索引", "Reindex") : t("建立索引", "Index");
        indexBtn.addEventListener("click", () => {
          postToHost({ type: "volume_action", action: "index", path: vol.path });
        });
        btns.appendChild(indexBtn);

        if (vol.indexed) {
          const forgetBtn = document.createElement("button");
          forgetBtn.type = "button";
          forgetBtn.className = "btn btn-danger btn-sm";
          forgetBtn.textContent = t("忘记", "Forget");
          forgetBtn.addEventListener("click", () => {
            postToHost({ type: "volume_action", action: "forget", path: vol.path });
          });
          btns.appendChild(forgetBtn);
        }

        row.appendChild(btns);
        dom.externalVolumesList.appendChild(row);
      }
    }

    // Read-only NTFS USN Journal & drive access diagnostics
    const mft = snapshot.mft_status || {};
    const mftVols = Array.isArray(mft.volumes) ? mft.volumes : [];
    dom.mftVolumesList.textContent = "";
    if (mftVols.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = t("未检测到固定 NTFS 驱动器。", "No fixed NTFS drives detected.");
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
        accessBadge.className = "badge " + (vol.mft_accessible ? "badge-ok" : "badge-warn");
        accessBadge.textContent = vol.mft_accessible
          ? t("变更日志可读", "Journal Readable")
          : t("常规目录监听 (无需管理员)", "Standard Watcher (No UAC)");
        top.appendChild(accessBadge);

        main.appendChild(top);
        const sub = document.createElement("div");
        sub.className = "mono-path";
        const detail = !vol.mft_accessible && vol.fallback_reason ? ` · ${vol.fallback_reason}` : "";
        sub.textContent = `${vol.root_path || ""}${detail}`;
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
      ? t("编辑提供商", "Edit Provider")
      : t("添加提供商", "Add Provider");
    dom.aiNameInput.value = prov ? prov.name || "" : "";
    dom.aiBaseurlInput.value = prov ? prov.base_url || "" : "";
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
    el.textContent = `${label} · ${ready ? t("已就绪", "Ready") : t("未安装", "Missing")}`;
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

    dom.gemmaSemanticToggle.checked = Boolean(snapshot.gemma_semantic_enabled);
    setGemmaAssetBadge(dom.gemmaAssetModel, Boolean(g.has_model), t("文本模型 309 MB", "Text Model 309 MB"));
    setGemmaAssetBadge(dom.gemmaAssetProjector, Boolean(g.has_projector), t("图像投影器 555 MB", "Image Projector 555 MB"));
    setGemmaAssetBadge(dom.gemmaAssetRuntime, Boolean(g.has_runtime), "llama-server.exe");

    dom.gemmaChunksCount.textContent = String(Number(g.semantic_chunks) || 0);
    dom.gemmaImagesCount.textContent = String(Number(g.image_vectors) || 0);
    dom.gemmaHomeDir.textContent = g.home_dir || "%LOCALAPPDATA%\\Lumen\\Gemma2";

    const gemmaMirror = String(snapshot.gemma_mirror || "huggingface").toLowerCase() === "hf_mirror"
      ? "hf_mirror"
      : "huggingface";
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
    const indexing = Boolean(g.indexing);
    const hasPct = typeof g.download_progress_pct === "number" && Number.isFinite(g.download_progress_pct);
    const pct = hasPct ? Math.max(0, Math.min(100, Math.round(g.download_progress_pct))) : null;
    const statusText = g.status_message || (
      downloading
        ? t("正在下载并校验 Gemma 2 模型文件…", "Downloading and verifying Gemma 2 assets…")
        : indexing
          ? t("正在生成本地语义与图像向量索引…", "Building local semantic and image vectors…")
          : ""
    );

    const showProgress = downloading || indexing || Boolean(statusText);
    dom.gemmaProgressWrap.hidden = !showProgress;
    if (showProgress) {
      dom.gemmaStatusMsg.textContent = statusText;
      dom.gemmaProgressBar.hidden = !(downloading || indexing);
      if (pct !== null) {
        dom.gemmaProgressBar.value = pct;
        dom.gemmaProgressPct.hidden = false;
        dom.gemmaProgressPct.textContent = `${pct}%`;
      } else {
        dom.gemmaProgressBar.removeAttribute("value");
        dom.gemmaProgressPct.hidden = true;
      }
    }

    dom.gemmaIndexBtn.disabled = downloading || indexing;
    dom.gemmaDownloadBtn.disabled = indexing;
    if (dom.gemmaImportBtn) {
      dom.gemmaImportBtn.disabled = downloading || indexing;
    }
    if (downloading) {
      dom.gemmaDownloadBtn.className = "btn btn-danger";
      dom.gemmaDownloadBtn.textContent = t("取消下载", "Cancel Download");
    } else {
      dom.gemmaDownloadBtn.className = (!g.has_model || !g.has_projector) ? "btn btn-primary" : "btn btn-secondary";
      dom.gemmaDownloadBtn.textContent = t("下载模型", "Download Models");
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
      empty.textContent = t("暂无已保存的 AI 提供商，请在下方添加。", "No AI providers configured yet. Add one below.");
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
          activeBadge.textContent = t("当前启用", "Active");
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
        keyBadge.textContent = p.has_api_key ? t("已存密钥", "Key Saved") : t("无密钥", "No Key");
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
          useBtn.textContent = t("启用", "Use");
          useBtn.addEventListener("click", () => {
            postToHost({
              type: "save_ai_provider",
              id: p.id,
              name: p.name,
              base_url: p.base_url,
              model: p.model,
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
        testBtn.textContent = t("测试", "Test");
        testBtn.addEventListener("click", () => {
          postToHost({ type: "test_ai_provider", id: p.id });
        });
        btns.appendChild(testBtn);

        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "btn btn-secondary btn-sm";
        editBtn.textContent = t("编辑", "Edit");
        editBtn.addEventListener("click", () => loadProviderIntoForm(p));
        btns.appendChild(editBtn);

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "btn btn-danger btn-sm";
        delBtn.textContent = t("删除", "Delete");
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
      empty.textContent = t("暂无目录别名。上方输入别名并选择文件夹即可添加。", "No folder aliases yet. Enter an alias and folder above.");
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
        remBtn.textContent = t("移除", "Remove");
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
      empty.textContent = t("暂无置顶快速切换目录。", "No Quick Switch pinned folders yet.");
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
          pin.textContent = t("已置顶", "Pinned");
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
        remBtn.textContent = t("移除", "Remove");
        remBtn.addEventListener("click", () => {
          postToHost({ type: "remove_quick_switch_pin", path: folder.path });
        });
        row.appendChild(remBtn);
        dom.quickSwitchList.appendChild(row);
      }
    }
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
      return t("[当前剪贴板内容]", "[Clipboard Text]");
    });
    dom.snippetLivePreview.hidden = false;
    dom.snippetLivePreview.textContent = `${t("变量预览：", "Preview: ")}${expanded}`;
  }

  function resetSnippetForm() {
    editingSnippetId = null;
    dom.snippetFormHeading.textContent = t("新建常用短语", "New Snippet");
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
      empty.textContent = t("暂无常用短语，请在上方创建。", "No saved snippets yet. Create one above.");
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
        pinPill.textContent = t("首页置顶", "Pinned");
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
      pinBtn.textContent = snip.pinned_to_home ? t("取消置顶", "Unpin") : t("置顶", "Pin");
      pinBtn.addEventListener("click", () => {
        postToHost({ type: "toggle_snippet_pin", id: snip.id });
      });

      const editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn btn-secondary btn-sm";
      editBtn.textContent = t("编辑", "Edit");
      editBtn.addEventListener("click", () => {
        editingSnippetId = snip.id;
        dom.snippetFormHeading.textContent = t("编辑常用短语", "Edit Snippet");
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
      delBtn.textContent = t("删除", "Delete");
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
      snapshot.scripts_folder || t("未选择脚本文件夹", "No scripts folder selected");

    const scripts = Array.isArray(snapshot.scripts) ? snapshot.scripts : [];
    dom.scriptsCountBadge.textContent = String(scripts.length);
    dom.scriptsList.textContent = "";

    if (scripts.length === 0) {
      const empty = document.createElement("div");
      empty.className = "empty-note";
      empty.textContent = t("未发现脚本。请在所选目录中放置带 @lumen.title 注释头的 .ps1 / .cmd / .bat 文件。", "No scripts found. Place .ps1 / .cmd / .bat scripts with @lumen.title headers in the selected folder.");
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
      case "indexed": return { text: t("已索引", "Indexed"), cls: "badge-ok" };
      case "not_indexed": return { text: t("尚未索引", "Not yet indexed"), cls: "" };
      case "stale": return { text: t("文件已变化，等待更新", "Stale, pending update"), cls: "badge-warn" };
      case "unverified": return { text: t("等待访问验证", "Awaiting verification"), cls: "badge-warn" };
      case "index_unavailable": return { text: t("索引不可用", "Index unavailable"), cls: "badge-err" };
      case "scope_unknown": return { text: t("已保存范围不可用", "Saved scope unknown"), cls: "badge-warn" };
      case "excluded": return { text: t("已被范围规则排除", "Excluded by scope"), cls: "" };
      case "outside_scope": return { text: t("不在索引范围内", "Outside scope"), cls: "" };
      case "missing": return { text: t("文件不存在", "Missing"), cls: "badge-err" };
      case "unreadable": return { text: t("无法访问文件", "Unreadable"), cls: "badge-err" };
      case "symlink": return { text: t("符号链接", "Symbolic link"), cls: "" };
      case "not_file": return { text: t("非常规文件", "Not a regular file"), cls: "" };
      case "cloud_ancestor": return { text: t("云端目录尚未下载", "Cloud folder online-only"), cls: "badge-warn" };
      case "cloud_name_only": return { text: t("云端占位 · 仅索引名称", "Cloud placeholder (name-only)"), cls: "badge-accent" };
      case "outside_content_scope": return { text: t("不在正文目录内", "Outside content scope"), cls: "" };
      case "text_disabled": return { text: t("正文索引已关闭", "Document text off"), cls: "" };
      case "unsupported": return { text: t("文件类型不支持", "Unsupported type"), cls: "" };
      case "pending_gemma": return { text: t("等待语义索引", "Pending semantic"), cls: "badge-warn" };
      case "gemma_limited": return { text: t("语义索引达上限", "Semantic limit reached"), cls: "badge-err" };
      case "gemma_skipped": return { text: t("语义索引已跳过", "Semantic skipped"), cls: "" };
      case "skipped": return { text: t("已跳过", "Skipped"), cls: "" };
      default: return { text: reason || "—", cls: "" };
    }
  }

  function renderUpdatesSection() {
    const ver = normalizedAppVersion();
    dom.updateCurrentVersion.textContent = "v" + ver;
    if (dom.autoCheckUpdatesToggle) {
      dom.autoCheckUpdatesToggle.checked = Boolean(snapshot.auto_check_updates);
    }
    if (dom.updateChannelSelect) {
      const ch = String(snapshot.update_channel || "stable").toLowerCase();
      dom.updateChannelSelect.value = ch === "prerelease" ? "prerelease" : "stable";
      dom.updateChannelSelect.setAttribute("aria-label", t("更新通道", "Update Channel"));
    }

    const upd = snapshot.update_status || {};
    const st = String(upd.state || "idle").toLowerCase();
    const latest = String(upd.latest_version || "").trim().replace(/^v/i, "");

    let badgeCls = "";
    let badgeText = t("尚未检查", "Not Checked");
    if (st === "checking") {
      badgeCls = "badge-warn";
      badgeText = t("正在检查…", "Checking…");
    } else if (st === "up_to_date") {
      badgeCls = "badge-ok";
      badgeText = t("已是最新", "Up to Date");
    } else if (st === "available") {
      badgeCls = "badge-accent";
      badgeText = latest
        ? `${t("发现新版本：", "Update Available: ")}v${latest}`
        : t("发现新版本", "Update Available");
    } else if (st === "downloading") {
      badgeCls = "badge-warn";
      badgeText = t("正在下载校验…", "Downloading…");
    } else if (st === "downloaded") {
      badgeCls = upd.sha256_verified ? "badge-ok" : "badge-warn";
      badgeText = upd.sha256_verified
        ? t("已通过 SHA-256 校验", "Verified SHA-256")
        : t("已下载待校验", "Downloaded");
    } else if (st === "error") {
      badgeCls = "badge-err";
      badgeText = t("更新错误", "Error");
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
    } else {
      dom.updateErrorBanner.hidden = true;
      dom.updateErrorBanner.textContent = "";
    }

    dom.updateCheckBtn.disabled = st === "checking" || st === "downloading";
    const canDownload = (st === "available" || (st === "error" && Boolean(upd.download_url))) && st !== "downloading";
    dom.updateDownloadBtn.hidden = !canDownload;
    dom.updateInstallBtn.hidden = !(upd.sha256_verified && upd.installer_path);
  }

  function renderAboutTab() {
    renderIndexStatusUI();
    renderUpdatesSection();
    dom.aboutDataDir.textContent = snapshot.data_dir || "";
    if (dom.aboutPortableBadge) {
      const isPortable = Boolean(snapshot.is_portable);
      dom.aboutPortableBadge.className = isPortable ? "badge badge-accent" : "badge";
      dom.aboutPortableBadge.textContent = isPortable
        ? t("便携模式", "Portable Mode")
        : t("标准安装", "Standard");
    }

    const diag = snapshot.file_diagnosis;
    if (!diag) {
      dom.diagnosisResultWell.hidden = true;
      return;
    }
    dom.diagnosisResultWell.hidden = false;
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

  function renderAll() {
    applyThemeAndLocale();
    renderGeneralTab();
    renderIndexTab();
    renderAiTab();
    renderQuicklinksTab();
    renderSnippetsTab();
    renderScriptsTab();
    renderAboutTab();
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
      case "settings_snapshot": {
        snapshot = Object.assign({}, snapshot, msg);
        if (!scopeDirty) {
          scopeDraft = cloneScope(snapshot.index_scope);
        }
        renderAll();
        break;
      }

      case "picked_folder": {
        const target = String(msg.target || "");
        const pickedPath = String(msg.path || "").trim();
        if (!pickedPath) return;

        if (target === "scope_allow") {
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
          if (!scopeDraft.content_roots.includes(pickedPath)) {
            scopeDraft.content_roots.push(pickedPath);
            scopeDirty = true;
            renderIndexTab();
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
        placeholderOpt.textContent = t(`选择已发现模型 (${models.length})…`, `Choose a model (${models.length})…`);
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
        dom.aiModelsStatus.textContent = t(
          `已获取 ${models.length} 个可用模型。`,
          `Discovered ${models.length} models.`
        );
        break;
      }

      case "toast":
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
      setActiveTab(window.location.hash, false);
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
      recordingHotkey = !recordingHotkey;
      renderHotkeySection();
      if (recordingHotkey) {
        dom.hotkeyKeycaps.focus();
      }
    });

    dom.hotkeyKeycaps.addEventListener("click", () => {
      recordingHotkey = true;
      renderHotkeySection();
      dom.hotkeyKeycaps.focus();
    });

    dom.hotkeyResetBtn.addEventListener("click", () => {
      stopHotkeyRecording();
      postToHost({ type: "set_hotkey", modifiers: MOD_ALT, vk: 0x20 });
    });

    window.addEventListener("blur", stopHotkeyRecording);
    document.addEventListener("visibilitychange", stopHotkeyRecording);

    document.addEventListener("keydown", (e) => {
      if (!recordingHotkey) return;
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
        stopHotkeyRecording();
        return;
      }

      let modifiers = 0;
      if (e.altKey) modifiers |= MOD_ALT;
      if (e.ctrlKey) modifiers |= MOD_CONTROL;
      if (e.shiftKey) modifiers |= MOD_SHIFT;
      if (e.metaKey) modifiers |= MOD_WIN;

      const vk = domEventToVk(e);
      if (!vk) {
        showToast(t("不支持此按键，请使用字母、数字、空格或功能键。", "Unsupported key. Use letters, digits, Space, or F-keys."), true);
        return;
      }
      const isFunctionKey = vk >= 0x70 && vk <= 0x87;
      if (modifiers === 0 && !isFunctionKey) {
        showToast(t("请至少搭配 Ctrl / Alt / Shift / Win 修饰键。", "Combine with Ctrl, Alt, Shift, or Win."), true);
        return;
      }

      recordingHotkey = false;
      renderHotkeySection();
      postToHost({ type: "set_hotkey", modifiers, vk });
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

    dom.selectionEnabledToggle.addEventListener("change", () => {
      postToHost({ type: "set_selection_enabled", enabled: dom.selectionEnabledToggle.checked });
    });

    dom.clipboardEnabledToggle.addEventListener("change", () => {
      commitClipboardLimit(dom.clipboardLimitInput.value);
    });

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
      postToHost({ type: "clipboard_action", action: "clear_all", id: null });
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
    dom.indexReindexBtn.addEventListener("click", () => {
      postToHost({ type: "trigger_reindex" });
    });

    dom.scopeDocumentsToggle.addEventListener("change", () => {
      scopeDraft.documents = dom.scopeDocumentsToggle.checked;
      scopeDirty = true;
      renderIndexTab();
    });

    dom.scopeEnableImagesToggle.addEventListener("change", () => {
      scopeDraft.enable_images = dom.scopeEnableImagesToggle.checked;
      scopeDirty = true;
      renderIndexTab();
    });

    dom.scopeImageOcrToggle.addEventListener("change", () => {
      scopeDraft.image_ocr = dom.scopeImageOcrToggle.checked;
      scopeDirty = true;
      renderIndexTab();
    });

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
      renderIndexTab();
    });

    dom.scopeApplyBtn.addEventListener("click", () => {
      scopeDirty = false;
      postToHost({ type: "apply_index_scope", scope: cloneScope(scopeDraft) });
    });

    // AI
    dom.gemmaSemanticToggle.addEventListener("change", () => {
      postToHost({ type: "set_gemma_semantic_enabled", enabled: dom.gemmaSemanticToggle.checked });
    });

    dom.gemmaIndexBtn.addEventListener("click", () => {
      postToHost({ type: "trigger_gemma_index" });
    });

    dom.gemmaDownloadBtn.addEventListener("click", () => {
      const downloading = Boolean(snapshot.gemma_status && snapshot.gemma_status.downloading);
      if (downloading) {
        postToHost({ type: "cancel_gemma_download" });
      } else {
        postToHost({ type: "download_gemma_assets", include_projector: true });
      }
    });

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
        const mirror = dom.gemmaMirrorSelect.value === "hf_mirror" ? "hf_mirror" : "huggingface";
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
        const mirror = dom.gemmaMirrorSelect && dom.gemmaMirrorSelect.value === "hf_mirror"
          ? "hf_mirror"
          : "huggingface";
        if (backend === "local_openai" && (!url || !model)) {
          showToast(
            t("请填写本地服务基址和向量模型名称。", "Enter both Local Base URL and Embedding Model."),
            true
          );
          return;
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
            t("请先填写本地服务基址和向量模型名称。", "Enter Local Base URL and Embedding Model first."),
            true
          );
          return;
        }
        if (dom.localOpenAiStatus) {
          dom.localOpenAiStatus.hidden = false;
          dom.localOpenAiStatus.textContent = t("正在测试本地向量连接…", "Testing local embedding connection…");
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
        showToast(t("请先填写 API 基址。", "Enter an API Base URL first."), true);
        return;
      }
      const apiKey = dom.aiApikeyInput.value.trim();
      dom.aiModelsStatus.hidden = false;
      dom.aiModelsStatus.textContent = t("正在获取模型列表…", "Fetching available models…");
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
        showToast(t("请填写提供商名称与 API 基址。", "Name and Base URL are required."), true);
        return;
      }
      postToHost({
        type: "save_ai_provider",
        id: editingProviderId,
        name,
        base_url: baseUrl,
        model,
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
        showToast(t("请填写别名与文件夹路径。", "Alias and folder path are required."), true);
        return;
      }
      postToHost({ type: "set_folder_alias", alias, path });
      dom.aliasNameInput.value = "";
      dom.aliasPathInput.value = "";
    });

    dom.qsPickPinBtn.addEventListener("click", () => {
      postToHost({ type: "pick_folder_for", target: "quick_switch" });
    });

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
        showToast(t("短语别名与正文不能为空。", "Alias and snippet content are required."), true);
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

    dom.aboutReindexBtn.addEventListener("click", () => {
      postToHost({ type: "trigger_reindex" });
    });

    dom.diagnosisPickBtn.addEventListener("click", () => {
      postToHost({ type: "pick_file_for_diagnosis" });
    });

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

  document.addEventListener("DOMContentLoaded", () => {
    wireEvents();
    setActiveTab(window.location.hash, false);
    renderAll();
    postToHost({ type: "request_settings_snapshot" });
  });
})();
