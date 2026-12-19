(() => {
  "use strict";

  const PREVIEW_ORIGIN = "https://lumen-local.invalid";

  const dom = {
    formatBadge: document.getElementById("ql-format-badge"),
    title: document.getElementById("ql-title"),
    matchBadge: document.getElementById("ql-match-badge"),
    pdfNav: document.getElementById("ql-pdf-nav"),
    pdfPrev: document.getElementById("ql-pdf-prev"),
    pdfIndicator: document.getElementById("ql-pdf-indicator"),
    pdfNext: document.getElementById("ql-pdf-next"),
    pdfZoomOut: document.getElementById("ql-pdf-zoom-out"),
    pdfZoomReset: document.getElementById("ql-pdf-zoom-reset"),
    pdfZoomIn: document.getElementById("ql-pdf-zoom-in"),
    openBtn: document.getElementById("ql-open-btn"),
    openLabel: document.getElementById("ql-open-label"),
    closeBtn: document.getElementById("ql-close-btn"),
    sheets: document.getElementById("ql-sheets"),
    loading: document.getElementById("ql-loading"),
    loadingText: document.getElementById("ql-loading-text"),
    loadingPath: document.getElementById("ql-loading-path"),
    frame: document.getElementById("ql-frame"),
    placeholder: document.getElementById("ql-placeholder"),
    placeholderBadge: document.getElementById("ql-placeholder-badge"),
    placeholderName: document.getElementById("ql-placeholder-name"),
    placeholderProvider: document.getElementById("ql-placeholder-provider"),
    placeholderPath: document.getElementById("ql-placeholder-path"),
    placeholderNote: document.getElementById("ql-placeholder-note"),
    hydrateBtn: document.getElementById("ql-hydrate-btn"),
    downloading: document.getElementById("ql-downloading"),
    downloadingProvider: document.getElementById("ql-downloading-provider"),
    downloadingName: document.getElementById("ql-downloading-name"),
    downloadProgress: document.getElementById("ql-download-progress"),
    downloadPct: document.getElementById("ql-download-pct"),
    downloadingPath: document.getElementById("ql-downloading-path"),
    cancelBtn: document.getElementById("ql-cancel-btn"),
    unavailable: document.getElementById("ql-unavailable"),
    unavailableTitle: document.getElementById("ql-unavailable-title"),
    unavailableReason: document.getElementById("ql-unavailable-reason"),
    unavailablePath: document.getElementById("ql-unavailable-path"),
    unavailableOpenBtn: document.getElementById("ql-unavailable-open-btn"),
  };

  const state = {
    preview: { type: "hidden" },
    locale: "zh-CN",
    darkMode: null,
    fromExplorer: false,
    currentPath: "",
    currentIframeUrl: "",
    pdfPage: 0,
    pdfTotal: 0,
    pdfZoom: 100,
    pdfContinuousReady: false,
  };

  function isZh() {
    if (window.LumenI18n) {
      return window.LumenI18n.resolveLocale(state.locale) === "zh-Hans";
    }
    return String(state.locale || "").toLowerCase().startsWith("zh");
  }

  function t(zh, en) {
    if (window.LumenI18n) {
      return window.LumenI18n.t(zh, en);
    }
    return isZh() ? zh : en;
  }

  function isAllowedPreviewUrl(url) {
    return (
      typeof url === "string" &&
      (url === PREVIEW_ORIGIN || url.startsWith(PREVIEW_ORIGIN + "/"))
    );
  }

  function postToHost(payload) {
    try {
      if (
        window.chrome &&
        window.chrome.webview &&
        typeof window.chrome.webview.postMessage === "function"
      ) {
        window.chrome.webview.postMessage(payload);
      }
    } catch (_) {
      // Ignore bridge post errors during teardown.
    }
  }

  function applyTheme(darkMode) {
    if (typeof darkMode !== "boolean") return;
    state.darkMode = darkMode;
    const root = document.documentElement;
    if (darkMode) {
      root.classList.add("dark");
      root.classList.remove("theme-light");
    } else {
      root.classList.remove("dark");
      root.classList.add("theme-light");
    }
  }

  function applyLocale(locale) {
    if (typeof locale === "string" && locale.trim()) {
      state.locale = locale.trim();
      if (window.LumenI18n) {
        window.LumenI18n.setLocale(state.locale, () => {
          render();
        });
      } else {
        document.documentElement.lang = isZh() ? "zh-CN" : "en";
      }
    }
  }

  function fileNameFromPath(path) {
    const clean = String(path || "");
    if (!clean) return "";
    const parts = clean.split(/[\\/]/);
    return parts[parts.length - 1] || clean;
  }

  function clearIframe() {
    if (state.currentIframeUrl) {
      state.currentIframeUrl = "";
      dom.frame.removeAttribute("src");
    }
    state.pdfPage = 0;
    state.pdfTotal = 0;
    state.pdfZoom = 100;
    state.pdfContinuousReady = false;
  }

  function currentPdfInfo() {
    const p = state.preview;
    if (!p || p.type !== "ready") return null;
    if (String(p.format || "").toLowerCase() !== "pdf") return null;
    const total = state.pdfTotal > 0 ? state.pdfTotal : Number(p.total_pages) || 0;
    if (total <= 0) return null;
    const rawCur = state.pdfPage > 0 ? state.pdfPage : Number(p.current_page);
    const current =
      Number.isFinite(rawCur) && rawCur >= 1
        ? Math.min(total, Math.floor(rawCur))
        : 1;
    return { current, total };
  }

  function syncPdfHeader() {
    const pdfInfo = currentPdfInfo();
    if (!pdfInfo) {
      dom.pdfNav.hidden = true;
      return;
    }
    dom.pdfNav.hidden = false;
    dom.pdfPrev.disabled = pdfInfo.current <= 1;
    dom.pdfNext.disabled = pdfInfo.current >= pdfInfo.total;
    dom.pdfPrev.title = t("上一页", "Previous page");
    dom.pdfNext.title = t("下一页", "Next page");
    dom.pdfIndicator.textContent = t(
      `第 ${pdfInfo.current} / ${pdfInfo.total} 页`,
      `Page ${pdfInfo.current} / ${pdfInfo.total}`
    );
    if (dom.pdfZoomReset) {
      dom.pdfZoomReset.textContent = `${state.pdfZoom}%`;
      dom.pdfZoomReset.title = t("重置缩放 (Ctrl+0)", "Reset zoom (Ctrl+0)");
    }
    if (dom.pdfZoomOut) {
      dom.pdfZoomOut.title = t("缩小 (Ctrl+-)", "Zoom out (Ctrl+-)");
      dom.pdfZoomOut.setAttribute("aria-label", t("缩小", "Zoom out"));
    }
    if (dom.pdfZoomIn) {
      dom.pdfZoomIn.title = t("放大 (Ctrl+=)", "Zoom in (Ctrl+=)");
      dom.pdfZoomIn.setAttribute("aria-label", t("放大", "Zoom in"));
    }
  }

  function navigatePdfPage(targetPage) {
    const info = currentPdfInfo();
    if (!info) return;
    const clamped = Math.max(1, Math.min(info.total, targetPage));
    if (state.pdfContinuousReady && dom.frame.contentWindow) {
      dom.frame.contentWindow.postMessage(
        { type: "lumen-pdf-scroll-to", page: clamped },
        "*"
      );
      return;
    }
    postToHost({ type: "preview_pdf_page", page: clamped });
  }

  function sendPdfZoom(action) {
    if (state.pdfContinuousReady && dom.frame.contentWindow) {
      dom.frame.contentWindow.postMessage({ type: "lumen-pdf-zoom", action }, "*");
    }
  }

  function openCurrentExternally() {
    if (!state.currentPath) return;
    postToHost({
      type: "run_context_action",
      action_id: "open",
      path: state.currentPath,
    });
  }

  function render() {
    const p = state.preview || { type: "hidden" };
    state.currentPath = typeof p.path === "string" ? p.path : "";

    dom.loading.hidden = true;
    dom.frame.hidden = true;
    dom.placeholder.hidden = true;
    dom.downloading.hidden = true;
    dom.unavailable.hidden = true;
    dom.formatBadge.hidden = true;
    dom.matchBadge.hidden = true;
    dom.pdfNav.hidden = true;
    dom.sheets.hidden = true;

    dom.openLabel.textContent = t("打开", "Open");
    dom.openBtn.title = t("打开 (Enter)", "Open (Enter)");
    dom.openBtn.hidden = !state.currentPath;
    dom.closeBtn.title = t("关闭 (Space / Esc)", "Close (Space / Esc)");
    dom.closeBtn.setAttribute("aria-label", t("关闭", "Close"));

    if (p.type === "ready") {
      dom.title.textContent =
        p.title || fileNameFromPath(p.path) || t("预览", "Preview");
      if (p.format) {
        dom.formatBadge.hidden = false;
        dom.formatBadge.textContent = String(p.format).toUpperCase();
      }
      if (typeof p.match_count === "number" && p.match_count > 0) {
        dom.matchBadge.hidden = false;
        dom.matchBadge.textContent = t(
          `${p.match_count} 处命中`,
          `${p.match_count} matches`
        );
      }

      const sheets = Array.isArray(p.sheet_names) ? p.sheet_names : [];
      if (sheets.length > 1) {
        dom.sheets.hidden = false;
        dom.sheets.textContent = "";
        sheets.forEach((name, idx) => {
          const tab = document.createElement("button");
          tab.type = "button";
          tab.className =
            "ql-sheet-tab" + (idx === p.active_sheet ? " is-active" : "");
          tab.setAttribute("role", "tab");
          tab.setAttribute(
            "aria-selected",
            idx === p.active_sheet ? "true" : "false"
          );
          tab.textContent = name;
          tab.addEventListener("click", () => {
            postToHost({ type: "preview_sheet_select", index: idx });
          });
          dom.sheets.appendChild(tab);
        });
      }

      syncPdfHeader();

      if (isAllowedPreviewUrl(p.url)) {
        dom.frame.hidden = false;
        if (state.currentIframeUrl !== p.url) {
          state.currentIframeUrl = p.url;
          state.pdfContinuousReady = false;
          state.pdfZoom = 100;
          state.pdfTotal = Number(p.total_pages) || 0;
          state.pdfPage = Number(p.current_page) || 0;
          syncPdfHeader();
          dom.frame.src = p.url;
        }
      } else {
        clearIframe();
        dom.unavailable.hidden = false;
        dom.unavailableTitle.textContent = t("无法加载预览", "Preview blocked");
        dom.unavailableReason.textContent = t(
          "预览来源未通过本地隔离校验。",
          "Preview origin failed local isolation check."
        );
        dom.unavailablePath.textContent = p.path || "";
        dom.unavailableOpenBtn.textContent = t(
          "使用默认应用打开",
          "Open Externally"
        );
        dom.unavailableOpenBtn.hidden = !state.currentPath;
      }
      return;
    }

    clearIframe();

    if (p.type === "placeholder") {
      dom.title.textContent =
        p.name || fileNameFromPath(p.path) || t("云端占位文件", "Cloud Placeholder");
      dom.placeholder.hidden = false;
      dom.placeholderBadge.textContent = t(
        "仅云端占位 · 零下载",
        "Cloud Only · Zero Download"
      );
      dom.placeholderName.textContent = p.name || fileNameFromPath(p.path);
      dom.placeholderProvider.textContent = p.provider || "OneDrive";
      dom.placeholderPath.textContent = p.path || "";
      dom.placeholderNote.textContent = t(
        "该文件当前仅保存在云端。点击下方按钮同步到本地后预览。",
        "This file is stored online-only. Download a local copy to preview it."
      );
      dom.hydrateBtn.textContent = t("同步并预览", "Download & Preview");
      return;
    }

    if (p.type === "downloading") {
      dom.title.textContent =
        p.name || fileNameFromPath(p.path) || t("正在下载云端副本", "Downloading Cloud Copy");
      dom.downloading.hidden = false;
      dom.downloadingProvider.textContent = p.provider || "OneDrive";
      dom.downloadingName.textContent = p.name || fileNameFromPath(p.path);
      dom.downloadingPath.textContent = p.path || "";
      if (typeof p.progress === "number" && Number.isFinite(p.progress)) {
        const clamped = Math.max(0, Math.min(100, Math.round(p.progress)));
        dom.downloadProgress.value = clamped;
        dom.downloadPct.textContent = `${clamped}%`;
      } else {
        dom.downloadProgress.removeAttribute("value");
        dom.downloadPct.textContent = t("同步中…", "Syncing…");
      }
      dom.cancelBtn.textContent = t("取消", "Cancel");
      return;
    }

    if (p.type === "unavailable") {
      dom.title.textContent =
        fileNameFromPath(p.path) || t("暂不支持预览", "Preview Unavailable");
      dom.unavailable.hidden = false;
      dom.unavailableTitle.textContent = t("无法预览此项目", "Cannot preview item");
      dom.unavailableReason.textContent = p.reason || "";
      dom.unavailablePath.textContent = p.path || "";
      dom.unavailableOpenBtn.textContent = t(
        "使用默认应用打开",
        "Open Externally"
      );
      dom.unavailableOpenBtn.hidden = !state.currentPath;
      return;
    }

    dom.title.textContent =
      fileNameFromPath(p.path) || t("预览", "Preview");
    dom.loading.hidden = false;
    dom.loadingText.textContent = t("正在准备本地预览…", "Preparing local preview…");
    dom.loadingPath.textContent = p.path || "";
  }

  dom.pdfPrev.addEventListener("click", () => {
    const info = currentPdfInfo();
    if (info && info.current > 1) {
      navigatePdfPage(info.current - 1);
    }
  });

  dom.pdfNext.addEventListener("click", () => {
    const info = currentPdfInfo();
    if (info && info.current < info.total) {
      navigatePdfPage(info.current + 1);
    }
  });

  if (dom.pdfZoomOut) {
    dom.pdfZoomOut.addEventListener("click", () => sendPdfZoom("out"));
  }
  if (dom.pdfZoomReset) {
    dom.pdfZoomReset.addEventListener("click", () => sendPdfZoom("reset"));
  }
  if (dom.pdfZoomIn) {
    dom.pdfZoomIn.addEventListener("click", () => sendPdfZoom("in"));
  }

  dom.openBtn.addEventListener("click", openCurrentExternally);
  dom.unavailableOpenBtn.addEventListener("click", openCurrentExternally);

  dom.closeBtn.addEventListener("click", () => {
    postToHost({ type: "close_floating_preview" });
  });

  dom.hydrateBtn.addEventListener("click", () => {
    if (state.currentPath) {
      postToHost({
        type: "hydrate_and_preview",
        path: state.currentPath,
        floating: true,
      });
    }
  });

  dom.cancelBtn.addEventListener("click", () => {
    postToHost({ type: "cancel_preview_hydration" });
  });

  window.addEventListener("keydown", (e) => {
    if (e.isComposing || e.key === "Process" || e.keyCode === 229 || e.which === 229) return;
    const tag = e.target && e.target.tagName ? e.target.tagName.toUpperCase() : "";
    const inEditable = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";

    if (e.key === "Escape") {
      e.preventDefault();
      postToHost({ type: "close_floating_preview" });
      return;
    }

    if ((e.code === "Space" || e.key === " ") && !inEditable) {
      e.preventDefault();
      postToHost({ type: "close_floating_preview" });
      return;
    }

    if (e.key === "Enter" && !inEditable) {
      const activeBtn = e.target && typeof e.target.closest === "function"
        ? e.target.closest("button")
        : null;
      if (
        !activeBtn ||
        activeBtn === dom.openBtn ||
        activeBtn === dom.unavailableOpenBtn
      ) {
        if (state.currentPath) {
          e.preventDefault();
          openCurrentExternally();
        }
      }
      return;
    }

    if (
      !inEditable &&
      (e.ctrlKey || e.metaKey) &&
      currentPdfInfo()
    ) {
      if (e.key === "=" || e.key === "+") {
        e.preventDefault();
        sendPdfZoom("in");
        return;
      }
      if (e.key === "-") {
        e.preventDefault();
        sendPdfZoom("out");
        return;
      }
      if (e.key === "0") {
        e.preventDefault();
        sendPdfZoom("reset");
        return;
      }
    }

    if (
      !inEditable &&
      (e.key === "ArrowUp" || e.key === "ArrowDown")
    ) {
      e.preventDefault();
      postToHost({
        type: "navigate_floating_preview",
        delta: e.key === "ArrowUp" ? -1 : 1,
      });
      return;
    }

    if (
      !inEditable &&
      (e.key === "ArrowLeft" || e.key === "PageUp")
    ) {
      const info = currentPdfInfo();
      if (info && info.current > 1) {
        e.preventDefault();
        navigatePdfPage(info.current - 1);
      }
      return;
    }

    if (
      !inEditable &&
      (e.key === "ArrowRight" || e.key === "PageDown")
    ) {
      const info = currentPdfInfo();
      if (info && info.current < info.total) {
        e.preventDefault();
        navigatePdfPage(info.current + 1);
      }
    }
  });

  window.addEventListener("message", (event) => {
    if (!dom.frame || event.source !== dom.frame.contentWindow) return;
    const msg = event.data;
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "lumen-pdf-state") {
      state.pdfContinuousReady = true;
      if (typeof msg.page === "number" && Number.isFinite(msg.page)) {
        state.pdfPage = Math.max(1, Math.floor(msg.page));
      }
      if (typeof msg.total === "number" && Number.isFinite(msg.total)) {
        state.pdfTotal = Math.max(1, Math.floor(msg.total));
      }
      if (typeof msg.zoom === "number" && Number.isFinite(msg.zoom)) {
        state.pdfZoom = Math.max(60, Math.min(250, Math.round(msg.zoom)));
      }
      syncPdfHeader();
    } else if (msg.type === "lumen-preview-key") {
      if (msg.key === "Escape" || msg.code === "Space" || msg.key === " ") {
        postToHost({ type: "close_floating_preview" });
      } else if (msg.key === "ArrowUp" || msg.key === "ArrowDown") {
        postToHost({
          type: "navigate_floating_preview",
          delta: msg.key === "ArrowUp" ? -1 : 1,
        });
      }
    }
  });

  function handleHostMessage(rawData) {
    let msg = rawData;
    if (typeof rawData === "string") {
      try {
        msg = JSON.parse(rawData);
      } catch (_) {
        return;
      }
    }
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "floating_preview_update") {
      if (typeof msg.dark_mode === "boolean") {
        applyTheme(msg.dark_mode);
      }
      if (typeof msg.locale === "string") {
        applyLocale(msg.locale);
      }
      if (typeof msg.from_explorer === "boolean") {
        state.fromExplorer = msg.from_explorer;
      }
      if (msg.state && typeof msg.state === "object") {
        state.preview = msg.state;
      }
      render();
    }
  }

  if (
    window.chrome &&
    window.chrome.webview &&
    typeof window.chrome.webview.addEventListener === "function"
  ) {
    window.chrome.webview.addEventListener("message", (event) => {
      handleHostMessage(event.data);
    });
  }

  render();
  postToHost({ type: "floating_preview_ready" });
})();
