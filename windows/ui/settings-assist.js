(() => {
  "use strict";

  const TAB_LABELS = Object.freeze({
    general: { zh: "通用", en: "General" },
    index: { zh: "索引", en: "Index" },
    ai: { zh: "AI 与模型", en: "AI & Models" },
    quicklinks: { zh: "快捷链接", en: "Quicklinks" },
    snippets: { zh: "常用短语", en: "Snippets" },
    scripts: { zh: "脚本与指令", en: "Scripts" },
    about: { zh: "状态与关于", en: "Status & About" },
  });

  function scoreEntry(item, tokens) {
    const titleZh = String(item.title_zh || "").toLowerCase();
    const titleEn = String(item.title_en || "").toLowerCase();
    const summaryZh = String(item.summary_zh || "").toLowerCase();
    const summaryEn = String(item.summary_en || "").toLowerCase();
    const keywords = Array.isArray(item.keywords)
      ? item.keywords.map((k) => String(k || "").toLowerCase())
      : [];

    let total = 0;
    for (const tok of tokens) {
      let best = 0;
      if (titleZh === tok || titleEn === tok) {
        best = Math.max(best, 120);
      } else if (titleZh.startsWith(tok) || titleEn.startsWith(tok)) {
        best = Math.max(best, 100);
      } else if (titleZh.includes(tok) || titleEn.includes(tok)) {
        best = Math.max(best, 85);
      }

      for (const kw of keywords) {
        if (kw === tok) {
          best = Math.max(best, 95);
        } else if (kw.startsWith(tok)) {
          best = Math.max(best, 78);
        } else if (tok.length >= 2 && kw.includes(tok)) {
          best = Math.max(best, 60);
        }
      }

      if (summaryZh.includes(tok) || summaryEn.includes(tok)) {
        best = Math.max(best, 45);
      }

      if (best === 0) {
        return null;
      }
      total += best;
    }
    return total;
  }

  function searchCatalog(items, rawQuery) {
    if (!Array.isArray(items) || items.length === 0) return [];
    const tokens = String(rawQuery || "")
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
    if (tokens.length === 0) return [];

    const scored = [];
    for (let idx = 0; idx < items.length; idx += 1) {
      const item = items[idx];
      const score = scoreEntry(item, tokens);
      if (score !== null) {
        scored.push({ score, idx, item });
      }
    }
    scored.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.idx - b.idx));
    return scored.map((entry) => entry.item);
  }

  let catalogItems = [];
  let helpMap = new Map();
  let getLocaleIsZh = () => true;
  let onNavigate = () => {};
  let isRecordingShortcut = () => false;

  let searchInput = null;
  let searchClearBtn = null;
  let searchResultsEl = null;
  let sidebarNavEl = null;
  let helpPopoverEl = null;
  let scrollContainerEl = null;

  let currentMatches = [];
  let selectedIndex = 0;
  let highlightTimer = null;
  let highlightedEl = null;
  let activeHelpBtn = null;
  let activeHelpId = null;
  let wired = false;

  function isZh() {
    try {
      return Boolean(getLocaleIsZh());
    } catch {
      return true;
    }
  }

  function tabBadgeText(tab) {
    const entry = TAB_LABELS[tab] || TAB_LABELS.general;
    return isZh() ? entry.zh : entry.en;
  }

  function clearChildren(node) {
    if (!node) return;
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function clearHighlight() {
    if (highlightTimer) {
      clearTimeout(highlightTimer);
      highlightTimer = null;
    }
    if (highlightedEl) {
      highlightedEl.classList.remove("is-search-highlight");
      highlightedEl = null;
    }
  }

  function expandTargetIfNeeded(entry) {
    const expand = entry && entry.expand_target;
    if (expand === "panel_keybindings") {
      const details = document.getElementById("panel-keybindings-details");
      if (details) details.open = true;
    } else if (expand === "advanced_maintenance") {
      const details = document.getElementById("about-advanced-maintenance");
      if (details) details.open = true;
    } else if (expand === "local_embedding_engine") {
      const details = document.getElementById("local-openai-disclosure");
      if (details) details.open = true;
    }
    if (entry && entry.anchor_id === "settings-sec-index-status") {
      const mft = document.getElementById("mft-disclosure");
      if (mft) mft.open = true;
    }
  }

  function jumpToEntry(entry) {
    if (!entry) return;
    closeHelpPopover();
    onNavigate(entry.tab || "general");
    expandTargetIfNeeded(entry);

    const reveal = () => {
      const targetEl = entry.anchor_id ? document.getElementById(entry.anchor_id) : null;
      if (!targetEl) return;
      if (typeof targetEl.scrollIntoView === "function") {
        targetEl.scrollIntoView({ block: "center", behavior: "smooth" });
      }
      clearHighlight();
      targetEl.classList.add("is-search-highlight");
      highlightedEl = targetEl;
      highlightTimer = setTimeout(() => {
        if (highlightedEl === targetEl) {
          targetEl.classList.remove("is-search-highlight");
          highlightedEl = null;
        }
        highlightTimer = null;
      }, 1600);
    };

    if (typeof window.requestAnimationFrame === "function") {
      window.requestAnimationFrame(reveal);
    } else {
      reveal();
    }
  }

  function renderSearchResults() {
    if (!searchInput || !searchResultsEl || !sidebarNavEl) return;
    const raw = String(searchInput.value || "");
    const trimmed = raw.trim();
    if (searchClearBtn) {
      searchClearBtn.hidden = raw.length === 0;
    }

    if (!trimmed) {
      currentMatches = [];
      selectedIndex = 0;
      clearChildren(searchResultsEl);
      searchResultsEl.hidden = true;
      sidebarNavEl.hidden = false;
      return;
    }

    sidebarNavEl.hidden = true;
    searchResultsEl.hidden = false;
    currentMatches = searchCatalog(catalogItems, trimmed);
    if (selectedIndex >= currentMatches.length) {
      selectedIndex = 0;
    }

    clearChildren(searchResultsEl);
    const zh = isZh();

    if (currentMatches.length === 0) {
      const empty = document.createElement("div");
      empty.className = "search-empty";
      const title = document.createElement("div");
      title.className = "search-empty-title";
      title.textContent = zh ? "未找到匹配设置" : "No matching settings";
      const hint = document.createElement("div");
      hint.className = "search-empty-hint";
      hint.textContent = zh
        ? "试试中文、英文或拼音简称（如 kjj / cb / mft）"
        : "Try English, Chinese, or keywords (e.g. shortcut / cb / mft)";
      empty.appendChild(title);
      empty.appendChild(hint);
      searchResultsEl.appendChild(empty);
      return;
    }

    const header = document.createElement("div");
    header.className = "search-results-count";
    header.textContent = zh
      ? `找到 ${currentMatches.length} 项设置`
      : `${currentMatches.length} matching settings`;
    searchResultsEl.appendChild(header);

    currentMatches.forEach((entry, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "search-result-item" + (idx === selectedIndex ? " is-selected" : "");
      btn.dataset.entryId = entry.id;

      const topRow = document.createElement("div");
      topRow.className = "search-result-top";

      const titleSpan = document.createElement("span");
      titleSpan.className = "search-result-title";
      titleSpan.textContent = zh ? entry.title_zh : entry.title_en;

      const tabBadge = document.createElement("span");
      tabBadge.className = "search-result-tab";
      tabBadge.textContent = tabBadgeText(entry.tab);

      topRow.appendChild(titleSpan);
      topRow.appendChild(tabBadge);

      const summarySpan = document.createElement("div");
      summarySpan.className = "search-result-summary";
      summarySpan.textContent = zh ? entry.summary_zh : entry.summary_en;

      btn.appendChild(topRow);
      btn.appendChild(summarySpan);

      btn.addEventListener("click", () => {
        selectedIndex = idx;
        updateSelectedResultClass();
        jumpToEntry(entry);
      });

      searchResultsEl.appendChild(btn);
    });
  }

  function updateSelectedResultClass() {
    if (!searchResultsEl) return;
    const buttons = searchResultsEl.querySelectorAll(".search-result-item");
    buttons.forEach((btn, idx) => {
      btn.classList.toggle("is-selected", idx === selectedIndex);
    });
  }

  function clearSearch(restoreFocus) {
    if (!searchInput) return;
    searchInput.value = "";
    selectedIndex = 0;
    renderSearchResults();
    if (restoreFocus && typeof searchInput.focus === "function") {
      searchInput.focus();
    }
  }

  function closeHelpPopover() {
    if (activeHelpBtn) {
      activeHelpBtn.setAttribute("aria-expanded", "false");
      activeHelpBtn.classList.remove("is-open");
      activeHelpBtn = null;
    }
    activeHelpId = null;
    if (helpPopoverEl) {
      helpPopoverEl.hidden = true;
      clearChildren(helpPopoverEl);
    }
  }

  function positionHelpPopover(anchorBtn) {
    if (!helpPopoverEl || !anchorBtn || typeof anchorBtn.getBoundingClientRect !== "function") return;
    const rect = anchorBtn.getBoundingClientRect();
    const popRect = typeof helpPopoverEl.getBoundingClientRect === "function"
      ? helpPopoverEl.getBoundingClientRect()
      : { width: 300, height: 150 };
    const vw = window.innerWidth || 920;
    const vh = window.innerHeight || 680;
    const margin = 12;

    let left = rect.left + rect.width / 2 - popRect.width / 2;
    left = Math.max(margin, Math.min(left, vw - popRect.width - margin));

    let top = rect.bottom + 8;
    if (top + popRect.height > vh - margin && rect.top - popRect.height - 8 >= margin) {
      top = rect.top - popRect.height - 8;
    } else {
      top = Math.max(margin, Math.min(top, vh - popRect.height - margin));
    }

    helpPopoverEl.style.left = `${Math.round(left)}px`;
    helpPopoverEl.style.top = `${Math.round(top)}px`;
  }

  function openHelpPopover(anchorBtn, helpId) {
    if (!helpPopoverEl) return;
    const topic = helpMap.get(helpId);
    if (!topic) {
      closeHelpPopover();
      return;
    }

    if (activeHelpBtn === anchorBtn && activeHelpId === helpId && !helpPopoverEl.hidden) {
      closeHelpPopover();
      return;
    }

    closeHelpPopover();
    activeHelpBtn = anchorBtn;
    activeHelpId = helpId;
    anchorBtn.setAttribute("aria-expanded", "true");
    anchorBtn.classList.add("is-open");

    const zh = isZh();
    clearChildren(helpPopoverEl);

    const header = document.createElement("div");
    header.className = "help-popover-header";

    const badge = document.createElement("span");
    badge.className = "help-popover-badge";
    badge.setAttribute("aria-hidden", "true");
    badge.textContent = "?";

    const title = document.createElement("div");
    title.className = "help-popover-title";
    title.textContent = zh ? topic.title_zh : topic.title_en;

    header.appendChild(badge);
    header.appendChild(title);
    helpPopoverEl.appendChild(header);

    const body = document.createElement("p");
    body.className = "help-popover-body";
    body.textContent = zh ? topic.body_zh : topic.body_en;
    helpPopoverEl.appendChild(body);

    const tipText = zh ? topic.tip_zh : topic.tip_en;
    if (tipText) {
      const tip = document.createElement("div");
      tip.className = "help-popover-tip";
      tip.textContent = tipText;
      helpPopoverEl.appendChild(tip);
    }

    helpPopoverEl.hidden = false;
    positionHelpPopover(anchorBtn);
  }

  function updateHelpButtonTitles() {
    const zh = isZh();
    document.querySelectorAll(".help-btn[data-help-id]").forEach((btn) => {
      const topic = helpMap.get(btn.dataset.helpId);
      if (topic) {
        const title = zh ? topic.title_zh : topic.title_en;
        btn.title = title;
        btn.setAttribute("aria-label", zh ? `说明：${title}` : `Help: ${title}`);
      } else {
        btn.setAttribute("aria-label", zh ? "说明" : "Help");
      }
    });
  }

  function updateLocaleUI() {
    const zh = isZh();
    if (searchInput) {
      searchInput.placeholder = zh ? "搜索设置… (Ctrl+F)" : "Search settings… (Ctrl+F)";
      searchInput.setAttribute("aria-label", zh ? "搜索设置项" : "Search settings");
    }
    if (searchClearBtn) {
      searchClearBtn.setAttribute("aria-label", zh ? "清除搜索" : "Clear search");
    }
    updateHelpButtonTitles();
    if (searchInput && String(searchInput.value || "").trim().length > 0) {
      renderSearchResults();
    }
    if (activeHelpBtn && activeHelpId && helpPopoverEl && !helpPopoverEl.hidden) {
      const btn = activeHelpBtn;
      const id = activeHelpId;
      activeHelpBtn = null;
      openHelpPopover(btn, id);
    }
  }

  function updateCatalog(catalog) {
    if (!catalog || typeof catalog !== "object") return;
    catalogItems = Array.isArray(catalog.items) ? catalog.items : [];
    helpMap = new Map();
    if (Array.isArray(catalog.help)) {
      catalog.help.forEach((entry) => {
        if (entry && entry.id) {
          helpMap.set(entry.id, entry);
        }
      });
    }
    updateLocaleUI();
  }

  function init(options) {
    if (options && typeof options.getLocaleIsZh === "function") {
      getLocaleIsZh = options.getLocaleIsZh;
    }
    if (options && typeof options.onNavigate === "function") {
      onNavigate = options.onNavigate;
    }
    if (options && typeof options.isRecordingShortcut === "function") {
      isRecordingShortcut = options.isRecordingShortcut;
    }

    searchInput = document.getElementById("settings-search-input");
    searchClearBtn = document.getElementById("settings-search-clear");
    searchResultsEl = document.getElementById("settings-search-results");
    sidebarNavEl = document.getElementById("sidebar-nav");
    helpPopoverEl = document.getElementById("settings-help-popover");
    scrollContainerEl = document.querySelector(".settings-scroll");

    if (wired) {
      updateLocaleUI();
      return;
    }
    wired = true;

    if (searchInput) {
      searchInput.addEventListener("input", () => {
        selectedIndex = 0;
        renderSearchResults();
      });

      searchInput.addEventListener("keydown", (e) => {
        if (e.isComposing || e.keyCode === 229) return;
        if (e.key === "ArrowDown" && currentMatches.length > 0) {
          e.preventDefault();
          selectedIndex = (selectedIndex + 1) % currentMatches.length;
          updateSelectedResultClass();
        } else if (e.key === "ArrowUp" && currentMatches.length > 0) {
          e.preventDefault();
          selectedIndex = (selectedIndex - 1 + currentMatches.length) % currentMatches.length;
          updateSelectedResultClass();
        } else if (e.key === "Enter" && currentMatches.length > 0) {
          e.preventDefault();
          const chosen = currentMatches[Math.min(Math.max(0, selectedIndex), currentMatches.length - 1)];
          jumpToEntry(chosen);
        } else if (e.key === "Escape" && String(searchInput.value || "").length > 0) {
          e.preventDefault();
          e.stopPropagation();
          clearSearch(false);
        }
      });
    }

    if (searchClearBtn) {
      searchClearBtn.addEventListener("click", () => {
        clearSearch(true);
      });
    }

    document.addEventListener("click", (e) => {
      const target = e.target;
      const helpBtn = target && typeof target.closest === "function"
        ? target.closest(".help-btn[data-help-id]")
        : null;
      if (helpBtn) {
        e.preventDefault();
        e.stopPropagation();
        openHelpPopover(helpBtn, helpBtn.dataset.helpId);
        return;
      }
      if (helpPopoverEl && !helpPopoverEl.hidden) {
        if (!target || typeof helpPopoverEl.contains !== "function" || !helpPopoverEl.contains(target)) {
          closeHelpPopover();
        }
      }
    });

    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && helpPopoverEl && !helpPopoverEl.hidden) {
        e.preventDefault();
        e.stopPropagation();
        closeHelpPopover();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && String(e.key || "").toLowerCase() === "f") {
        if (isRecordingShortcut()) return;
        if (searchInput) {
          e.preventDefault();
          searchInput.focus();
          if (typeof searchInput.select === "function") {
            searchInput.select();
          }
        }
      }
    });

    if (scrollContainerEl) {
      scrollContainerEl.addEventListener("scroll", () => {
        if (helpPopoverEl && !helpPopoverEl.hidden) {
          closeHelpPopover();
        }
      }, { passive: true });
    }

    window.addEventListener("resize", () => {
      if (helpPopoverEl && !helpPopoverEl.hidden && activeHelpBtn) {
        positionHelpPopover(activeHelpBtn);
      }
    });

    updateLocaleUI();
  }

  window.LumenSettingsAssist = Object.freeze({
    init,
    updateCatalog,
    updateLocale: updateLocaleUI,
    searchCatalog,
    jumpToEntry,
    openHelpPopover,
    closeHelpPopover,
    clearSearch,
  });
})();
