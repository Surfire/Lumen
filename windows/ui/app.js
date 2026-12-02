(() => {
  "use strict";

  const PREVIEW_ORIGIN = "https://lumen-local.invalid";
  const INITIAL_RENDER_LIMIT = 80;
  const RENDER_CHUNK_SIZE = 80;

  const dom = {
    root: document.documentElement,
    quickSwitchBanner: document.getElementById("quick-switch-banner"),
    quickSwitchTitle: document.getElementById("quick-switch-title"),
    quickSwitchKind: document.getElementById("quick-switch-kind"),
    quickSwitchPills: document.getElementById("quick-switch-pills"),
    quickSwitchDismiss: document.getElementById("quick-switch-dismiss"),
    scopeChips: document.getElementById("scope-chips"),
    searchInput: document.getElementById("search-input"),
    hotkeyConflictBadge: document.getElementById("hotkey-conflict-badge"),
    hotkeyConflictText: document.getElementById("hotkey-conflict-text"),
    clearQueryBtn: document.getElementById("clear-query-btn"),
    headerPreviewBtn: document.getElementById("header-preview-btn"),
    headerPreviewLabel: document.getElementById("header-preview-label"),
    headerActionsBtn: document.getElementById("header-actions-btn"),
    headerActionsLabel: document.getElementById("header-actions-label"),
    resultsPane: document.getElementById("results-pane"),
    resultsList: document.getElementById("results-list"),
    emptyState: document.getElementById("empty-state"),
    emptyStateTitle: document.getElementById("empty-state-title"),
    emptyStateHint: document.getElementById("empty-state-hint"),
    previewPane: document.getElementById("preview-pane"),
    previewFormatBadge: document.getElementById("preview-format-badge"),
    previewTitle: document.getElementById("preview-title"),
    previewMatchBadge: document.getElementById("preview-match-badge"),
    previewPopoutBtn: document.getElementById("preview-popout-btn"),
    previewPopoutLabel: document.getElementById("preview-popout-label"),
    previewCloseBtn: document.getElementById("preview-close-btn"),
    previewSheets: document.getElementById("preview-sheets"),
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
  };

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
    locale: navigator.language || "zh-CN",
    indexStatus: { ready: true, indexing: false, total_items: 0, message: null },
    inlinePreview: { type: "hidden" },
    contextMenuOpen: false,
    contextItems: [],
    contextSelectedIndex: 0,
    localQuickSwitchIndex: 0,
  };

  let isComposing = false;
  let lastSentQuery = "";
  const pendingQueries = [];
  let toastTimer = null;
  let currentIframeUrl = "";
  let renderedRowLimit = INITIAL_RENDER_LIMIT;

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
    return /^zh/i.test(state.locale || "zh-CN");
  }

  function t(zhText, enText) {
    return isZh() ? zhText : enText;
  }

  function isImeActive(e) {
    return isComposing || Boolean(e && (e.isComposing || e.keyCode === 229 || e.which === 229));
  }

  function isContextMenuOpen() {
    return state.contextMenuOpen || (state.overlay && state.overlay.type === "context_menu");
  }

  function isInlinePreviewOpen() {
    return Boolean(state.overlay && state.overlay.type === "inline_preview");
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

  function isAllowedPreviewUrl(url) {
    return typeof url === "string" && (url === PREVIEW_ORIGIN || url.startsWith(PREVIEW_ORIGIN + "/"));
  }

  function applyTheme() {
    if (state.darkMode === true) {
      dom.root.classList.add("dark");
      dom.root.classList.remove("theme-light");
    } else if (state.darkMode === false) {
      dom.root.classList.remove("dark");
      dom.root.classList.add("theme-light");
    } else {
      dom.root.classList.remove("dark", "theme-light");
    }
    dom.root.lang = isZh() ? "zh-CN" : "en";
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

    if (kind === "system_action" || sym.includes("gear") || sym.includes("lock")) {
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
    dom.quickSwitchTitle.textContent = t(
      `文件弹窗快速切换 · ${banner.app_name}`,
      `Quick Switch · ${banner.app_name}`
    );
    dom.quickSwitchKind.textContent = kindLabel;

    dom.quickSwitchPills.textContent = "";
    const folders = state.quickSwitchFolders.slice(0, 6);
    for (const folder of folders) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "qs-pill" + (folder.pinned ? " qs-pill--pinned" : "");
      btn.title = folder.path;
      btn.textContent = (folder.pinned ? "★ " : "") + folder.name;
      btn.addEventListener("click", () => {
        postToHost({ type: "quick_switch_select", path: folder.path, is_dir: true });
      });
      dom.quickSwitchPills.appendChild(btn);
    }

    const dismissLabel = t("关闭快速切换", "Dismiss Quick Switch");
    dom.quickSwitchDismiss.title = dismissLabel;
    dom.quickSwitchDismiss.setAttribute("aria-label", dismissLabel);
  }

  function renderScopeChips() {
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
          postToHost({
            type: "query_changed",
            query: dom.searchInput.value,
            scope_stack: nextStack,
            mode: null,
          });
        }
        dom.searchInput.focus();
      });

      dom.scopeChips.appendChild(btn);
    });

    dom.scopeChips.scrollLeft = dom.scopeChips.scrollWidth;
  }

  function renderHeaderControls() {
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
      : t("搜索文件、应用、命令或计算式…", "Search files, apps, commands, or math…");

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
  }

  function createResultRowNode(row, index, selected, isQuickSwitchSynth) {
    const el = document.createElement("div");
    el.className = "result-row" +
      (row.has_preview && row.snippet ? " is-preview-row" : "") +
      (selected ? " is-selected" : "");
    el.setAttribute("role", "option");
    el.setAttribute("aria-selected", selected ? "true" : "false");
    el.dataset.index = String(index);

    const iconWrap = document.createElement("div");
    iconWrap.className = "row-icon";
    const iconUri = sanitizeIconUri(row.icon_data_uri);
    if (iconUri) {
      const img = document.createElement("img");
      img.className = "row-icon-img";
      img.src = iconUri;
      img.alt = "";
      iconWrap.appendChild(img);
    } else {
      iconWrap.appendChild(createGlyphForRow(row));
    }
    el.appendChild(iconWrap);

    const content = document.createElement("div");
    content.className = "row-content";

    const top = document.createElement("div");
    top.className = "row-top";
    const titleEl = document.createElement("div");
    titleEl.className = "row-title";
    renderHighlightedText(titleEl, row.title, row.highlight_ranges);
    top.appendChild(titleEl);
    content.appendChild(top);

    if (row.subtitle) {
      const subEl = document.createElement("div");
      subEl.className = "row-subtitle";
      subEl.textContent = row.subtitle;
      subEl.title = row.path || row.subtitle;
      content.appendChild(subEl);
    }

    if (row.has_preview && row.snippet) {
      const snipEl = document.createElement("div");
      snipEl.className = "row-snippet";
      snipEl.textContent = row.snippet;
      content.appendChild(snipEl);
    }

    el.appendChild(content);

    const badges = document.createElement("div");
    badges.className = "row-badges";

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
      catBadge.className = "row-badge";
      catBadge.textContent = row.category_badge;
      badges.appendChild(catBadge);
    }

    if (!isQuickSwitchSynth && (row.kind === "file" || row.has_preview) && row.path) {
      const popBtn = document.createElement("button");
      popBtn.type = "button";
      popBtn.className = "row-popout-btn";
      popBtn.title = t("独立预览 (Space / F4)", "Floating Preview (Space / F4)");
      popBtn.setAttribute("aria-label", popBtn.title);
      popBtn.appendChild(createPopoutSvg());
      popBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const delta = index - state.selectedIndex;
        if (delta !== 0) {
          state.selectedIndex = index;
          postToHost({ type: "move_selection", delta });
        }
        postToHost({ type: "open_floating_preview" });
      });
      badges.appendChild(popBtn);
    }

    if (badges.childNodes.length > 0) {
      el.appendChild(badges);
    }

    el.addEventListener("click", () => {
      if (isQuickSwitchSynth) {
        state.localQuickSwitchIndex = index;
        postToHost({ type: "quick_switch_select", path: row.path, is_dir: true });
        return;
      }
      const delta = index - state.selectedIndex;
      if (delta !== 0) {
        state.selectedIndex = index;
        postToHost({ type: "move_selection", delta });
        renderResults();
        renderHeaderControls();
      }
      dom.resultsList.focus({ preventScroll: true });
    });

    el.addEventListener("dblclick", () => {
      if (isQuickSwitchSynth) {
        postToHost({ type: "quick_switch_select", path: row.path, is_dir: true });
        return;
      }
      postToHost({ type: "activate", index, alternate: false });
    });

    return el;
  }

  function scrollSelectedRowIntoView() {
    const selectedEl = dom.resultsList.querySelector(".result-row.is-selected");
    if (selectedEl && typeof selectedEl.scrollIntoView === "function") {
      selectedEl.scrollIntoView({ block: "nearest" });
    }
  }

  function renderResults() {
    dom.resultsPane.classList.toggle("is-split", isInlinePreviewOpen());
    dom.resultsList.textContent = "";

    const localQuickSwitch = isLocalQuickSwitchMode();
    if (localQuickSwitch) {
      dom.emptyState.hidden = true;
      const maxIndex = state.quickSwitchFolders.length - 1;
      if (state.localQuickSwitchIndex > maxIndex) state.localQuickSwitchIndex = 0;

      state.quickSwitchFolders.slice(0, INITIAL_RENDER_LIMIT).forEach((folder, idx) => {
        const synthRow = {
          id: `qs:${folder.path}`,
          title: folder.name,
          subtitle: folder.path,
          path: folder.path,
          kind: "quick_switch_folder",
          availability: "local",
          category_badge: folder.pinned ? t("置顶目录", "Pinned") : t("当前窗口", "Explorer"),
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
      const hasQuery = dom.searchInput.value.trim().length > 0 || state.scopeStack.length > 0;
      if (hasQuery) {
        dom.emptyState.hidden = false;
        dom.emptyStateTitle.textContent = t("未找到匹配结果", "No matching results");
        dom.emptyStateHint.textContent = t(
          "可尝试 ext:pdf、kind:folder、@别名，或缩短关键词。",
          "Try ext:pdf, kind:folder, @alias, or a shorter query."
        );
      } else {
        dom.emptyState.hidden = true;
      }
      return;
    }

    dom.emptyState.hidden = true;

    const total = state.results.length;
    if (state.selectedIndex >= renderedRowLimit) {
      renderedRowLimit = Math.min(total, state.selectedIndex + RENDER_CHUNK_SIZE);
    }
    const end = Math.min(total, renderedRowLimit);

    for (let i = 0; i < end; i++) {
      const row = state.results[i];
      dom.resultsList.appendChild(
        createResultRowNode(row, i, i === state.selectedIndex, false)
      );
    }

    scrollSelectedRowIntoView();
  }

  function renderInlinePreview() {
    const open = isInlinePreviewOpen();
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
    dom.previewPopoutBtn.title = t("独立窗口预览 (Space / F4)", "Open Floating Preview (Space / F4)");
    dom.previewCloseBtn.title = t("关闭内嵌预览 (Esc)", "Close Inline Preview (Esc)");

    dom.previewLoading.hidden = true;
    dom.previewFrame.hidden = true;
    dom.previewPlaceholder.hidden = true;
    dom.previewUnavailable.hidden = true;
    dom.previewSheets.hidden = true;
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

      if (isAllowedPreviewUrl(pState.url)) {
        dom.previewFrame.hidden = false;
        if (currentIframeUrl !== pState.url) {
          currentIframeUrl = pState.url;
          dom.previewFrame.src = pState.url;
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
      dom.previewFrame.removeAttribute("src");
    }

    if (pState.type === "placeholder") {
      dom.previewTitle.textContent = pState.name || t("云端占位文件", "Cloud Placeholder");
      dom.previewPlaceholder.hidden = false;
      dom.previewPlaceholderBadge.textContent = t("仅云端占位 · 零下载", "Cloud Only · Zero Download");
      dom.previewPlaceholderName.textContent = pState.name || "";
      dom.previewPlaceholderProvider.textContent = pState.provider || "Cloud Drive";
      dom.previewPlaceholderPath.textContent = pState.path || "";
      dom.previewPlaceholderNote.textContent = t(
        "该文件当前仅保存在云端。Lumen 不会自动触发下载，避免占用本地空间或流量。",
        "This file is stored online-only. Lumen will not hydrate or download it automatically."
      );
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

  function renderFooter() {
    const idxStatus = state.indexStatus || {};
    dom.statusDot.classList.remove("is-indexing", "is-pending");

    if (idxStatus.indexing) {
      dom.statusDot.classList.add("is-indexing");
      const countPart = idxStatus.total_items > 0 ? ` · ${idxStatus.total_items}` : "";
      dom.statusText.textContent = idxStatus.message || t(`索引中${countPart}`, `Indexing${countPart}`);
    } else if (idxStatus.ready) {
      const countText = idxStatus.total_items > 0
        ? t(`已就绪 · ${idxStatus.total_items} 项`, `Ready · ${idxStatus.total_items} items`)
        : t("已就绪", "Ready");
      dom.statusText.textContent = idxStatus.message || countText;
    } else {
      dom.statusDot.classList.add("is-pending");
      dom.statusText.textContent = idxStatus.message || t("准备索引…", "Preparing index…");
    }

    const pairs = isZh()
      ? [
          ["↑↓", "选择"],
          ["↵", "默认打开/定位"],
          ["Tab", "进目录"],
          ["Ctrl+Y", "内嵌预览"],
          ["空格", "独立预览"],
          ["Ctrl+K", "动作"],
        ]
      : [
          ["↑↓", "Select"],
          ["↵", "Open/Reveal"],
          ["Tab", "Scope"],
          ["Ctrl+Y", "Inline"],
          ["Space", "Pop-out"],
          ["Ctrl+K", "Actions"],
        ];

    dom.footerLegend.textContent = "";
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

  function syncQueryFromHost(hostQuery) {
    const q = String(hostQuery || "");
    const echoIdx = pendingQueries.indexOf(q);
    if (echoIdx !== -1) {
      pendingQueries.splice(0, echoIdx + 1);
      if (pendingQueries.length > 0) {
        return;
      }
    } else {
      pendingQueries.length = 0;
    }

    if (!isComposing && dom.searchInput.value !== q) {
      dom.searchInput.value = q;
      lastSentQuery = q;
    }
  }

  function renderAll() {
    applyTheme();
    renderQuickSwitchBanner();
    renderScopeChips();
    renderHeaderControls();
    renderResults();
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
        const prevQuery = state.query;
        state.query = String(msg.query || "");
        state.scopeStack = Array.isArray(msg.scope_stack) ? msg.scope_stack : [];
        state.results = Array.isArray(msg.results) ? msg.results : [];
        if (state.query !== prevQuery || state.results.length <= INITIAL_RENDER_LIMIT) {
          renderedRowLimit = INITIAL_RENDER_LIMIT;
        }
        state.selectedIndex = typeof msg.selected_index === "number" ? msg.selected_index : 0;
        state.panelMode = msg.panel_mode || "search";
        state.overlay = msg.overlay || { type: "none" };
        state.fileDialogBanner = msg.file_dialog_banner || null;
        state.quickSwitchFolders = Array.isArray(msg.quick_switch_folders) ? msg.quick_switch_folders : [];
        state.hotkeyStatus = msg.hotkey_status || state.hotkeyStatus;
        state.defaultFileAction = msg.default_file_action || "open";
        state.darkMode = typeof msg.dark_mode === "boolean" ? msg.dark_mode : null;
        state.locale = msg.locale || state.locale;
        state.indexStatus = msg.index_status || state.indexStatus;
        if (state.overlay.type !== "context_menu") {
          state.contextMenuOpen = false;
        }
        if (state.overlay.type !== "inline_preview") {
          state.inlinePreview = { type: "hidden" };
        }
        syncQueryFromHost(state.query);
        renderAll();
        break;
      }

      case "inline_preview_update":
        state.inlinePreview = msg.state || { type: "hidden" };
        renderInlinePreview();
        break;

      case "context_menu_update":
        state.contextMenuOpen = Boolean(msg.open);
        state.contextItems = Array.isArray(msg.items) ? msg.items : [];
        state.contextSelectedIndex = 0;
        renderHeaderControls();
        renderContextMenu();
        break;

      case "toast":
        showToast(msg.message, msg.is_error);
        break;

      default:
        break;
    }
  }

  function emitQueryChanged() {
    const query = dom.searchInput.value;
    if (query === lastSentQuery) {
      renderHeaderControls();
      return;
    }
    lastSentQuery = query;
    pendingQueries.push(query);
    if (pendingQueries.length > 32) {
      pendingQueries.shift();
    }
    renderHeaderControls();
    postToHost({
      type: "query_changed",
      query,
      scope_stack: state.scopeStack,
      mode: null,
    });
  }

  function handleEscape() {
    if (isContextMenuOpen()) {
      postToHost({ type: "toggle_context_menu" });
      return;
    }
    if (isInlinePreviewOpen()) {
      postToHost({ type: "toggle_inline_preview" });
      return;
    }
    if (state.scopeStack.length > 0) {
      postToHost({ type: "pop_folder_scope" });
      return;
    }
    postToHost({ type: "close_panel" });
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
    if (isImeActive(e)) {
      isComposing = true;
      return;
    }
    emitQueryChanged();
  });

  // Header & preview button wiring
  dom.quickSwitchDismiss.addEventListener("click", () => {
    postToHost({ type: "quick_switch_dismiss" });
    dom.searchInput.focus();
  });

  dom.clearQueryBtn.addEventListener("click", () => {
    dom.searchInput.value = "";
    emitQueryChanged();
    dom.searchInput.focus();
  });

  dom.headerPreviewBtn.addEventListener("click", () => {
    postToHost({ type: "toggle_inline_preview" });
  });

  dom.headerActionsBtn.addEventListener("click", () => {
    postToHost({ type: "toggle_context_menu" });
  });

  dom.previewPopoutBtn.addEventListener("click", () => {
    postToHost({ type: "open_floating_preview" });
  });

  dom.previewCloseBtn.addEventListener("click", () => {
    postToHost({ type: "toggle_inline_preview" });
  });

  dom.resultsPane.addEventListener("scroll", () => {
    if (renderedRowLimit >= state.results.length) return;
    const { scrollTop, clientHeight, scrollHeight } = dom.resultsPane;
    if (scrollTop + clientHeight >= scrollHeight - 160) {
      renderedRowLimit = Math.min(state.results.length, renderedRowLimit + RENDER_CHUNK_SIZE);
      renderResults();
    }
  });

  // Global keyboard shortcuts (strictly guarded against IME composition)
  document.addEventListener("keydown", (e) => {
    if (isImeActive(e)) {
      return;
    }

    const key = e.key;
    const lower = key.toLowerCase();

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
      if (key === "Escape" || (e.ctrlKey && lower === "k") || (e.altKey && key === "Enter")) {
        e.preventDefault();
        postToHost({ type: "toggle_context_menu" });
        return;
      }
      return;
    }

    // Focus search input cleanly on Ctrl+L
    if (e.ctrlKey && !e.altKey && !e.metaKey && lower === "l") {
      e.preventDefault();
      dom.searchInput.focus();
      dom.searchInput.select();
      return;
    }

    // Toggle inline preview (Ctrl+Y)
    if (e.ctrlKey && !e.altKey && !e.metaKey && lower === "y") {
      e.preventDefault();
      postToHost({ type: "toggle_inline_preview" });
      return;
    }

    // Toggle context menu (Ctrl+K or Alt+Enter)
    if ((e.ctrlKey && !e.altKey && !e.metaKey && lower === "k") || (e.altKey && key === "Enter")) {
      e.preventDefault();
      postToHost({ type: "toggle_context_menu" });
      return;
    }

    // Open floating preview: Space when not editing search input, or F4 / Ctrl+Shift+Space anytime
    const isSpaceKey = e.code === "Space" || key === " ";
    const inputFocused = document.activeElement === dom.searchInput;
    if (
      key === "F4" ||
      (e.ctrlKey && e.shiftKey && isSpaceKey) ||
      (!inputFocused && isSpaceKey && !e.ctrlKey && !e.altKey && !e.metaKey)
    ) {
      e.preventDefault();
      postToHost({ type: "open_floating_preview" });
      return;
    }

    // Local Quick Switch fallback navigation when query empty and host returned banner folders
    if (isLocalQuickSwitchMode()) {
      if (key === "ArrowDown") {
        e.preventDefault();
        state.localQuickSwitchIndex =
          (state.localQuickSwitchIndex + 1) % state.quickSwitchFolders.length;
        renderResults();
        return;
      }
      if (key === "ArrowUp") {
        e.preventDefault();
        state.localQuickSwitchIndex =
          (state.localQuickSwitchIndex - 1 + state.quickSwitchFolders.length) %
          state.quickSwitchFolders.length;
        renderResults();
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

    // Selection navigation (ArrowUp / ArrowDown)
    if (key === "ArrowDown") {
      e.preventDefault();
      postToHost({ type: "move_selection", delta: 1 });
      return;
    }
    if (key === "ArrowUp") {
      e.preventDefault();
      postToHost({ type: "move_selection", delta: -1 });
      return;
    }

    // Activate selected row (Enter / Ctrl+Enter)
    if (key === "Enter" && !e.altKey && !e.metaKey) {
      e.preventDefault();
      if (state.results.length > 0) {
        postToHost({
          type: "activate",
          index: state.selectedIndex,
          alternate: Boolean(e.ctrlKey),
        });
      }
      return;
    }

    // Scope into folder (Tab)
    if (key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      const selected = state.results[state.selectedIndex];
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
      !inputFocused &&
      !isSpaceKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.metaKey &&
      key.length === 1
    ) {
      dom.searchInput.focus();
    }
  });

  window.addEventListener("blur", () => {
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
  postToHost({ type: "ready" });
})();
