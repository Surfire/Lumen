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

function createFakeNode(tagName, id = "") {
  const listeners = new Map();
  const attrs = new Map();
  const styleProps = new Map();
  const style = {
    setProperty(k, v) {
      styleProps.set(String(k), String(v));
    },
    getPropertyValue(k) {
      return styleProps.get(String(k)) || "";
    },
  };
  const node = {
    nodeType: tagName === "#text" ? 3 : tagName === "#fragment" ? 11 : 1,
    tagName: String(tagName || "DIV").toUpperCase(),
    id,
    dataset: {},
    style,
    hidden: false,
    disabled: false,
    open: false,
    value: "",
    title: "",
    src: "",
    href: "",
    selectionStart: 0,
    selectionEnd: 0,
    scrollTop: 0,
    scrollLeft: 0,
    scrollWidth: 0,
    scrollHeight: 0,
    clientHeight: 300,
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
    insertBefore(child, ref) {
      if (!ref) return this.appendChild(child);
      const idx = this.childNodes.indexOf(ref);
      if (idx < 0) return this.appendChild(child);
      if (child.parentNode && typeof child.remove === "function") {
        child.remove();
      }
      child.parentNode = this;
      this.childNodes.splice(idx, 0, child);
      return child;
    },
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
    },
    showModal() { this.open = true; },
    close() { this.open = false; },
    replaceChildren(...nodes) {
      this.textContent = "";
      for (const n of nodes) this.appendChild(n);
    },
    setAttribute(k, v) {
      const key = String(k);
      const val = String(v);
      attrs.set(key, val);
      if (key === "class") this.className = val;
      if (key === "id") this.id = val;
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
    setSelectionRange(start, end) {
      this.selectionStart = start;
      this.selectionEnd = end;
    },
    scrollIntoView() {},
    getBoundingClientRect() {
      return { top: 0, left: 0, right: 640, bottom: 44, width: 640, height: 44 };
    },
    closest(selector) {
      let cur = this;
      while (cur) {
        if (matchesSelector(cur, selector)) return cur;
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
            if (matchesSelector(child, selector)) matches.push(child);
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

function matchesSelector(el, selector) {
  const parts = String(selector || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  for (const part of parts) {
    if (part.startsWith(".")) {
      if (el.classList.contains(part.slice(1))) return true;
    } else if (part.startsWith("#")) {
      if (el.id === part.slice(1)) return true;
    } else if (part.startsWith("[") && part.endsWith("]")) {
      const attr = part.slice(1, -1).trim();
      if (el.hasAttribute(attr)) return true;
    } else if (el.tagName === part.toUpperCase()) {
      return true;
    }
  }
  return false;
}

function bootApp() {
  const byId = new Map();
  const postedMessages = [];
  const webviewListeners = [];
  const windowListeners = new Map();
  let rafSeq = 1;
  const rafQueue = new Map();
  let fakeNowMs = 100;

  const documentElement = createFakeNode("HTML");
  const head = createFakeNode("HEAD");
  const body = createFakeNode("BODY");
  documentElement.appendChild(head);
  documentElement.appendChild(body);

  const document = {
    documentElement,
    head,
    body,
    hidden: false,
    activeElement: null,
    getElementById(id) {
      if (!byId.has(id)) {
        const tag = id.includes("input") ? "INPUT" : "DIV";
        const el = createFakeNode(tag, id);
        if (tag === "INPUT") {
          el.focus = () => {
            document.activeElement = el;
          };
        }
        body.appendChild(el);
        byId.set(id, el);
      }
      return byId.get(id);
    },
    createElement(tag) {
      return createFakeNode(tag);
    },
    createElementNS(_ns, tag) {
      return createFakeNode(tag);
    },
    createTextNode(text) {
      const n = createFakeNode("#text");
      n._text = String(text ?? "");
      return n;
    },
    createDocumentFragment() {
      return createFakeNode("#fragment");
    },
    querySelector(sel) {
      if (sel.startsWith("#")) {
        const id = sel.slice(1).split(/\s+/)[0];
        return this.getElementById(id);
      }
      return body.querySelector(sel);
    },
    querySelectorAll(sel) {
      return body.querySelectorAll(sel);
    },
    addEventListener(type, fn) {
      documentElement.addEventListener(type, fn);
    },
    removeEventListener(type, fn) {
      documentElement.removeEventListener(type, fn);
    },
    dispatchEvent(event) {
      return documentElement.dispatchEvent(event);
    },
  };

  const locales = {
    en: JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/en.json"), "utf8")),
    "zh-Hans": JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/zh-Hans.json"), "utf8")),
  };

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Map,
    Set,
    WeakMap,
    Array,
    Object,
    String,
    Number,
    Boolean,
    RegExp,
    Promise,
    Error,
    TypeError,
    URL,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    document,
    navigator: {
      language: "zh-CN",
      clipboard: { writeText: async () => {} },
    },
    location: { hash: "", href: "https://lumen-local.invalid/" },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    performance: {
      now: () => fakeNowMs,
    },
    requestAnimationFrame(cb) {
      const id = rafSeq++;
      rafQueue.set(id, cb);
      return id;
    },
    cancelAnimationFrame(id) {
      rafQueue.delete(id);
    },
    chrome: {
      webview: {
        postMessage(msg) {
          postedMessages.push(JSON.parse(JSON.stringify(msg)));
        },
        addEventListener(type, fn) {
          if (type === "message") webviewListeners.push(fn);
        },
      },
    },
    __LUMEN_LOCALES__: locales,
    __LUMEN_TEST__: {},
    addEventListener(type, fn) {
      if (!windowListeners.has(type)) windowListeners.set(type, []);
      windowListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = windowListeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
  };
  sandbox.window = sandbox;
  sandbox.globalThis = sandbox;

  const ctx = vm.createContext(sandbox);
  for (const relPath of ["i18n.js", "keybindings.js", "app.js"]) {
    const full = path.join(UI_DIR, relPath);
    vm.runInContext(fs.readFileSync(full, "utf8"), ctx, { filename: full });
  }

  const app = sandbox.window.__LUMEN_TEST__.app;
  postedMessages.length = 0;

  function typeText(text) {
    app.dom.searchInput.value = text;
    app.dom.searchInput.dispatchEvent({ type: "input", isComposing: false });
  }

  function pressKey(key, extra = {}) {
    document.dispatchEvent(
      Object.assign(
        {
          type: "keydown",
          key,
          code: key,
          ctrlKey: false,
          shiftKey: false,
          altKey: false,
          metaKey: false,
          isComposing: false,
        },
        extra
      )
    );
  }

  function sendHost(msg) {
    for (const fn of webviewListeners) {
      fn({ data: msg });
    }
  }

  function flushRaf(stepMs = 8) {
    fakeNowMs += stepMs;
    const callbacks = Array.from(rafQueue.values());
    rafQueue.clear();
    for (const cb of callbacks) cb(fakeNowMs);
  }

  function setHidden(hidden) {
    document.hidden = Boolean(hidden);
    document.dispatchEvent({ type: "visibilitychange" });
  }

  function advancePerfNow(ms) {
    fakeNowMs += ms;
  }

  return {
    app,
    document,
    postedMessages,
    typeText,
    pressKey,
    sendHost,
    flushRaf,
    setHidden,
    advancePerfNow,
    rafQueue,
  };
}

function makeFileRow(id, title, filePath) {
  return {
    id,
    title,
    subtitle: filePath,
    path: filePath,
    kind: "file",
    availability: "local",
    category_badge: "File",
    icon_data_uri: null,
    symbol: "file",
    snippet: null,
    has_preview: true,
    highlight_ranges: [],
  };
}

function baseStateUpdate(overrides = {}) {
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
      theme_mode: "system",
      backdrop_active: false,
      locale: "zh-CN",
      index_status: { ready: true, indexing: false, total_items: 10, message: null },
      captured_context: null,
      pinned_snippets: [],
      clipboard_items: [],
      clipboard_migration_pending: false,
      show_onboarding: false,
      query_gen: 0,
      results_gen: 0,
      force_query_sync: false,
    },
    overrides
  );
}

test("rapid typing rejects out-of-order stale reply and blocks Enter until latest query_gen arrives", () => {
  const { app, postedMessages, typeText, pressKey, sendHost } = bootApp();

  // Seed initial acked query so results are non-empty before rapid typing.
  typeText("旧");
  assert.equal(postedMessages.at(-1).type, "query_changed");
  assert.equal(postedMessages.at(-1).query_gen, 1);
  sendHost({
    type: "results_update",
    query: "旧",
    scope_stack: [],
    results: [makeFileRow("file:old", "旧文件.txt", "C:\\docs\\旧文件.txt")],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 10,
    force_query_sync: false,
  });
  assert.equal(app.state.results.length, 1);
  assert.equal(app.state.results[0].id, "file:old");

  // Rapidly type "青" then "青松" before responses arrive.
  typeText("青");
  assert.equal(postedMessages.at(-1).query_gen, 2);
  typeText("青松");
  assert.equal(postedMessages.at(-1).query_gen, 3);
  assert.equal(app.dom.searchInput.value, "青松");

  // Out-of-order response for "青" (query_gen: 2) arrives after "青松" (query_gen: 3) was sent.
  sendHost({
    type: "results_update",
    query: "青",
    scope_stack: [],
    results: [makeFileRow("file:qingshan", "青山.txt", "C:\\docs\\青山.txt")],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 2,
    results_gen: 11,
    force_query_sync: false,
  });

  // Input stays "青松" and stale "青山.txt" is completely rejected.
  assert.equal(app.dom.searchInput.value, "青松");
  assert.equal(app.state.results[0].id, "file:old");
  assert.notEqual(app.state.results[0].title, "青山.txt");

  // Pressing Enter while query_gen 3 is still unacked must NOT activate stale rows!
  const beforeEnterCount = postedMessages.length;
  pressKey("Enter");
  assert.equal(
    postedMessages.slice(beforeEnterCount).filter((m) => m.type === "activate").length,
    0,
    "Enter must not activate stale results before latest query_gen ack arrives"
  );

  // Latest response for "青松" (query_gen: 3, results_gen: 12) arrives.
  sendHost({
    type: "results_update",
    query: "青松",
    scope_stack: [],
    results: [makeFileRow("file:qingsong", "青松.txt", "C:\\docs\\青松.txt")],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 3,
    results_gen: 12,
    force_query_sync: false,
  });
  assert.equal(app.dom.searchInput.value, "青松");
  assert.equal(app.state.results[0].id, "file:qingsong");
  assert.equal(app.state.resultsGen, 12);

  // Now Enter activates the exact intended row with expected_id and results_gen.
  pressKey("Enter");
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 0,
    alternate: false,
    expected_id: "file:qingsong",
    results_gen: 12,
  });
});

test("clearing input then immediately typing survives ambient empty state_update", () => {
  const { app, typeText, sendHost } = bootApp();

  typeText("旧词");
  sendHost({
    type: "results_update",
    query: "旧词",
    scope_stack: [],
    results: [makeFileRow("file:old", "旧词.md", "C:\\docs\\旧词.md")],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 5,
    force_query_sync: false,
  });

  // Clear input via clear button, then immediately type "文件".
  app.dom.clearQueryBtn.click();
  typeText("文件");
  assert.equal(app.dom.searchInput.value, "文件");

  // Ambient empty state_update (e.g. engine event / async show probe) arrives with query: "".
  sendHost(
    baseStateUpdate({
      query: "",
      query_gen: 0,
      results_gen: 0,
      force_query_sync: false,
      dark_mode: true,
      show_onboarding: true,
      index_status: { ready: true, indexing: true, total_items: 420, message: null },
    })
  );

  // Input must remain "文件", ambient fields still apply, and onboarding must not hijack typing.
  assert.equal(app.dom.searchInput.value, "文件");
  assert.equal(app.state.darkMode, true);
  assert.equal(app.state.indexStatus.total_items, 420);
  assert.equal(app.state.showOnboarding, false);
});

test("IME composition is never wiped by ambient empty state_update", () => {
  const { app, postedMessages, sendHost } = bootApp();

  // Start IME composition with preedit text "qings".
  app.dom.searchInput.dispatchEvent({ type: "compositionstart" });
  app.dom.searchInput.value = "qings";
  app.dom.searchInput.dispatchEvent({ type: "input", isComposing: true });

  // No query_changed sent while composing.
  assert.equal(
    postedMessages.filter((m) => m.type === "query_changed").length,
    0
  );

  // Ambient empty state_update arrives mid-composition.
  sendHost(
    baseStateUpdate({
      query: "",
      query_gen: 0,
      force_query_sync: false,
      dark_mode: true,
    })
  );
  assert.equal(app.dom.searchInput.value, "qings");
  assert.equal(app.state.darkMode, true);

  // Commit IME composition as "青松".
  app.dom.searchInput.value = "青松";
  app.dom.searchInput.dispatchEvent({ type: "compositionend" });
  const lastQueryMsg = postedMessages.filter((m) => m.type === "query_changed").at(-1);
  assert.equal(lastQueryMsg.query, "青松");
  assert.equal(lastQueryMsg.query_gen, 1);
});

test("explicit host force_query_sync resets or rewrites input cleanly", () => {
  const { app, postedMessages, typeText, pressKey, sendHost } = bootApp();

  // User typed "青松" (unacked query_gen: 1).
  typeText("青松");
  assert.equal(app.dom.searchInput.value, "青松");

  // Host pushes folder scope with force_query_sync: true.
  sendHost(
    baseStateUpdate({
      query: "",
      scope_stack: [{ path: "C:\\docs", name: "docs" }],
      results: [makeFileRow("file:scoped", "inside.md", "C:\\docs\\inside.md")],
      selected_index: 0,
      query_gen: 1,
      results_gen: 20,
      force_query_sync: true,
    })
  );
  assert.equal(app.dom.searchInput.value, "");
  assert.equal(app.state.scopeStack.length, 1);
  assert.equal(app.state.results[0].id, "file:scoped");

  // Enter immediately activates the host-synced result without getting stuck on pending ack.
  pressKey("Enter");
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 0,
    alternate: false,
    expected_id: "file:scoped",
    results_gen: 20,
  });

  // Host command rewrite (e.g. tray translate -> "tr ") updates input value.
  sendHost(
    baseStateUpdate({
      query: "tr ",
      results: [],
      query_gen: 1,
      results_gen: 21,
      force_query_sync: true,
    })
  );
  assert.equal(app.dom.searchInput.value, "tr ");
});

test("ArrowDown selection stays pinned to row B when late Lane 2 results_update shifts it from index 1 to 3", () => {
  const { app, postedMessages, typeText, pressKey, sendHost } = bootApp();

  typeText("doc");
  const rowA = makeFileRow("C:\\docs\\a.md", "a.md", "C:\\docs\\a.md");
  const rowB = makeFileRow("C:\\docs\\b.md", "b.md", "C:\\docs\\b.md");
  const rowC = makeFileRow("C:\\docs\\c.md", "c.md", "C:\\docs\\c.md");

  // Lane 1 arrives with row B at index 1.
  sendHost({
    type: "results_update",
    query: "doc",
    scope_stack: [],
    results: [rowA, rowB, rowC],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 30,
    force_query_sync: false,
  });

  // User navigates down to row B (index 1).
  pressKey("ArrowDown");
  assert.equal(app.state.selectedIndex, 1);
  assert.equal(app.state.selectedRowId, "C:\\docs\\b.md");
  assert.equal(app.state.navigatedSelection, true);

  // Late Lane 2 results_update inserts 2 body hits above, moving row B to index 3!
  const body1 = makeFileRow("C:\\docs\\body1.md", "body1.md", "C:\\docs\\body1.md");
  const body2 = makeFileRow("C:\\docs\\body2.md", "body2.md", "C:\\docs\\body2.md");
  sendHost({
    type: "results_update",
    query: "doc",
    scope_stack: [],
    results: [body1, body2, rowA, rowB, rowC],
    selected_index: 1,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 31,
    force_query_sync: false,
  });

  // Selection stays glued to row B at its new index 3.
  assert.equal(app.state.selectedIndex, 3);
  assert.equal(app.state.selectedRowId, "C:\\docs\\b.md");
  assert.equal(app.state.resultsGen, 31);

  // Pressing Enter activates row B at index 3 with exact expected_id and results_gen!
  pressKey("Enter");
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 3,
    alternate: false,
    expected_id: "C:\\docs\\b.md",
    results_gen: 31,
  });
});

test("same-query re-search after folder scope switch and breadcrumb jump sends fresh query_gen", () => {
  const { app, postedMessages, typeText, sendHost } = bootApp();

  typeText("alpha");
  assert.equal(postedMessages.filter((m) => m.type === "query_changed").length, 1);
  assert.equal(postedMessages.at(-1).query_gen, 1);

  // No-op duplicate input for the exact same query does NOT increment query_gen.
  typeText("alpha");
  assert.equal(postedMessages.filter((m) => m.type === "query_changed").length, 1);

  // Push nested folder scope with force_query_sync: true (clears input & aligns lastSentQuery).
  sendHost(
    baseStateUpdate({
      query: "",
      scope_stack: [
        { path: "C:\\Work", name: "Work" },
        { path: "C:\\Work\\Sub", name: "Sub" },
      ],
      results: [],
      query_gen: 1,
      results_gen: 40,
      force_query_sync: true,
    })
  );
  assert.equal(app.dom.searchInput.value, "");

  // Typing the same query "alpha" inside the new folder scope emits query_gen: 2.
  typeText("alpha");
  const qcAfterScope = postedMessages.filter((m) => m.type === "query_changed").at(-1);
  assert.equal(qcAfterScope.query, "alpha");
  assert.equal(qcAfterScope.query_gen, 2);
  assert.equal(qcAfterScope.scope_stack.length, 2);

  // Clicking parent breadcrumb chip ("Work") re-triggers query_changed with truncated scope_stack & query_gen: 3.
  const chips = app.dom.scopeChips.querySelectorAll(".scope-chip");
  assert.equal(chips.length, 2);
  chips[0].click();
  const qcAfterCrumb = postedMessages.filter((m) => m.type === "query_changed").at(-1);
  assert.equal(qcAfterCrumb.query, "alpha");
  assert.equal(qcAfterCrumb.query_gen, 3);
  assert.deepEqual(qcAfterCrumb.scope_stack, [{ path: "C:\\Work", name: "Work" }]);
});

test("contextmenu and file drag include expected_id + results_gen and block while query ack is pending", () => {
  const { app, document, postedMessages, typeText, sendHost } = bootApp();

  typeText("report");
  const row0 = makeFileRow("file:r0", "report0.txt", "C:\\docs\\report0.txt");
  const row1 = makeFileRow("file:r1", "report1.txt", "C:\\docs\\report1.txt");
  sendHost({
    type: "results_update",
    query: "report",
    scope_stack: [],
    results: [row0, row1],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 55,
    force_query_sync: false,
  });

  const rows = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(rows.length, 2);

  // Right-click row 1 sends expected_id + results_gen.
  rows[1].dispatchEvent({ type: "contextmenu" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "open_context_menu_at",
    index: 1,
    expected_id: "file:r1",
    results_gen: 55,
  });

  // Pointer drag on row 0 sends expected_id + results_gen.
  rows[0].dispatchEvent({ type: "pointerdown", button: 0, clientX: 10, clientY: 10 });
  document.dispatchEvent({ type: "pointermove", buttons: 1, clientX: 25, clientY: 10 });
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 0,
    expected_id: "file:r0",
    results_gen: 55,
  });

  // Typing a new query leaves ack pending -> contextmenu and drag on stale rows are blocked.
  typeText("report2");
  const beforeCount = postedMessages.length;
  rows[1].dispatchEvent({ type: "contextmenu" });
  rows[0].dispatchEvent({ type: "pointerdown", button: 0, clientX: 10, clientY: 10 });
  document.dispatchEvent({ type: "pointermove", buttons: 1, clientX: 25, clientY: 10 });
  assert.equal(postedMessages.length, beforeCount);
});

test("onboarding step 0 reflects hotkey Ready/Conflict/Inactive consistently and targets general-hotkey", () => {
  const { app, postedMessages, sendHost } = bootApp();

  // 1. Conflict state must NOT claim "全局快捷键已就绪".
  sendHost({
    type: "state_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    locale: "zh-CN",
    show_onboarding: true,
    hotkey_status: { active: false, shortcut: "Alt+Space", conflict: "PowerToys" },
    query_gen: 0,
    results_gen: 1,
    force_query_sync: true,
  });
  assert.equal(app.dom.onboardingTitle.textContent, "快捷键冲突，需调整");
  assert.ok(app.dom.onboardingSubtitle.textContent.includes("PowerToys"));
  const editBtn = app.dom.onboardingBody.querySelector("button");
  assert.ok(editBtn);
  editBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "open_settings", tab: "general-hotkey" });

  // 2. Inactive without conflict -> "全局快捷键未激活".
  sendHost({
    type: "state_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    locale: "zh-CN",
    show_onboarding: true,
    hotkey_status: { active: false, shortcut: "Alt+Space", conflict: null },
    query_gen: 0,
    results_gen: 2,
    force_query_sync: true,
  });
  assert.equal(app.dom.onboardingTitle.textContent, "全局快捷键未激活");

  // 3. Active without conflict -> "全局快捷键已就绪".
  sendHost({
    type: "state_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    locale: "zh-CN",
    show_onboarding: true,
    hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    query_gen: 0,
    results_gen: 3,
    force_query_sync: true,
  });
  assert.equal(app.dom.onboardingTitle.textContent, "全局快捷键已就绪");
});

test("PDF body hits prioritize [Page N · snippet] above disambiguated parent subtitle", () => {
  const { app, typeText, sendHost } = bootApp();

  typeText("预算");
  sendHost({
    type: "results_update",
    query: "预算",
    scope_stack: [],
    results: [
      {
        id: "C:\\Work\\Alpha\\2026\\report.pdf",
        title: "report.pdf",
        subtitle: "…\\Alpha\\2026",
        path: "C:\\Work\\Alpha\\2026\\report.pdf",
        kind: "file",
        availability: "local",
        category_badge: "PDF",
        icon_data_uri: null,
        symbol: "doc",
        snippet: "第一季度预算复盘摘要",
        pdf_page: 7,
        has_preview: true,
        highlight_ranges: [],
      },
    ],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 10,
    force_query_sync: false,
  });

  const rowEl = app.dom.resultsList.querySelectorAll(".result-row")[0];
  assert.ok(rowEl);
  const contentEl = rowEl.querySelector(".row-content");
  const childClasses = contentEl.children.map((c) => c.className);
  assert.deepEqual(childClasses, ["row-top", "row-snippet", "row-subtitle"]);
  assert.equal(contentEl.children[1].textContent, "第 7 页 · 第一季度预算复盘摘要");
  assert.equal(contentEl.children[2].textContent, "…\\Alpha\\2026");
  assert.equal(contentEl.children[2].title, "C:\\Work\\Alpha\\2026\\report.pdf");
});

test("search_diagnostic distinguishes empty-state errors and preserves partial results with footer hint", () => {
  const { app, postedMessages, typeText, sendHost } = bootApp();

  // 1. Zero results + EngineError diagnostic renders diagnostic title/detail + clickable Settings button.
  typeText("budget");
  sendHost({
    type: "results_update",
    query: "budget",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 11,
    force_query_sync: false,
    search_diagnostic: {
      kind: "engine_error",
      title: "本地搜索引擎暂时异常",
      detail: "文件检索返回错误：database disk image is malformed",
      action_tab: "about",
    },
  });
  assert.equal(app.dom.emptyState.hidden, false);
  assert.equal(app.dom.emptyStateTitle.textContent, "本地搜索引擎暂时异常");
  const copyCol = app.dom.emptyState.querySelector(".empty-state-copy");
  assert.ok(copyCol, ".empty-state must wrap title and hint inside .empty-state-copy (#158)");
  assert.deepEqual(
    copyCol.children.map((el) => el.id),
    ["empty-state-title", "empty-state-hint"],
    ".empty-state-copy must stack title and hint vertically on the left"
  );
  const actionBtn = app.dom.emptyState.querySelector(".empty-state-action");
  assert.ok(actionBtn);
  assert.deepEqual(
    app.dom.emptyState.children.map((el) => el.className),
    ["empty-state-copy", "panel-btn empty-state-action"],
    ".empty-state must render 2 horizontal siblings (.empty-state-copy + .empty-state-action), never a 3-element vertical crush (#158)"
  );
  actionBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "open_settings", tab: "about" });

  // 1b. CSS contract for .empty-state enforces flex-direction: row and height >= 72px (never max-height: 56px) (#158).
  const stylesSrc = fs.readFileSync(path.join(UI_DIR, "styles.css"), "utf8");
  const emptyRuleMatch = stylesSrc.match(/\.empty-state\s*\{([^}]*)\}/);
  assert.ok(emptyRuleMatch, ".empty-state CSS rule must exist");
  const emptyRuleBody = emptyRuleMatch[1];
  assert.match(emptyRuleBody, /flex-direction\s*:\s*row\b/);
  assert.doesNotMatch(emptyRuleBody, /flex-direction\s*:\s*column\b/);
  assert.doesNotMatch(emptyRuleBody, /max-height\s*:\s*56px\b/);
  const minHeightMatch = emptyRuleBody.match(/min-height\s*:\s*(\d+)px\b/);
  assert.ok(minHeightMatch && Number(minHeightMatch[1]) >= 72, ".empty-state min-height must be >= 72px");
  const maxHeightMatch = emptyRuleBody.match(/max-height\s*:\s*(\d+)px\b/);
  if (maxHeightMatch) {
    assert.ok(Number(maxHeightMatch[1]) >= 72, ".empty-state max-height must be >= 72px");
  }
  const copyRuleMatch = stylesSrc.match(/\.empty-state-copy\s*\{([^}]*)\}/);
  assert.ok(copyRuleMatch, ".empty-state-copy CSS rule must exist");
  assert.match(copyRuleMatch[1], /flex-direction\s*:\s*column\b/);
  assert.match(copyRuleMatch[1], /min-width\s*:\s*0\b/);
  const actionRuleMatch = stylesSrc.match(/\.empty-state-action\s*\{([^}]*)\}/);
  assert.ok(actionRuleMatch, ".empty-state-action CSS rule must exist");
  assert.match(actionRuleMatch[1], /flex-shrink\s*:\s*0\b/);

  // 2. Partial results + ScopeRestricted diagnostic keeps results and shows clickable footer hint.
  sendHost({
    type: "results_update",
    query: "budget",
    scope_stack: [],
    results: [makeFileRow("app:calc", "Calculator", null)],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 12,
    force_query_sync: false,
    search_diagnostic: {
      kind: "scope_restricted",
      title: "部分目录因范围或权限受限未完全收录",
      detail: "有 5 处受限/待核验条目",
      action_tab: "index",
    },
  });
  assert.equal(app.dom.emptyState.hidden, true);
  assert.equal(app.dom.resultsList.querySelectorAll(".result-row").length, 1);
  assert.ok(app.dom.statusText.textContent.includes("部分目录因范围或权限受限未完全收录"));
  assert.equal(typeof app.dom.statusText.onclick, "function");
  app.dom.statusText.onclick();
  assert.deepEqual(postedMessages.at(-1), { type: "open_settings", tab: "index" });

  // 3. Normal zero-match without diagnostic removes .empty-state-action while preserving .empty-state-copy.
  sendHost({
    type: "results_update",
    query: "budget",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 13,
    force_query_sync: false,
    search_diagnostic: null,
  });
  assert.equal(app.dom.emptyState.hidden, false);
  assert.equal(app.dom.emptyState.querySelector(".empty-state-action"), null);
  assert.deepEqual(app.dom.emptyState.children.map((el) => el.className), ["empty-state-copy"]);
});

test("settings.js focuses #hotkey-record-btn on #general-hotkey and focus_settings_target reuse", () => {
  const settingsSrc = fs.readFileSync(path.join(UI_DIR, "settings.js"), "utf8");
  assert.match(settingsSrc, /cleaned === "general-hotkey"/);
  assert.match(settingsSrc, /cleaned === "general-keybindings"/);
  assert.match(settingsSrc, /case "focus_settings_target":/);
  assert.match(settingsSrc, /dom\.hotkeyRecordBtn\.focus\(\)/);
});

test("app.js routes custom keybindings in O(1), updates footer/settings hints, and respects IME composition", () => {
  const { app, postedMessages, typeText, pressKey, sendHost } = bootApp();
  const customList = app.keybindings.all().map((entry) => {
    if (entry.action_id === "panel.toggle_inline_preview") {
      return {
        ...entry,
        current_canonical: "Ctrl+P",
        current_label: "Ctrl+P",
        current_keycaps: ["Ctrl", "P"],
        match_key: "1:P",
        is_customized: true,
      };
    }
    if (entry.action_id === "panel.open_settings") {
      return {
        ...entry,
        current_canonical: "Ctrl+;",
        current_label: "Ctrl+;",
        current_keycaps: ["Ctrl", ";"],
        match_key: "1:;",
        is_customized: true,
      };
    }
    return entry;
  });

  typeText("plan");
  sendHost(
    baseStateUpdate({
      query: "plan",
      query_gen: 1,
      results_gen: 1,
      results: [makeFileRow("f1", "plan.txt", "C:\\plan.txt")],
      keybindings: customList,
    })
  );

  // Footer & settings button title dynamically reflect custom shortcuts.
  assert.ok(app.dom.footerLegend.textContent.includes("Ctrl+P"));
  assert.ok(!app.dom.footerLegend.textContent.includes("Ctrl+Y"));
  assert.ok(app.dom.openSettingsBtn.title.includes("Ctrl+;"));

  // Old Ctrl+Y no longer triggers inline preview; rebound Ctrl+P does.
  postedMessages.length = 0;
  pressKey("y", { code: "KeyY", ctrlKey: true });
  assert.equal(postedMessages.length, 0);

  pressKey("p", { code: "KeyP", ctrlKey: true });
  assert.deepEqual(postedMessages.at(-1), { type: "toggle_inline_preview" });

  // Rebound Ctrl+; opens settings.
  postedMessages.length = 0;
  pressKey(";", { code: "Semicolon", ctrlKey: true });
  assert.deepEqual(postedMessages.at(-1), { type: "open_settings", tab: null });

  // IME composition strictly suppresses custom shortcuts.
  postedMessages.length = 0;
  pressKey("p", { code: "KeyP", ctrlKey: true, isComposing: true });
  assert.equal(postedMessages.length, 0);
});

test("settings-assist.js searches bilingual/pinyin settings, expands targets, and toggles contextual help popovers", () => {
  const src = fs.readFileSync(path.join(UI_DIR, "settings-assist.js"), "utf8");
  const docListeners = new Map();
  const winListeners = new Map();
  const makeClassList = () => {
    const set = new Set();
    return {
      add: (c) => set.add(c),
      remove: (c) => set.delete(c),
      toggle: (c, force) => {
        if (force === undefined) {
          if (set.has(c)) set.delete(c);
          else set.add(c);
        } else if (force) set.add(c);
        else set.delete(c);
      },
      contains: (c) => set.has(c),
    };
  };
  const makeNode = (tag, id = "") => {
    const listeners = new Map();
    const attrs = new Map();
    const node = {
      tagName: String(tag || "DIV").toUpperCase(),
      id,
      value: "",
      hidden: false,
      open: false,
      textContent: "",
      className: "",
      dataset: {},
      style: {},
      children: [],
      classList: makeClassList(),
      scrolled: false,
      get firstChild() {
        return this.children[0] || null;
      },
      appendChild(child) {
        this.children.push(child);
        return child;
      },
      removeChild(child) {
        const i = this.children.indexOf(child);
        if (i >= 0) this.children.splice(i, 1);
        return child;
      },
      setAttribute(k, v) {
        attrs.set(k, String(v));
      },
      getAttribute(k) {
        return attrs.get(k) ?? null;
      },
      addEventListener(type, fn) {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(fn);
      },
      dispatch(type, evt = {}) {
        for (const fn of listeners.get(type) || []) fn(evt);
      },
      querySelectorAll(sel) {
        if (sel === ".search-result-item") {
          return this.children.filter((c) => c.className.includes("search-result-item"));
        }
        return [];
      },
      contains(target) {
        return target === this || this.children.includes(target);
      },
      closest(sel) {
        if (sel.includes(".help-btn") && this.className.includes("help-btn")) return this;
        return null;
      },
      scrollIntoView() {
        this.scrolled = true;
      },
      getBoundingClientRect() {
        return { left: 260, top: 120, right: 276, bottom: 136, width: 16, height: 16 };
      },
      focus() {},
      select() {},
    };
    return node;
  };

  const searchInput = makeNode("input", "settings-search-input");
  const searchClear = makeNode("button", "settings-search-clear");
  const searchResults = makeNode("div", "settings-search-results");
  searchResults.hidden = true;
  const sidebarNav = makeNode("nav", "sidebar-nav");
  const helpPopover = makeNode("div", "settings-help-popover");
  helpPopover.hidden = true;
  const kbDetails = makeNode("details", "panel-keybindings-details");
  const kbAnchor = makeNode("div", "settings-sec-keybindings");
  const helpBtn = makeNode("button", "help-shortcuts-btn");
  helpBtn.className = "help-btn";
  helpBtn.dataset.helpId = "help.shortcuts";

  const byId = new Map([
    ["settings-search-input", searchInput],
    ["settings-search-clear", searchClear],
    ["settings-search-results", searchResults],
    ["sidebar-nav", sidebarNav],
    ["settings-help-popover", helpPopover],
    ["panel-keybindings-details", kbDetails],
    ["settings-sec-keybindings", kbAnchor],
  ]);

  const fakeDoc = {
    getElementById: (id) => byId.get(id) || null,
    querySelector: () => null,
    querySelectorAll: (sel) => (sel.includes(".help-btn") ? [helpBtn] : []),
    createElement: (tag) => makeNode(tag),
    addEventListener: (type, fn) => {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
  };
  const fakeWin = {
    innerWidth: 960,
    innerHeight: 700,
    addEventListener: (type, fn) => {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push(fn);
    },
    requestAnimationFrame: (cb) => cb(),
  };

  const sandbox = {
    window: fakeWin,
    document: fakeDoc,
    setTimeout,
    clearTimeout,
  };
  vm.runInNewContext(src, sandbox, { filename: "settings-assist.js" });

  const assist = fakeWin.LumenSettingsAssist;
  assert.ok(assist, "LumenSettingsAssist should be exposed on window");

  const navigatedTabs = [];
  assist.init({
    getLocaleIsZh: () => true,
    onNavigate: (tab) => navigatedTabs.push(tab),
    isRecordingShortcut: () => false,
  });

  assist.updateCatalog({
    items: [
      {
        id: "general.panel_keybindings",
        tab: "general",
        anchor_id: "settings-sec-keybindings",
        expand_target: "panel_keybindings",
        title_zh: "自定义面板快捷键",
        title_en: "Customize Panel Shortcuts",
        summary_zh: "自定义预览、动作菜单、复制文件名/路径",
        summary_en: "Customize preview and action shortcuts",
        keywords: ["kjj", "keybindings", "快捷键"],
      },
      {
        id: "index.mft_acceleration",
        tab: "index",
        anchor_id: "settings-sec-index-status",
        expand_target: null,
        title_zh: "NTFS MFT 加速扫描",
        title_en: "NTFS MFT Acceleration",
        summary_zh: "通过只读卷主文件表加速全盘索引",
        summary_en: "Accelerate NTFS disk scans",
        keywords: ["mft", "ntfs"],
      },
    ],
    help: [
      {
        id: "help.shortcuts",
        title_zh: "快捷键分层规则",
        title_en: "Shortcut Safety Tiers",
        body_zh: "可自由录制或互换面板快捷键。",
        body_en: "Customize or swap panel shortcuts freely.",
        tip_zh: "支持单按 Win 键。",
        tip_en: "Supports standalone Win tap.",
      },
    ],
  });

  // 1. Live pinyin search updates sidebar results and hides nav tabs.
  searchInput.value = "kjj";
  searchInput.dispatch("input");
  assert.equal(sidebarNav.hidden, true);
  assert.equal(searchResults.hidden, false);
  const resultBtns = searchResults.querySelectorAll(".search-result-item");
  assert.equal(resultBtns.length, 1);
  assert.equal(resultBtns[0].dataset.entryId, "general.panel_keybindings");

  // 2. Pressing Enter navigates to target tab, expands details, scrolls, and highlights.
  searchInput.dispatch("keydown", { key: "Enter", preventDefault() {}, stopPropagation() {} });
  assert.deepEqual(navigatedTabs, ["general"]);
  assert.equal(kbDetails.open, true);
  assert.equal(kbAnchor.scrolled, true);
  assert.equal(kbAnchor.classList.contains("is-search-highlight"), true);

  // 3. Pressing Escape clears search and restores sidebar nav.
  searchInput.dispatch("keydown", { key: "Escape", preventDefault() {}, stopPropagation() {} });
  assert.equal(searchInput.value, "");
  assert.equal(sidebarNav.hidden, false);
  assert.equal(searchResults.hidden, true);

  // 4. Clicking a `?` button opens the popover; Escape dismisses it cleanly.
  for (const fn of docListeners.get("click") || []) {
    fn({ target: helpBtn, preventDefault() {}, stopPropagation() {} });
  }
  assert.equal(helpPopover.hidden, false);
  assert.equal(helpBtn.getAttribute("aria-expanded"), "true");
  for (const fn of docListeners.get("keydown") || []) {
    fn({ key: "Escape", preventDefault() {}, stopPropagation() {} });
  }
  assert.equal(helpPopover.hidden, true);
  assert.equal(helpBtn.getAttribute("aria-expanded"), "false");
});

test("direct clipboard opening keeps filters in history and resets on launcher wake", () => {
  const { app, typeText, postedMessages, sendHost } = bootApp();
  sendHost(baseStateUpdate({ panel_mode: "clipboard", query: "", force_query_sync: true, results_gen: 10 }));
  assert.equal(app.dom.searchInput.value, "");
  assert.match(app.dom.footerLegend.textContent, /↵ 粘贴\/复制/);
  assert.match(app.dom.footerLegend.textContent, /Ctrl\+↵ 粘贴并返回/);
  assert.doesNotMatch(app.dom.footerLegend.textContent, /图片|image/i);
  typeText("invoice");
  assert.equal(postedMessages.at(-1).mode, "clipboard");
  assert.equal(postedMessages.at(-1).query, "invoice");
  sendHost(baseStateUpdate({ panel_mode: "search", query: "", force_query_sync: true, results_gen: 11 }));
  typeText("report");
  assert.equal(postedMessages.at(-1).mode, null);
});

test("Shift navigation selects a clipboard range and Enter pastes it in order", () => {
  const { pressKey, sendHost, postedMessages } = bootApp();
  const results = ["a", "b", "c"].map(id => ({ ...makeFileRow(id, id, id), kind: "clipboard_item" }));
  sendHost(baseStateUpdate({ panel_mode: "clipboard", query: "", results, selected_index: 0,
    force_query_sync: true, results_gen: 10 }));
  pressKey("ArrowDown", { shiftKey: true });
  pressKey("ArrowDown", { shiftKey: true });
  pressKey("ArrowUp", { shiftKey: true });
  const beforeSpace = postedMessages.length;
  results[1].category_badge = "图片";
  pressKey(" ");
  assert.equal(postedMessages.length, beforeSpace);
  for (const ctrlKey of [true, false]) {
    pressKey("Enter", { ctrlKey });
    assert.deepEqual(postedMessages.at(-1), { type: "paste_clips", ids: ["a", "b"], results_gen: 10, reopen: ctrlKey });
  }
});

test("clipboard detail shows selected text and image in visible order, then returns to one row", () => {
  const { app, pressKey, sendHost } = bootApp();
  const results = ["a", "b", "c"].map(id => ({ ...makeFileRow(id, id, id), kind: "clipboard_item" }));
  const uri = "data:image/png;base64,AAAA";
  sendHost(baseStateUpdate({ panel_mode: "clipboard", results, selected_index: 0,
    clipboard_items: [{ id: "a", text: "first" }, { id: "b", kind: "image", image_data_uri: uri }, { id: "c", text: "last" }],
    force_query_sync: true, results_gen: 10 }));
  pressKey("ArrowDown", { shiftKey: true });
  pressKey("ArrowDown", { shiftKey: true });
  const body = app.dom.clipboardDetailText;
  assert.equal(body.children[0].textContent, "first");
  assert.equal(body.children[1].src, uri);
  assert.equal(body.children[2].textContent, "last");
  pressKey("ArrowDown");
  assert.equal(body.textContent, "first");
});

test("Delete confirms exactly the selected clips, Escape cancels and Enter honors suppression", () => {
  const { app, pressKey, postedMessages, sendHost } = bootApp();
  const results = ["a", "b", "c"].map(id => ({ ...makeFileRow(id, id, id), kind: "clipboard_item" }));
  sendHost(baseStateUpdate({ panel_mode: "clipboard", results, selected_index: 0, force_query_sync: true }));
  pressKey("ArrowDown", { shiftKey: true });
  pressKey("Delete");
  assert.equal(app.dom.deleteDialog.open, true);
  pressKey("Escape");
  assert.equal(app.dom.deleteDialog.open, false);
  assert.ok(!postedMessages.some(m => m.type === "clipboard_delete_many"));
  pressKey("Delete");
  app.dom.deleteSkip.checked = true;
  pressKey("Enter");
  assert.deepEqual(postedMessages.slice(-2), [
    { type: "set_clip_delete_confirmation", enabled: false },
    { type: "clipboard_delete_many", ids: ["a", "b"] }
  ]);
  sendHost(baseStateUpdate({ panel_mode: "clipboard", results: results.slice(2), selected_index: 0,
    clipboard_items: [{ id: "c", text: "remaining" }], skip_clip_delete_confirmation: true }));
  assert.equal(app.dom.clipboardDetailText.textContent, "remaining");
  pressKey("Delete");
  assert.deepEqual(postedMessages.at(-1), { type: "clipboard_delete_many", ids: ["c"] });
});

test("wake_metric ignores stale generation and cancels superseded double-rAF", () => {
  const { app, document, postedMessages, typeText, sendHost, flushRaf } = bootApp();
  document.activeElement = app.dom.searchInput;

  typeText("alpha");
  sendHost({
    type: "results_update",
    query: "alpha",
    scope_stack: [],
    results: [makeFileRow("f1", "alpha.txt", "C:\\alpha.txt")],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 10,
    force_query_sync: false,
  });

  // Newer unacked query_gen makes older state_update stale -> must not emit wake_metric.
  typeText("alpha2");
  sendHost(
    baseStateUpdate({
      query: "alpha",
      query_gen: 1,
      results_gen: 9,
      force_query_sync: false,
      wake_id: 1,
    })
  );
  flushRaf(8);
  flushRaf(8);
  assert.equal(postedMessages.filter((m) => m.type === "wake_metric").length, 0);

  // Valid wake_id 2 starts double-rAF, then wake_id 3 supersedes it before frame 2 completes.
  sendHost(
    baseStateUpdate({
      query: "",
      results: [makeFileRow("f2", "beta.txt", "C:\\beta.txt")],
      query_gen: 2,
      results_gen: 11,
      force_query_sync: true,
      wake_id: 2,
    })
  );
  flushRaf(4);
  sendHost(
    baseStateUpdate({
      query: "",
      results: [makeFileRow("f3", "gamma.txt", "C:\\gamma.txt")],
      query_gen: 2,
      results_gen: 12,
      force_query_sync: true,
      wake_id: 3,
    })
  );
  flushRaf(8);
  flushRaf(8);
  const metrics = postedMessages.filter((m) => m.type === "wake_metric");
  assert.equal(metrics.length, 1);
  assert.equal(metrics[0].wake_id, 3);
  assert.equal(metrics[0].result_count, 1);
  assert.ok(metrics[0].first_frame_proxy_us >= 16000);
});

test("wake_metric reports empty results cleanly with zero PII fields", () => {
  const { app, document, postedMessages, sendHost, flushRaf } = bootApp();
  document.activeElement = app.dom.searchInput;

  sendHost(
    baseStateUpdate({
      query: "secret query",
      results: [],
      query_gen: 0,
      results_gen: 5,
      force_query_sync: true,
      wake_id: 10,
    })
  );
  flushRaf(6);
  flushRaf(6);
  const metrics = postedMessages.filter((m) => m.type === "wake_metric");
  assert.equal(metrics.length, 1);
  assert.deepEqual(Object.keys(metrics[0]).sort(), [
    "first_frame_proxy_us",
    "first_results_us",
    "input_ready_us",
    "result_count",
    "type",
    "wake_id",
  ]);
  assert.equal(metrics[0].wake_id, 10);
  assert.equal(metrics[0].result_count, 0);
  assert.equal(metrics[0].input_ready_us, 0);
  assert.equal(metrics[0].first_frame_proxy_us, 12000);
});

test("wake_metric respects focus transfer and does not steal focus or fake input_ready_us", () => {
  const { app, document, postedMessages, sendHost, flushRaf } = bootApp();
  // Simulate focus staying on a secondary dialog/input instead of searchInput.
  const otherEl = document.createElement("INPUT");
  document.activeElement = otherEl;

  sendHost(
    baseStateUpdate({
      query: "",
      results: [],
      force_query_sync: true,
      wake_id: 20,
    })
  );
  flushRaf(5);
  flushRaf(5);
  assert.equal(document.activeElement, otherEl);
  const metrics = postedMessages.filter((m) => m.type === "wake_metric");
  assert.equal(metrics.length, 1);
  assert.equal(metrics[0].wake_id, 20);
  assert.equal(metrics[0].input_ready_us, null);
});

test("wake_metric cancels pending double-rAF when hidden via visibilitychange", () => {
  const { app, document, postedMessages, sendHost, flushRaf, setHidden } = bootApp();
  document.activeElement = app.dom.searchInput;

  sendHost(
    baseStateUpdate({
      query: "",
      results: [makeFileRow("f1", "a.txt", "C:\\a.txt")],
      force_query_sync: true,
      wake_id: 30,
    })
  );
  flushRaf(5);
  setHidden(true);
  flushRaf(5);
  assert.equal(app.getActiveWakeId(), 0);
  assert.equal(postedMessages.filter((m) => m.type === "wake_metric").length, 0);
});

test("wake state_update never resets active IME composition", () => {
  const { app, document, postedMessages, sendHost, flushRaf } = bootApp();
  document.activeElement = app.dom.searchInput;

  app.dom.searchInput.dispatchEvent({ type: "compositionstart" });
  app.dom.searchInput.value = "zhongw";
  app.dom.searchInput.dispatchEvent({ type: "input", isComposing: true });

  sendHost(
    baseStateUpdate({
      query: "",
      results: [makeFileRow("f1", "ambient.txt", "C:\\ambient.txt")],
      force_query_sync: true,
      wake_id: 40,
    })
  );
  assert.equal(app.dom.searchInput.value, "zhongw");
  assert.equal(app.getQueryGenState().isComposing, true);

  flushRaf(5);
  flushRaf(5);
  const metrics = postedMessages.filter((m) => m.type === "wake_metric");
  assert.equal(metrics.length, 1);
  assert.equal(metrics[0].wake_id, 40);
  assert.equal(metrics[0].input_ready_us, null);
});

test("focus_search_input and wake state_update focus searchInput safely without wiping text or IME", () => {
  const { app, document, sendHost } = bootApp();

  // 1. After wake when focus landed on document.body, focus_search_input focuses searchInput and keeps caret at end.
  app.dom.searchInput.value = "notes";
  let caretRange = null;
  app.dom.searchInput.setSelectionRange = (start, end) => {
    caretRange = [start, end];
  };
  document.activeElement = document.body;
  sendHost({ type: "focus_search_input" });
  assert.equal(document.activeElement, app.dom.searchInput);
  assert.equal(app.dom.searchInput.value, "notes");
  assert.deepEqual(caretRange, [5, 5]);

  // 2. state_update with wake_id > 0 also restores focus from document.body.
  document.activeElement = document.body;
  sendHost(
    baseStateUpdate({
      query: "",
      results: [],
      force_query_sync: true,
      wake_id: 50,
    })
  );
  assert.equal(document.activeElement, app.dom.searchInput);

  // 3. Secondary input focus is respected (never stolen).
  const secondaryInput = document.createElement("INPUT");
  document.activeElement = secondaryInput;
  sendHost({ type: "focus_search_input" });
  assert.equal(document.activeElement, secondaryInput);

  // 4. Active IME composition is never wiped by focus_search_input.
  document.activeElement = app.dom.searchInput;
  app.dom.searchInput.dispatchEvent({ type: "compositionstart" });
  app.dom.searchInput.value = "pinyin";
  sendHost({ type: "focus_search_input" });
  assert.equal(app.dom.searchInput.value, "pinyin");
  assert.equal(app.getQueryGenState().isComposing, true);
});

test("renderIndexStatus shows calm neutral status when file_indexing_enabled is false", () => {
  const { app, sendHost } = bootApp();
  sendHost(
    baseStateUpdate({
      index_status: {
        file_indexing_enabled: false,
        ready: false,
        indexing: false,
        total_items: 0,
        message: null,
        watcher_state: "disabled",
      },
    })
  );
  assert.equal(app.dom.statusDot.classList.contains("is-indexing"), false);
  assert.equal(app.dom.statusDot.classList.contains("is-pending"), false);
  assert.ok(
    app.dom.statusText.textContent.includes("File indexing off") ||
      app.dom.statusText.textContent.includes("文件索引已关闭"),
    `expected neutral file-indexing-off status, got: ${app.dom.statusText.textContent}`
  );
});

test("dirty-gated hot path skips redundant passes on routine typing and preserves virtual DOM on identical rows", () => {
  const { app, postedMessages, typeText, pressKey, sendHost } = bootApp();

  // Seed initial active search inside a folder scope with 2 file rows.
  const scope = [{ path: "C:\\Docs", name: "Docs" }];
  sendHost(
    baseStateUpdate({
      query: "r",
      scope_stack: scope,
      results: [
        makeFileRow("f1", "report-q1.md", "C:\\Docs\\report-q1.md"),
        makeFileRow("f2", "report-q2.md", "C:\\Docs\\report-q2.md"),
      ],
      selected_index: 0,
      query_gen: 0,
      results_gen: 10,
      force_query_sync: true,
    })
  );
  const chipBefore = app.dom.scopeChips.querySelector(".scope-chip");
  assert.ok(chipBefore, "initial scope chip must render");

  // 1. Typing "re" keeps non-empty non-filter mode -> emitQueryChanged does zero redundant pre-IPC DOM renders.
  app.resetHotPathRenderCounts();
  typeText("re");
  const afterInputCounts = app.getHotPathRenderCounts();
  assert.equal(afterInputCounts.headerControls, 0, "headerControls must skip when input mode has not toggled");
  assert.equal(afterInputCounts.pinnedSnippets, 0, "pinnedSnippets must skip when still hidden");
  assert.equal(afterInputCounts.filterHints, 0, "filterHints must skip when query has no filter prefix");

  // 2. Routine results_update for "re" with new file rows only rebuilds results, skipping all 14 unchanged passes.
  app.resetHotPathRenderCounts();
  const rowA = makeFileRow("f2", "report-q2.md", "C:\\Docs\\report-q2.md");
  const rowB = makeFileRow("f3", "review-notes.md", "C:\\Docs\\review-notes.md");
  sendHost({
    type: "results_update",
    query: "re",
    scope_stack: scope,
    results: [rowA, rowB],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 11,
    force_query_sync: false,
  });
  const hotCounts = app.getHotPathRenderCounts();
  assert.equal(hotCounts.results, 1);
  assert.equal(hotCounts.resultsVirtualRebuild, 1);
  for (const skippedKey of [
    "scopeChips",
    "headerControls",
    "contextQuickActions",
    "multiSelectBar",
    "clipboardMultiBar",
    "pinnedSnippets",
    "filterHints",
    "onboardingCard",
    "clipboardDetailPane",
    "aiStreamCard",
    "scriptArgPromptCard",
    "scriptOutputCard",
    "inlinePreview",
    "footer",
  ]) {
    assert.equal(hotCounts[skippedKey], 0, `${skippedKey} must be skipped on unchanged results_update`);
  }
  assert.equal(
    app.dom.scopeChips.querySelector(".scope-chip"),
    chipBefore,
    "unchanged scope chip DOM node must not be torn down on results_update"
  );

  // 3. Subsequent Lane 2 results_update with identical rows skips virtual DOM teardown while updating selection & results_gen.
  const mountedRow0Before = app.dom.resultsList.querySelectorAll(".result-row")[0];
  const mountedRow1Before = app.dom.resultsList.querySelectorAll(".result-row")[1];
  assert.ok(mountedRow0Before && mountedRow1Before);

  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "re",
    scope_stack: scope,
    results: [
      makeFileRow("f2", "report-q2.md", "C:\\Docs\\report-q2.md"),
      makeFileRow("f3", "review-notes.md", "C:\\Docs\\review-notes.md"),
    ],
    selected_index: 1,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 12,
    force_query_sync: false,
  });
  const lane2Counts = app.getHotPathRenderCounts();
  assert.equal(lane2Counts.resultsVirtualRebuild, 0, "identical rows must not rebuild virtual DOM");
  const mountedAfter = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(mountedAfter[0], mountedRow0Before, "row 0 DOM node preserved");
  assert.equal(mountedAfter[1], mountedRow1Before, "row 1 DOM node preserved");
  assert.equal(mountedAfter[0].classList.contains("is-selected"), false);
  assert.equal(mountedAfter[1].classList.contains("is-selected"), true);

  pressKey("Enter");
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 1,
    alternate: false,
    expected_id: "f3",
    results_gen: 12,
  });
});

test("dirty-gated hot path re-renders every banner, toolbar, card, and footer when its state changes", () => {
  const { app, typeText, sendHost } = bootApp();

  // Seed baseline with captured context and pinned snippets in ambient state, while query is active.
  sendHost(
    baseStateUpdate({
      query: "alpha",
      results: [makeFileRow("fa", "alpha.txt", "C:\\alpha.txt")],
      captured_context: { kind: "selection", text: "Hello world", app_name: "Notepad", char_count: 11 },
      pinned_snippets: [{ id: "sn1", alias: "!sig", title: "Signature", content: "Best regards" }],
      query_gen: 0,
      results_gen: 1,
      force_query_sync: true,
    })
  );
  assert.equal(app.dom.contextQuickActions.hidden, true);
  assert.equal(app.dom.pinnedSnippets.hidden, true);
  assert.equal(app.dom.filterHintsStrip.hidden, true);

  // 1. Typing filter token "alpha ext" invalidates filterHints in emitQueryChanged.
  app.resetHotPathRenderCounts();
  typeText("alpha ext");
  assert.equal(app.getHotPathRenderCounts().filterHints, 1);
  assert.equal(app.dom.filterHintsStrip.hidden, false);
  assert.ok(app.dom.filterHintsList.querySelectorAll(".filter-chip").length >= 2);

  // 2. Selecting a file for multi-select shows multiSelectBar, and resetting to empty query + empty results via results_update
  //    clears multiSelectBar while revealing contextQuickActions and pinnedSnippets!
  app.selectFileRange(0, 0);
  assert.equal(app.dom.multiSelectBar.hidden, false);

  sendHost(
    baseStateUpdate({
      query: "alpha",
      results: [makeFileRow("fa", "alpha.txt", "C:\\alpha.txt")],
      captured_context: null,
      pinned_snippets: [{ id: "sn1", alias: "!sig", title: "Signature", content: "Best regards" }],
      query_gen: 1,
      results_gen: 2,
      force_query_sync: true,
    })
  );
  app.selectFileRange(0, 0);
  assert.equal(app.dom.multiSelectBar.hidden, false);

  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 2,
    results_gen: 3,
    force_query_sync: true,
  });
  const emptyResetCounts = app.getHotPathRenderCounts();
  assert.equal(emptyResetCounts.headerControls, 1, "clear button & preview button hide on empty reset");
  assert.equal(emptyResetCounts.multiSelectBar, 1, "multiSelectBar hides when selection auto-clears");
  assert.equal(emptyResetCounts.pinnedSnippets, 1, "pinnedSnippets appears on empty query/results");
  assert.equal(emptyResetCounts.footer, 1, "footer legend switches to empty discover mode");
  assert.equal(app.dom.clearQueryBtn.hidden, true);
  assert.equal(app.dom.multiSelectBar.hidden, true);
  assert.equal(app.dom.pinnedSnippets.hidden, false);

  // 3. Restoring capturedContext via state_update and toggling query via results_update updates contextQuickActions & scopeChips.
  sendHost(
    baseStateUpdate({
      query: "doc",
      results: [makeFileRow("fd", "doc.txt", "C:\\doc.txt")],
      captured_context: { kind: "selection", text: "Translate me", app_name: "Edge", char_count: 12 },
      query_gen: 2,
      results_gen: 4,
      force_query_sync: true,
    })
  );
  assert.equal(app.dom.contextQuickActions.hidden, true);

  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 3,
    results_gen: 5,
    force_query_sync: true,
  });
  assert.equal(app.getHotPathRenderCounts().contextQuickActions, 1);
  assert.equal(app.dom.contextQuickActions.hidden, false);

  // 4. Folder scope + search_diagnostic + show_onboarding + clipboard mode changes on results_update all re-render cleanly.
  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "budget",
    scope_stack: [{ path: "C:\\Finance", name: "Finance" }],
    results: [makeFileRow("fb", "budget.xlsx", "C:\\Finance\\budget.xlsx")],
    selected_index: 0,
    panel_mode: "search",
    search_diagnostic: {
      kind: "scope_restricted",
      title: "部分目录受限",
      detail: "1 处受限",
      action_tab: "index",
    },
    query_gen: 4,
    results_gen: 6,
    force_query_sync: true,
  });
  const scopedCounts = app.getHotPathRenderCounts();
  assert.equal(scopedCounts.scopeChips, 1);
  assert.equal(scopedCounts.headerControls, 1);
  assert.equal(scopedCounts.footer, 1);
  assert.equal(app.dom.scopeChips.hidden, false);
  assert.ok(app.dom.statusText.textContent.includes("部分目录受限"));

  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "search",
    show_onboarding: true,
    query_gen: 5,
    results_gen: 7,
    force_query_sync: true,
  });
  assert.equal(app.getHotPathRenderCounts().onboardingCard, 1);
  assert.equal(app.dom.onboardingCard.hidden, false);

  app.resetHotPathRenderCounts();
  sendHost({
    type: "results_update",
    query: "",
    scope_stack: [],
    results: [{ ...makeFileRow("c1", "Clip 1", "c1"), kind: "clipboard_item" }],
    clipboard_items: [{ id: "c1", kind: "text", text: "Clipboard body", source_app: "Code" }],
    selected_index: 0,
    panel_mode: "clipboard",
    show_onboarding: false,
    query_gen: 6,
    results_gen: 8,
    force_query_sync: true,
  });
  const clipCounts = app.getHotPathRenderCounts();
  assert.equal(clipCounts.onboardingCard, 1);
  assert.equal(clipCounts.clipboardDetailPane, 1);
  assert.equal(clipCounts.footer, 1);
  assert.equal(app.dom.onboardingCard.hidden, true);
  assert.equal(app.dom.clipboardDetailPane.hidden, false);
  assert.equal(app.dom.clipboardDetailText.textContent, "Clipboard body");
});

test("categorized ? command palette renders 5 section headers and Enter/Tab prefills search input", () => {
  const { app, document, postedMessages, sendHost, typeText } = bootApp();

  typeText("?");
  const paletteRows = [
    {
      id: "hint:filter:ext",
      title: "ext: · 按扩展名筛选",
      subtitle: "例：ext:pdf 报告 → 精准定位文档",
      path: "ext:pdf ",
      kind: "command_hint",
      category_badge: "ext:",
      symbol: "command",
      snippet: "搜索与预览",
      has_preview: false,
      highlight_ranges: [],
    },
    {
      id: "hint:win",
      title: "win · 窗口分屏与跨屏管理",
      subtitle: "win 21 → 2:1 分屏 · win swap → 互换双窗 · win rotate → 轮换",
      path: "win 21",
      kind: "command_hint",
      category_badge: "win",
      symbol: "command",
      snippet: "窗口平铺（win）",
      has_preview: false,
      highlight_ranges: [],
    },
    {
      id: "hint:tab",
      title: "tab · 切换已打开的浏览器标签页",
      subtitle: "例：tab github → 免扩展切标签页、复制 Markdown 链接或关闭",
      path: "tab ",
      kind: "command_hint",
      category_badge: "tab",
      symbol: "browser_tab",
      snippet: "浏览器标签页、脚本与快捷链接",
      has_preview: false,
      highlight_ranges: [],
    },
  ];
  sendHost({
    type: "results_update",
    query: "?",
    scope_stack: [],
    results: paletteRows,
    selected_index: 1,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 20,
    force_query_sync: false,
  });

  const headers = app.dom.resultsList.querySelectorAll(".palette-section-header");
  assert.deepEqual(
    headers.map((h) => h.textContent),
    ["搜索与预览", "窗口平铺（win）", "浏览器标签页、脚本与快捷链接"]
  );

  // Pressing Enter on selected `win` command hint prefills #search-input immediately and posts activate.
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "Enter", code: "Enter", bubbles: true });
  assert.equal(app.dom.searchInput.value, "win 21");
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 1,
    alternate: false,
    expected_id: "hint:win",
    results_gen: 20,
  });
});

test("show_quick_tour opens spacious 3-card animated showcase with ArrowLeft/ArrowRight/Escape and Try buttons without mutating onboarding", () => {
  const { app, document, postedMessages, sendHost } = bootApp();

  sendHost({ type: "show_quick_tour" });
  assert.equal(app.dom.onboardingCard.hidden, false);
  assert.equal(app.dom.onboardingCard.classList.contains("is-quick-tour"), true);
  assert.equal(app.state.quickTourOnly, true);
  assert.ok(app.dom.onboardingStepBadge.textContent.includes("1/3"));
  assert.ok(app.dom.onboardingBody.querySelector(".tour-stage--card1"));
  assert.equal(app.dom.onboardingBody.querySelectorAll(".tour-takeaway-tile").length, 3);
  assert.ok(app.dom.onboardingBody.textContent.includes("0.8 ms"));
  assert.ok(app.dom.onboardingBody.textContent.includes("+2"));

  // ArrowRight advances to Card 2 (tiling + tabs + OCR + 90s shield), ArrowRight again to Card 3, ArrowLeft back to Card 2.
  document.dispatchEvent({ type: "keydown", key: "ArrowRight", code: "ArrowRight", bubbles: true });
  assert.ok(app.dom.onboardingStepBadge.textContent.includes("2/3"));
  assert.ok(app.dom.onboardingBody.querySelector(".tour-stage--card2"));
  assert.ok(app.dom.onboardingBody.querySelector(".tour-ocr-beam"));
  assert.ok(app.dom.onboardingBody.textContent.includes("90s"));

  document.dispatchEvent({ type: "keydown", key: "ArrowRight", code: "ArrowRight", bubbles: true });
  assert.ok(app.dom.onboardingStepBadge.textContent.includes("3/3"));
  assert.ok(app.dom.onboardingBody.querySelector(".tour-stage--card3"));
  assert.equal(app.dom.onboardingBody.querySelectorAll(".tour-photo-cell").length, 6);
  assert.ok(app.dom.onboardingBody.textContent.includes("[1] P.12"));

  document.dispatchEvent({ type: "keydown", key: "ArrowLeft", code: "ArrowLeft", bubbles: true });
  assert.ok(app.dom.onboardingStepBadge.textContent.includes("2/3"));

  // Click `win 21` Try button on Card 2 -> hides tour, prefills #search-input, and keeps one-click return bar without complete_onboarding.
  postedMessages.length = 0;
  const chips = app.dom.onboardingBody.querySelectorAll("button");
  const win21Chip = chips.find((b) => b.dataset && b.dataset.tourPrefill === "win 21");
  assert.ok(win21Chip, "expected clickable win 21 Try button on card 2");
  win21Chip.click();

  assert.equal(app.dom.onboardingCard.hidden, true);
  assert.equal(app.dom.onboardingCard.classList.contains("is-quick-tour"), false);
  assert.equal(app.state.quickTourOnly, false);
  assert.equal(app.state.quickTourReturnStep, 1);
  assert.equal(app.dom.quickTourReturnBar.hidden, false);
  assert.equal(app.dom.searchInput.value, "win 21");
  assert.equal(
    postedMessages.some((m) => m.type === "complete_onboarding"),
    false,
    "reopened Quick Tour must never overwrite saved onboarding settings"
  );
  assert.equal(postedMessages.at(-1).type, "query_changed");
  assert.equal(postedMessages.at(-1).query, "win 21");

  // Clicking the return button brings the user straight back to Card 2 (2/3) without re-opening Settings.
  app.dom.quickTourReturnBtn.click();
  assert.equal(app.dom.onboardingCard.hidden, false);
  assert.equal(app.dom.onboardingCard.classList.contains("is-quick-tour"), true);
  assert.equal(app.state.quickTourOnly, true);
  assert.ok(app.dom.onboardingStepBadge.textContent.includes("2/3"));
  assert.equal(app.dom.quickTourReturnBar.hidden, true);

  // Press Escape -> closes cleanly, restores window via dismiss_card, and sends zero complete_onboarding IPC.
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "Escape", code: "Escape", bubbles: true });
  assert.equal(app.dom.onboardingCard.hidden, true);
  assert.equal(app.dom.onboardingCard.classList.contains("is-quick-tour"), false);
  assert.deepEqual(postedMessages, [{ type: "dismiss_card" }]);
});

test("explicit tab query auto-opens browser tab preview split pane and dispatches direct jump & actions", () => {
  const { app, postedMessages, sendHost } = bootApp();

  const tabRows = [
    {
      id: "tab:edge:1:1",
      title: "Surfire/Lumen Repository",
      subtitle: "Microsoft Edge · github.com",
      path: "https://github.com/Surfire/Lumen",
      kind: "browser_tab",
      category_badge: "当前标签页",
      symbol: "browser_tab",
      has_preview: false,
      highlight_ranges: [],
    },
    {
      id: "tab:edge:1:2",
      title: "Bilibili Home",
      subtitle: "Microsoft Edge · bilibili.com",
      path: "https://www.bilibili.com/",
      kind: "browser_tab",
      category_badge: "标签页",
      symbol: "browser_tab",
      has_preview: false,
      highlight_ranges: [],
    },
  ];
  sendHost({
    type: "results_update",
    query: "tab ",
    scope_stack: [],
    results: tabRows,
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 31,
    force_query_sync: false,
  });

  assert.equal(app.dom.browserTabDetailPane.hidden, false);
  assert.equal(app.dom.resultsPane.classList.contains("is-tab-split"), true);
  assert.equal(app.dom.browserTabDetailTitle.textContent, "Surfire/Lumen Repository");
  assert.equal(app.dom.browserTabDetailDomain.textContent, "github.com");
  assert.equal(app.dom.browserTabDetailUrl.textContent, "https://github.com/Surfire/Lumen");
  assert.equal(app.dom.browserTabDetailActive.hidden, false);

  // Clicking the primary preview CTA jumps straight to the selected browser tab.
  postedMessages.length = 0;
  app.dom.browserTabActivateBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "activate",
    index: 0,
    alternate: false,
    expected_id: "tab:edge:1:1",
    results_gen: 31,
  });

  // Secondary buttons copy Markdown link and close tab via existing host context actions.
  postedMessages.length = 0;
  app.dom.browserTabCopyMdBtn.click();
  assert.equal(postedMessages.at(-1).type, "run_context_action");
  assert.equal(postedMessages.at(-1).action_id, "tab_copy_markdown");

  postedMessages.length = 0;
  app.dom.browserTabCloseBtn.click();
  assert.equal(postedMessages.at(-1).type, "run_context_action");
  assert.equal(postedMessages.at(-1).action_id, "tab_close");
});

test("multi-select file drag includes paths while single unselected file drag and img search row drag emit start_file_drag", () => {
  const { app, document, postedMessages, typeText, sendHost } = bootApp();

  typeText("design");
  const f0 = makeFileRow("file:d0", "spec.pdf", "C:\\work\\spec.pdf");
  const f1 = makeFileRow("file:d1", "wireframe.fig", "C:\\work\\wireframe.fig");
  const f2 = makeFileRow("file:d2", "notes.md", "C:\\work\\notes.md");
  sendHost({
    type: "results_update",
    query: "design",
    scope_stack: [],
    results: [f0, f1, f2],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 77,
    force_query_sync: false,
  });

  const rows = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(rows.length, 3);

  // Ctrl+Click row 0 and row 1 to multi-select both files (normal multi-select unaffected).
  rows[0].dispatchEvent({ type: "click", button: 0, ctrlKey: true });
  rows[1].dispatchEvent({ type: "click", button: 0, ctrlKey: true });
  assert.deepEqual(Array.from(app.state.selectedFilePaths), [
    "C:\\work\\spec.pdf",
    "C:\\work\\wireframe.fig",
  ]);

  // Dragging selected row 1 >= 6px sends start_file_drag with paths for the multi-selection.
  postedMessages.length = 0;
  rows[1].dispatchEvent({ type: "pointerdown", button: 0, clientX: 20, clientY: 20 });
  document.dispatchEvent({ type: "pointermove", buttons: 1, clientX: 30, clientY: 20 });
  document.dispatchEvent({ type: "pointerup" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 1,
    expected_id: "file:d1",
    results_gen: 77,
    paths: ["C:\\work\\spec.pdf", "C:\\work\\wireframe.fig"],
  });

  // Dragging unselected row 2 >= 6px drags only row 2 (omits multi-select paths).
  postedMessages.length = 0;
  rows[2].dispatchEvent({ type: "pointerdown", button: 0, clientX: 12, clientY: 12 });
  document.dispatchEvent({ type: "pointermove", buttons: 1, clientX: 24, clientY: 12 });
  document.dispatchEvent({ type: "pointerup" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 2,
    expected_id: "file:d2",
    results_gen: 77,
  });

  // AI image search (`img`) rows attach pendingRowDrag and disable HTML5 <img> URL drag hijack.
  typeText("img sunset");
  const img0 = Object.assign(makeFileRow("img:101", "sunset_beach.jpg", "C:\\photos\\sunset_beach.jpg"), {
    category_badge: "IMG",
    symbol: "image",
    icon_data_uri: "data:image/png;base64,iVBORw0KGgo=",
    has_preview: true,
  });
  const img1 = Object.assign(makeFileRow("img:102", "sunset_mountain.png", "C:\\photos\\sunset_mountain.png"), {
    category_badge: "IMG",
    symbol: "image",
    icon_data_uri: "data:image/png;base64,iVBORw0KGgo=",
    has_preview: true,
  });
  sendHost({
    type: "results_update",
    query: "img sunset",
    scope_stack: [],
    results: [img0, img1],
    selected_index: 0,
    panel_mode: "search",
    query_gen: 2,
    results_gen: 88,
    force_query_sync: false,
  });

  const imgRows = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(imgRows.length, 2);
  const thumb = imgRows[0].querySelector(".row-icon-img");
  assert.ok(thumb);
  assert.equal(thumb.draggable, false);

  postedMessages.length = 0;
  imgRows[0].dispatchEvent({ type: "pointerdown", button: 0, clientX: 15, clientY: 15 });
  document.dispatchEvent({ type: "pointermove", buttons: 1, clientX: 15, clientY: 25 });
  document.dispatchEvent({ type: "pointerup" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 0,
    expected_id: "img:101",
    results_gen: 88,
  });
});

test("Right-Arrow opens context menu only at end of input; Left-Arrow exits submenu first then closes root menu (#174)", () => {
  const { app, document, postedMessages, sendHost } = bootApp();

  const row = makeFileRow("file:1", "Report.pdf", "C:\\Work\\Report.pdf");
  sendHost({
    type: "state_update",
    query: "rep",
    scope_stack: [],
    results: [row],
    selected_index: 0,
    panel_mode: "search",
    overlay: { type: "none" },
    locale: "zh-Hans",
    query_gen: 1,
    results_gen: 1,
    force_query_sync: true,
  });

  // Caret in middle of search input -> ArrowRight moves caret normally, does NOT open context menu.
  document.activeElement = app.dom.searchInput;
  app.dom.searchInput.selectionStart = 1;
  app.dom.searchInput.selectionEnd = 1;
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "ArrowRight", code: "ArrowRight" });
  assert.equal(
    postedMessages.some((m) => m.type === "toggle_context_menu"),
    false,
    "ArrowRight with caret in middle of text must not open context menu"
  );

  // Caret at end of search input -> ArrowRight opens Context Action Menu.
  app.dom.searchInput.selectionStart = 3;
  app.dom.searchInput.selectionEnd = 3;
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "ArrowRight", code: "ArrowRight" });
  assert.deepEqual(postedMessages.at(-1), { type: "toggle_context_menu" });

  // Inside submenu -> ArrowLeft pops back to root menu first.
  sendHost({
    type: "context_menu_update",
    open: true,
    items: [
      { id: "open_in_ai_back", label: "← Back", shortcut: null, destructive: false },
      { id: "open_in_ai:cursor", label: "Cursor", shortcut: null, destructive: false },
    ],
  });
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "ArrowLeft", code: "ArrowLeft" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "run_context_action",
    action_id: "open_in_ai_back",
    path: "C:\\Work\\Report.pdf",
  });

  // Inside root context menu (no submenu back action) -> ArrowLeft closes context menu.
  sendHost({
    type: "context_menu_update",
    open: true,
    items: [
      { id: "locate_in_explorer", label: "Locate in Explorer", shortcut: "Enter", destructive: false },
      { id: "open", label: "Open", shortcut: null, destructive: false },
    ],
  });
  postedMessages.length = 0;
  document.dispatchEvent({ type: "keydown", key: "ArrowLeft", code: "ArrowLeft" });
  assert.deepEqual(postedMessages.at(-1), { type: "toggle_context_menu" });
});

test("Compact panel_layout syncs data-density, CSS variables, virtual row heights, and FAYT unindexed banner (#175 #174)", () => {
  const { app, document, postedMessages, sendHost } = bootApp();

  const rows = Array.from({ length: 12 }, (_, i) =>
    makeFileRow(`file:${i}`, `Doc_${i}.txt`, `D:\\Scratch\\Doc_${i}.txt`)
  );
  sendHost({
    type: "state_update",
    query: "doc",
    scope_stack: [{ path: "D:\\Scratch", name: "Scratch" }],
    results: rows,
    selected_index: 0,
    panel_mode: "search",
    overlay: { type: "none" },
    locale: "zh-Hans",
    query_gen: 1,
    results_gen: 1,
    force_query_sync: true,
    fayt_unindexed_folder: "D:\\Scratch",
    panel_layout: {
      density: "compact",
      custom_width: 600,
      default_width: 600,
      preview_width: 800,
      clipboard_width: 620,
      clipboard_body_height: 270,
      clipboard_preview_pane_width: 280,
      header_height: 46,
      footer_height: 24,
      row_height: 36,
      preview_row_height: 50,
      clipboard_row_height: 36,
      clipboard_image_row_height: 38,
      section_header_height: 24,
      max_visible_rows: 6,
    },
  });

  assert.equal(document.body.dataset.density, "compact");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-header-h"), "46px");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-row-h"), "36px");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-preview-row-h"), "50px");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-cb-row-h"), "36px");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-cb-img-row-h"), "38px");
  assert.equal(document.documentElement.style.getPropertyValue("--lumen-cb-list-max-w"), "340px");

  // Unindexed FAYT banner renders and posts 1-click add_folder_to_index.
  assert.equal(app.dom.faytUnindexedBanner.hidden, false);
  postedMessages.length = 0;
  app.dom.faytAddIndexBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "add_folder_to_index",
    path: "D:\\Scratch",
  });
});
