import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../../..");
const UI_DIR = path.resolve(__dirname, "..");

function createFakeClassList() {
  const set = new Set();
  return {
    add(...names) {
      for (const n of names) if (n) set.add(String(n));
    },
    remove(...names) {
      for (const n of names) set.delete(String(n));
    },
    toggle(name, force) {
      const key = String(name);
      if (force === undefined) {
        if (set.has(key)) {
          set.delete(key);
          return false;
        }
        set.add(key);
        return true;
      }
      if (force) {
        set.add(key);
        return true;
      }
      set.delete(key);
      return false;
    },
    contains(name) {
      return set.has(String(name));
    },
    get _set() {
      return set;
    },
    toString() {
      return Array.from(set).join(" ");
    },
  };
}

function matchesSimple(el, selector) {
  const parts = String(selector || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  for (const part of parts) {
    if (part.startsWith(".")) {
      if (el.classList.contains(part.slice(1))) return true;
    } else if (part.startsWith("#")) {
      if (el.id === part.slice(1)) return true;
    } else if (el.tagName === part.toUpperCase()) {
      return true;
    }
  }
  return false;
}

function createFakeNode(tagName, id = "") {
  const listeners = new Map();
  const attrs = new Map();
  const style = {};
  const node = {
    nodeType: tagName === "#text" ? 3 : tagName === "#fragment" ? 11 : 1,
    tagName: String(tagName || "DIV").toUpperCase(),
    id,
    dataset: {},
    style,
    hidden: false,
    disabled: false,
    checked: false,
    open: false,
    value: "",
    title: "",
    src: "",
    href: "",
    scrollTop: 0,
    scrollHeight: 0,
    clientHeight: 360,
    offsetHeight: 44,
    parentNode: null,
    childNodes: [],
    classList: createFakeClassList(),
    _text: "",
    get className() {
      return this.classList.toString();
    },
    set className(val) {
      this.classList._set.clear();
      for (const part of String(val || "").split(/\s+/)) {
        if (part) this.classList.add(part);
      }
    },
    get firstChild() {
      return this.childNodes[0] || null;
    },
    get lastChild() {
      return this.childNodes[this.childNodes.length - 1] || null;
    },
    get children() {
      return this.childNodes.filter((c) => c.nodeType === 1);
    },
    get textContent() {
      if (this.childNodes.length === 0) return this._text;
      return this.childNodes.map((c) => c.textContent).join("");
    },
    set textContent(val) {
      for (const c of this.childNodes) c.parentNode = null;
      this.childNodes = [];
      this._text = String(val ?? "");
    },
    get innerHTML() {
      return this.textContent;
    },
    set innerHTML(val) {
      this.textContent = String(val ?? "");
    },
    appendChild(child) {
      if (!child) return child;
      if (child.nodeType === 11) {
        const moved = child.childNodes.slice();
        child.childNodes = [];
        for (const c of moved) {
          c.parentNode = this;
          this.childNodes.push(c);
        }
        return child;
      }
      if (child.parentNode && typeof child.remove === "function") {
        child.remove();
      }
      child.parentNode = this;
      this.childNodes.push(child);
      return child;
    },
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
    },
    contains(other) {
      let cur = other;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    },
    setAttribute(k, v) {
      const key = String(k);
      const val = String(v);
      attrs.set(key, val);
      if (key === "class") this.className = val;
      if (key === "id") this.id = val;
      if (key.startsWith("data-")) {
        const camel = key.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        this.dataset[camel] = val;
      }
    },
    getAttribute(k) {
      const key = String(k);
      return attrs.has(key) ? attrs.get(key) : null;
    },
    removeAttribute(k) {
      attrs.delete(String(k));
    },
    hasAttribute(k) {
      return attrs.has(String(k));
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatchEvent(event) {
      const ev = Object.assign(
        {
          preventDefault() {},
          stopPropagation() {},
          target: this,
          currentTarget: this,
        },
        event || {}
      );
      const list = (listeners.get(ev.type) || []).slice();
      for (const fn of list) fn.call(this, ev);
      return true;
    },
    click() {
      this.dispatchEvent({ type: "click" });
    },
    focus() {},
    blur() {},
    select() {},
    setSelectionRange() {},
    scrollIntoView() {},
    getBoundingClientRect() {
      return { top: 0, left: 0, right: 640, bottom: 44, width: 640, height: 44 };
    },
    closest(selector) {
      let cur = this;
      while (cur) {
        if (matchesSimple(cur, selector)) return cur;
        cur = cur.parentNode;
      }
      return null;
    },
    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || null;
    },
    querySelectorAll(selector) {
      const matches = [];
      const visit = (cur) => {
        for (const child of cur.childNodes) {
          if (child.nodeType === 1) {
            if (matchesSimple(child, selector)) matches.push(child);
            visit(child);
          }
        }
      };
      visit(this);
      return matches;
    },
  };
  return node;
}

function createSortSandbox() {
  const byId = new Map();
  const docListeners = new Map();
  const winListeners = new Map();
  const postedMessages = [];

  const getOrCreate = (id, tag = "DIV") => {
    if (!byId.has(id)) {
      byId.set(id, createFakeNode(tag, id));
    }
    return byId.get(id);
  };

  // Build real nested DOM for sort controls & clipboard filter bar matching index.html.
  const fileSortControl = getOrCreate("file-sort-control", "DIV");
  const fileSortBtn = getOrCreate("file-sort-btn", "BUTTON");
  const fileSortLabel = getOrCreate("file-sort-label", "SPAN");
  const fileSortMenu = getOrCreate("file-sort-menu", "DIV");
  fileSortControl.hidden = true;
  fileSortMenu.hidden = true;
  fileSortBtn.appendChild(fileSortLabel);
  for (const sortVal of ["relevance", "time_desc", "time_asc", "size_desc", "size_asc"]) {
    const opt = createFakeNode("BUTTON");
    opt.className = "file-sort-option";
    opt.setAttribute("role", "menuitemradio");
    opt.setAttribute("data-sort", sortVal);
    fileSortMenu.appendChild(opt);
  }
  fileSortControl.appendChild(fileSortBtn);
  fileSortControl.appendChild(fileSortMenu);

  const cbFilterBar = getOrCreate("clipboard-filter-bar", "DIV");
  const cbFilterPills = getOrCreate("clipboard-filter-pills", "DIV");
  for (const f of ["all", "text", "image", "file", "pinned"]) {
    const pill = createFakeNode("BUTTON");
    pill.className = "clipboard-filter-pill";
    pill.setAttribute("data-filter", f);
    cbFilterPills.appendChild(pill);
  }
  const cbSortBtn = getOrCreate("clipboard-sort-btn", "BUTTON");
  const cbSortLabel = getOrCreate("clipboard-sort-label", "SPAN");
  cbSortBtn.appendChild(cbSortLabel);
  cbFilterBar.appendChild(cbFilterPills);
  cbFilterBar.appendChild(cbSortBtn);

  const documentElement = createFakeNode("HTML");
  documentElement.style.setProperty = (k, v) => {
    documentElement.style[k] = v;
  };
  const body = createFakeNode("BODY");

  const document = {
    documentElement,
    body,
    hidden: false,
    activeElement: null,
    getElementById(id) {
      return getOrCreate(id, id.includes("input") ? "INPUT" : id.includes("btn") ? "BUTTON" : "DIV");
    },
    createElement(tag) {
      return createFakeNode(tag);
    },
    createElementNS(_ns, tag) {
      return createFakeNode(tag);
    },
    createDocumentFragment() {
      return createFakeNode("#fragment");
    },
    createTextNode(text) {
      const n = createFakeNode("#text");
      n._text = String(text ?? "");
      return n;
    },
    querySelector() {
      return createFakeNode("DIV");
    },
    querySelectorAll() {
      return [];
    },
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
    dispatchEvent(event) {
      const list = (docListeners.get(event.type) || []).slice();
      for (const fn of list) fn(event);
    },
  };

  const enLocale = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/en.json"), "utf8"));
  const zhLocale = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/zh-Hans.json"), "utf8"));

  const window = {
    __LUMEN_TEST__: {},
    __LUMEN_LOCALES__: { en: enLocale, "zh-Hans": zhLocale },
    document,
    navigator: { language: "en-US" },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    chrome: {
      webview: {
        postMessage(msg) {
          postedMessages.push(JSON.parse(JSON.stringify(msg)));
        },
        addEventListener() {},
      },
    },
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push(fn);
    },
    requestAnimationFrame(fn) {
      fn();
      return 1;
    },
    cancelAnimationFrame() {},
    setTimeout(fn) {
      return 1;
    },
    clearTimeout() {},
    performance: { now: () => 0 },
  };
  window.window = window;

  const sandbox = {
    window,
    document,
    navigator: window.navigator,
    console,
    Date,
    Math,
    JSON,
    Set,
    Map,
    Array,
    Object,
    String,
    Number,
    Boolean,
    RegExp,
    Error,
    requestAnimationFrame: window.requestAnimationFrame,
    cancelAnimationFrame: window.cancelAnimationFrame,
    setTimeout: window.setTimeout,
    clearTimeout: window.clearTimeout,
    performance: window.performance,
  };
  vm.createContext(sandbox);

  const runScript = (name) => {
    const code = fs.readFileSync(path.join(UI_DIR, name), "utf8");
    vm.runInContext(code, sandbox, { filename: name });
  };
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");

  return {
    app: window.__LUMEN_TEST__.app,
    document,
    postedMessages,
  };
}

function makeStateUpdate(overrides = {}) {
  return Object.assign(
    {
      type: "state_update",
      query: "",
      scope_stack: [],
      results: [],
      selected_index: 0,
      panel_mode: "search",
      overlay: { type: "none" },
      file_dialog_banner: null,
      quick_switch_folders: [],
      hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
      default_file_action: "open",
      dark_mode: false,
      locale: "en",
      index_status: { ready: true, indexing: false, total_items: 10, message: null },
      clipboard_items: [],
      file_sort: "relevance",
      clipboard_sort: "relevance",
      clipboard_explicit_sort: null,
      force_query_sync: true,
      query_gen: 1,
      results_gen: 1,
    },
    overrides
  );
}

test("v0.17.0-rc.3 Scheme A reused size/time sort filter hints, quiet so, and colon sort: fallback", () => {
  const { app } = createSortSandbox();
  app.handleHostMessage(makeStateUpdate({ locale: "en" }));

  // 1. Bare `so` / `sor` / `sort` stay quiet in both file search and clipboard search.
  assert.deepEqual(Array.from(app.computeFilterSuggestions("so")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("sor")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("sort")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("cb so")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("cb sort")), []);

  // 2. File search `s` / `size` and `s:` / `size:d` include size:desc / size:asc sort options.
  const fileSizeBare = app.computeFilterSuggestions("size");
  assert.deepEqual(
    Array.from(fileSizeBare, (s) => s.code),
    ["size:", "size:>10mb", "size:>100mb", "size:<1mb", "size:desc", "size:asc"]
  );
  assert.equal(fileSizeBare[4].desc, "Size ↓");
  assert.equal(fileSizeBare[5].desc, "Size ↑");

  const fileShortSizeD = app.computeFilterSuggestions("report s:d");
  assert.deepEqual(
    Array.from(fileShortSizeD, (s) => s.code),
    ["s:desc"]
  );
  assert.equal(fileShortSizeD[0].desc, "Size ↓");
  assert.equal(fileShortSizeD[0].insert, "report s:desc ");

  // 3. File search `m` / `time` and `time:` / `time:d` / `m:d` include time sort options.
  const fileTimeBare = app.computeFilterSuggestions("time");
  assert.deepEqual(
    Array.from(fileTimeBare, (s) => s.code),
    ["time:", "time:today", "time:7d", "time:30d", "time:desc", "time:asc"]
  );
  assert.equal(fileTimeBare[4].desc, "Time ↓");
  assert.equal(fileTimeBare[5].desc, "Time ↑");

  const fileTimeColon = app.computeFilterSuggestions("report time:");
  assert.deepEqual(
    Array.from(fileTimeColon, (s) => s.code),
    ["time:today", "time:yesterday", "time:week", "time:7d", "time:30d", "time:desc", "time:asc"]
  );

  const fileTimeD = app.computeFilterSuggestions("report time:d");
  assert.deepEqual(
    Array.from(fileTimeD, (s) => s.code),
    ["time:desc"]
  );
  assert.equal(fileTimeD[0].desc, "Time ↓");
  assert.equal(fileTimeD[0].insert, "report time:desc ");

  const fileModA = app.computeFilterSuggestions("report m:a");
  assert.deepEqual(
    Array.from(fileModA, (s) => s.code),
    ["m:asc"]
  );
  assert.equal(fileModA[0].desc, "Time ↑");

  // 4. Clipboard `cb time` / `cb time:d` / `cb m:a` include ONLY time sorts (no size sort hints!).
  const cbTime = app.computeFilterSuggestions("cb time");
  assert.deepEqual(
    Array.from(cbTime, (s) => s.code),
    ["time:", "time:today", "time:7d", "time:30d", "time:desc", "time:asc"]
  );
  assert.equal(cbTime[4].desc, "Newest");
  assert.equal(cbTime[5].desc, "Oldest");

  const cbTimeD = app.computeFilterSuggestions("cb invoice time:d");
  assert.deepEqual(
    Array.from(cbTimeD, (s) => s.code),
    ["time:desc"]
  );
  assert.equal(cbTimeD[0].desc, "Newest");

  const cbSizeD = app.computeFilterSuggestions("cb s:d");
  assert.deepEqual(Array.from(cbSizeD), []);

  // 4b. Natural aliases: colon prefixes (`s:b`/`s:sm`/`time:n`/`m:o`) + bare `big`/`small`/`new`/`old`,
  // hiding cleanly once complete (`s:big`/`time:new`) and staying quiet on `b`/`n`/`o`.
  assert.equal(app.computeFilterSuggestions("report s:b")[0]?.insert, "report s:big ");
  assert.equal(app.computeFilterSuggestions("report s:sm")[0]?.insert, "report s:small ");
  assert.equal(app.computeFilterSuggestions("report time:n")[0]?.insert, "report time:new ");
  assert.equal(app.computeFilterSuggestions("report m:o")[0]?.insert, "report m:old ");
  assert.equal(app.computeFilterSuggestions("ext:pdf big")[0]?.insert, "ext:pdf size:big ");
  assert.equal(app.computeFilterSuggestions("ext:pdf small")[0]?.insert, "ext:pdf size:small ");
  assert.equal(app.computeFilterSuggestions("report new")[0]?.insert, "report time:new ");
  assert.equal(app.computeFilterSuggestions("report old")[0]?.insert, "report time:old ");
  assert.deepEqual(Array.from(app.computeFilterSuggestions("s:big")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("s:small")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("time:new")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("m:old")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("b")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("n")), []);
  assert.deepEqual(Array.from(app.computeFilterSuggestions("o")), []);
  assert.equal(app.computeFilterSuggestions("cb invoice time:n")[0]?.insert, "cb invoice time:new ");
  assert.equal(app.computeFilterSuggestions("cb m:o")[0]?.insert, "cb m:old ");
  assert.equal(app.computeFilterSuggestions("cb new")[0]?.insert, "cb time:new ");
  assert.equal(app.computeFilterSuggestions("cb old")[0]?.insert, "cb time:old ");
  assert.deepEqual(Array.from(app.computeFilterSuggestions("cb time:new")), []);

  // 5. Silent backwards-compatible `sort:` completion works ONLY after explicit colon.
  const fileColonFull = app.computeFilterSuggestions("report sort：");
  assert.deepEqual(
    Array.from(fileColonFull, (s) => s.code),
    ["sort:time", "sort:time-asc", "sort:size", "sort:size-asc"]
  );
  assert.equal(fileColonFull[0].insert, "report sort:time ");

  const fileSizePrefix = app.computeFilterSuggestions("report sort:s");
  assert.deepEqual(
    Array.from(fileSizePrefix, (s) => s.code),
    ["sort:size", "sort:size-asc"]
  );

  const cbSortColon = app.computeFilterSuggestions("cb sort:");
  assert.deepEqual(
    Array.from(cbSortColon, (s) => s.code),
    ["sort:time", "sort:time-asc"]
  );

  // Render filter hints bar updates DOM strip visibility for `time:d`.
  app.dom.searchInput.value = "report time:d";
  app.renderFilterHints();
  assert.equal(app.dom.filterHintsStrip.hidden, false);
  const chips = app.dom.filterHintsList.querySelectorAll(".filter-chip");
  assert.equal(chips.length, 1);
});

test("v0.17.0-rc.3 Ctrl+K sort submenu Left Arrow triggers sort_back and context_menu_update closes overlay", () => {
  const { app, document, postedMessages } = createSortSandbox();
  app.handleHostMessage(
    makeStateUpdate({
      locale: "en",
      query: "report",
      results: [
        {
          id: "f1",
          title: "report.pdf",
          subtitle: "C:\\Docs",
          path: "C:\\Docs\\report.pdf",
          kind: "file",
          availability: "local",
          category_badge: "PDF",
          has_preview: false,
          highlight_ranges: [],
        },
      ],
      overlay: { type: "context_menu", count: 6 },
    })
  );
  app.handleHostMessage({
    type: "context_menu_update",
    open: true,
    items: [
      { id: "sort_back", label: "← Back", shortcut: null, destructive: false },
      { id: "sort_set:relevance", label: "✓ Relevance", shortcut: null, destructive: false },
      { id: "sort_set:size_desc", label: "Size: Largest", shortcut: null, destructive: false },
    ],
  });
  assert.equal(app.dom.fileSortControl.hidden, true);

  postedMessages.length = 0;
  document.dispatchEvent({
    type: "keydown",
    key: "ArrowLeft",
    preventDefault() {},
    stopPropagation() {},
  });
  assert.deepEqual(postedMessages.at(-1), {
    type: "run_context_action",
    action_id: "sort_back",
    path: "C:\\Docs\\report.pdf",
  });

  // Closing context menu via context_menu_update clears context_menu overlay so footer sort pill returns.
  app.handleHostMessage({
    type: "context_menu_update",
    open: false,
    items: [],
  });
  assert.equal(app.dom.contextOverlay.hidden, true);
  assert.equal(app.dom.fileSortControl.hidden, false);
});

test("v0.17.0-rc.3 footer file sort control visibility, popover menu selection, and Esc dismissal", () => {
  const { app, postedMessages } = createSortSandbox();
  postedMessages.length = 0;

  // 1. Hidden on empty unscoped state without sort.
  app.handleHostMessage(makeStateUpdate({ locale: "en", query: "" }));
  assert.equal(app.dom.fileSortControl.hidden, true);

  // 2. Hidden in clipboard, image, browser tabs, translation, window, context menu, and onboarding modes.
  for (const blocked of [
    { panel_mode: "clipboard", query: "" },
    { panel_mode: "search", query: "img sunset" },
    { panel_mode: "search", query: "tab github" },
    { panel_mode: "search", query: "tr hello" },
    { panel_mode: "search", query: "win left" },
    { panel_mode: "search", query: "budget", overlay: { type: "context_menu", items: [] } },
    { panel_mode: "search", query: "", show_onboarding: true },
  ]) {
    app.handleHostMessage(makeStateUpdate(Object.assign({ locale: "en" }, blocked)));
    assert.equal(
      app.dom.fileSortControl.hidden,
      true,
      `footer sort control must stay hidden for ${JSON.stringify(blocked)}`
    );
  }

  // 3. Visible in file search mode and scoped folder mode.
  app.handleHostMessage(
    makeStateUpdate({
      locale: "zh-Hans",
      query: "budget",
      file_sort: "relevance",
      results: [
        {
          id: "f1",
          title: "budget.xlsx",
          subtitle: "C:\\Docs",
          path: "C:\\Docs\\budget.xlsx",
          kind: "file",
          availability: "local",
          category_badge: "XLSX",
          has_preview: false,
          highlight_ranges: [],
          mtime: 1766900000,
          size_bytes: 2048,
        },
      ],
    })
  );
  assert.equal(app.dom.fileSortControl.hidden, false);
  assert.equal(app.dom.fileSortLabel.textContent, "排序");
  assert.equal(app.dom.fileSortBtn.classList.contains("is-active"), false);

  // 4. Clicking sort button opens popover menu with all 5 localized options and notifies host; Esc closes it.
  app.dom.fileSortBtn.click();
  assert.equal(app.dom.fileSortMenu.hidden, false);
  assert.equal(app.dom.fileSortBtn.getAttribute("aria-expanded"), "true");
  assert.deepEqual(postedMessages.at(-1), { type: "set_file_sort_menu_open", open: true });
  const opts = app.dom.fileSortMenu.querySelectorAll(".file-sort-option");
  assert.equal(opts.length, 5);
  assert.equal(opts[1].textContent, "修改时间：最新");
  assert.equal(opts[3].textContent, "文件大小：从大到小");

  app.handleEscape();
  assert.equal(app.dom.fileSortMenu.hidden, true);
  assert.equal(app.dom.fileSortBtn.getAttribute("aria-expanded"), "false");
  assert.deepEqual(postedMessages.at(-1), { type: "set_file_sort_menu_open", open: false });

  // 5. Re-open and pick `size_desc`: highlights pill (`大小 ↓`) and dispatches `set_file_sort`.
  app.dom.fileSortBtn.click();
  app.dom.fileSortMenu.dispatchEvent({ type: "click", target: opts[3] });
  assert.equal(app.dom.fileSortMenu.hidden, true);
  assert.equal(app.dom.fileSortLabel.textContent, "大小 ↓");
  assert.equal(app.dom.fileSortBtn.classList.contains("is-active"), true);
  assert.deepEqual(postedMessages.at(-1), { type: "set_file_sort", sort: "size_desc" });

  // Visible in scoped folder even when query is empty.
  app.handleHostMessage(
    makeStateUpdate({
      locale: "en",
      query: "",
      scope_stack: [{ path: "C:\\Docs", name: "Docs" }],
      file_sort: "time_desc",
    })
  );
  assert.equal(app.dom.fileSortControl.hidden, false);
  assert.equal(app.dom.fileSortLabel.textContent, "Time ↓");

  // Escape on empty query clears active file sort back to relevance before popping scope / closing panel.
  app.handleEscape();
  assert.deepEqual(postedMessages.at(-1), { type: "set_file_sort", sort: "relevance" });
});

test("v0.17.0-rc.3 row inline metadata renders formatted time/size badges only when sort active", () => {
  const { app } = createSortSandbox();
  assert.equal(app.formatFileSortSize(512), "512 B");
  assert.equal(app.formatFileSortSize(1536), "1.5 KB");
  assert.equal(app.formatFileSortSize(2 * 1024 * 1024), "2 MB");
  assert.equal(app.formatFileSortSize(3.5 * 1024 * 1024 * 1024), "3.5 GB");

  const fixedNow = new Date(2026, 11, 28, 15, 0, 0).getTime();
  const sameDaySecs = Math.floor(new Date(2026, 11, 28, 9, 5, 0).getTime() / 1000);
  const sameYearSecs = Math.floor(new Date(2026, 4, 3, 12, 0, 0).getTime() / 1000);
  const olderYearSecs = Math.floor(new Date(2024, 10, 9, 12, 0, 0).getTime() / 1000);
  assert.equal(app.formatFileSortTime(sameDaySecs, fixedNow), "09:05");
  assert.equal(app.formatFileSortTime(sameYearSecs, fixedNow), "05-03");
  assert.equal(app.formatFileSortTime(olderYearSecs, fixedNow), "2024-11-09");

  const fileRow = {
    id: "f1",
    title: "deck.pdf",
    subtitle: "C:\\Docs",
    path: "C:\\Docs\\deck.pdf",
    kind: "file",
    availability: "local",
    category_badge: "PDF",
    has_preview: false,
    highlight_ranges: [],
    mtime: olderYearSecs,
    size_bytes: 2 * 1024 * 1024,
  };

  // Relevance: no sort metadata badge.
  app.handleHostMessage(makeStateUpdate({ query: "deck", file_sort: "relevance", results: [fileRow] }));
  assert.equal(app.dom.resultsList.querySelector(".row-badge--sort-meta"), null);

  // SizeDesc: renders formatted size badge (`2 MB`).
  app.handleHostMessage(makeStateUpdate({ query: "deck", file_sort: "size_desc", results: [fileRow] }));
  const sizeBadge = app.dom.resultsList.querySelector(".row-badge--sort-meta");
  assert.ok(sizeBadge);
  assert.equal(sizeBadge.textContent, "2 MB");

  // TimeDesc: renders formatted date badge (`2024-11-09`).
  app.handleHostMessage(makeStateUpdate({ query: "deck", file_sort: "time_desc", results: [fileRow] }));
  const timeBadge = app.dom.resultsList.querySelector(".row-badge--sort-meta");
  assert.ok(timeBadge);
  assert.equal(timeBadge.textContent, "2024-11-09");
});

test("v0.17.0-rc.3 clipboard sort pill cycles default -> newest -> oldest -> default without size button", () => {
  const { app, postedMessages } = createSortSandbox();
  postedMessages.length = 0;

  app.handleHostMessage(
    makeStateUpdate({
      locale: "en",
      panel_mode: "clipboard",
      clipboard_filter: "all",
      clipboard_sort: "relevance",
      clipboard_explicit_sort: null,
      clipboard_items: [
        { id: "c1", kind: "text", preview: "hello", text: "hello", pinned: false, captured_at: 1000, paths: [] },
      ],
      results: [
        {
          id: "c1",
          title: "hello",
          subtitle: "Notes",
          path: "c1",
          kind: "clipboard_item",
          availability: "local",
          category_badge: "Text",
          has_preview: false,
          highlight_ranges: [],
        },
      ],
    })
  );

  assert.equal(app.dom.clipboardFilterBar.hidden, false);
  assert.equal(app.dom.clipboardSortLabel.textContent, "Default");
  assert.equal(app.dom.clipboardSortBtn.classList.contains("is-active"), false);

  // Click 1: relevance -> time_desc (Newest)
  app.dom.clipboardSortBtn.click();
  assert.equal(app.dom.clipboardSortLabel.textContent, "Newest");
  assert.equal(app.dom.clipboardSortBtn.classList.contains("is-active"), true);
  assert.deepEqual(postedMessages.at(-1), { type: "set_clipboard_sort", sort: "time_desc" });

  // Click 2: time_desc -> time_asc (Oldest)
  app.dom.clipboardSortBtn.click();
  assert.equal(app.dom.clipboardSortLabel.textContent, "Oldest");
  assert.equal(app.dom.clipboardSortBtn.classList.contains("is-active"), true);
  assert.deepEqual(postedMessages.at(-1), { type: "set_clipboard_sort", sort: "time_asc" });

  // Click 3: time_asc -> relevance (Default)
  app.dom.clipboardSortBtn.click();
  assert.equal(app.dom.clipboardSortLabel.textContent, "Default");
  assert.equal(app.dom.clipboardSortBtn.classList.contains("is-active"), false);
  assert.deepEqual(postedMessages.at(-1), { type: "set_clipboard_sort", sort: "relevance" });

  // Manual inline `cb sort:size` reflected from host as active explicit pill; clicking resets to relevance.
  app.handleHostMessage(
    makeStateUpdate({
      locale: "en",
      panel_mode: "clipboard",
      query: "cb sort:size",
      clipboard_filter: "all",
      clipboard_sort: "size_desc",
      clipboard_explicit_sort: "size_desc",
    })
  );
  assert.equal(app.dom.clipboardSortLabel.textContent, "Size ↓");
  assert.equal(app.dom.clipboardSortBtn.classList.contains("is-explicit"), true);

  app.dom.clipboardSortBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "set_clipboard_sort", sort: "relevance" });
});
