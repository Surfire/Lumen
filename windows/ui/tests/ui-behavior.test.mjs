import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../../..");
const UI_DIR = path.resolve(__dirname, "..");

function createFakeClassList(el) {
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
  const style = {};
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
    scrollTop: 0,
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
    scrollIntoView() {},
    getBoundingClientRect() {
      return { top: 0, left: 0, right: 640, bottom: 44, width: 640, height: 44 };
    },
    closest() {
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

function createSandbox({ navigatorLanguage = "en-US", preloadLocales = false } = {}) {
  const byId = new Map();
  const postedMessages = [];
  const webviewListeners = [];
  const windowListeners = new Map();
  let rafSeq = 1;
  const rafQueue = new Map();

  const documentElement = createFakeNode("HTML");
  const head = createFakeNode("HEAD");
  const body = createFakeNode("BODY");
  documentElement.appendChild(head);
  documentElement.appendChild(body);

  const document = {
    documentElement,
    head,
    body,
    activeElement: null,
    getElementById(id) {
      if (!byId.has(id)) {
        const tag = id.includes("input") || id.includes("search") ? "INPUT" : "DIV";
        const el = createFakeNode(tag, id);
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
  };

  const locales = {};
  if (preloadLocales) {
    locales.en = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/en.json"), "utf8"));
    locales["zh-Hans"] = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/zh-Hans.json"), "utf8"));
  }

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
      language: navigatorLanguage,
      clipboard: {
        writeText: async () => {},
      },
    },
    location: { hash: "", href: "https://lumen-local.invalid/" },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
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
          postedMessages.push(msg);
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
  function runScript(relPath) {
    const full = path.join(UI_DIR, relPath);
    const code = fs.readFileSync(full, "utf8");
    vm.runInContext(code, ctx, { filename: full });
  }
  function flushRaf() {
    const entries = Array.from(rafQueue.entries());
    rafQueue.clear();
    for (const [, cb] of entries) cb(Date.now());
  }

  return { sandbox, document, postedMessages, runScript, flushRaf, createFakeNode };
}

test("LumenI18n resolves tags, substitutes vars, and never leaks raw agent keys in zh-Hans", async () => {
  const { sandbox, document, runScript, createFakeNode } = createSandbox({
    navigatorLanguage: "zh-CN",
    preloadLocales: true,
  });
  runScript("i18n.js");
  const i18n = sandbox.window.LumenI18n;

  assert.equal(i18n.resolveLocale("zh_CN"), "zh-Hans");
  assert.equal(i18n.resolveLocale("zh-TW"), "zh-Hant");
  assert.equal(i18n.resolveLocale("ja-JP"), "ja");
  assert.equal(i18n.resolveLocale("auto"), "zh-Hans");

  const titleEl = createFakeNode("H1");
  titleEl.setAttribute("data-i18n", "agent.welcome_title");
  const inputEl = createFakeNode("INPUT");
  inputEl.setAttribute("data-i18n-placeholder", "agent.search_sessions");
  document.body.appendChild(titleEl);
  document.body.appendChild(inputEl);

  await i18n.setLocale("zh-Hans");
  assert.equal(document.documentElement.lang, "zh-Hans");
  for (const key of [
    "agent.welcome_title",
    "agent.welcome_subtitle",
    "agent.suggest_inspect",
    "agent.no_sessions",
  ]) {
    const resolved = i18n.tKey(key);
    assert.notEqual(resolved, key, `expected localized value for ${key}`);
    assert.ok(resolved.length > 0);
  }
  assert.equal(titleEl.textContent, i18n.tKey("agent.welcome_title"));
  assert.equal(inputEl.getAttribute("placeholder"), i18n.tKey("agent.search_sessions"));
});

test("agent.js streaming Markdown freezes closed blocks without recreating DOM nodes and respects newline fence boundary", () => {
  const { sandbox, document, postedMessages, runScript } = createSandbox({
    preloadLocales: true,
  });
  runScript("i18n.js");
  runScript("agent.js");

  const {
    splitClosedMarkdownPrefix,
    createStreamingMarkdownCache,
    patchStreamingMarkdown,
    state,
    dom,
  } = sandbox.window.__LUMEN_TEST__.agent;

  // Unclosed fenced code block must stay in activeTail.
  const openFence = splitClosedMarkdownPrefix("```js\nconst a = 1;\n```");
  assert.equal(openFence.consumedLen, 0);
  assert.equal(openFence.activeTail, "```js\nconst a = 1;\n```");

  // Closing fence terminated by newline freezes the whole block.
  const closedFence = splitClosedMarkdownPrefix("```js\nconst a = 1;\n```\nnext");
  assert.equal(closedFence.closedText, "```js\nconst a = 1;\n```\n");
  assert.equal(closedFence.activeTail, "next");

  // Incremental DOM identity: frozen heading & paragraph nodes survive active tail updates.
  const container = document.createElement("div");
  const cache = createStreamingMarkdownCache();
  patchStreamingMarkdown(container, "# Title\n\nFirst para\n\nSecond", cache);
  assert.ok(cache.frozenCount >= 2);
  const frozenHeading = container.childNodes[0];
  const frozenPara = container.childNodes[1];

  patchStreamingMarkdown(container, "# Title\n\nFirst para\n\nSecond token appended", cache);
  assert.strictEqual(container.childNodes[0], frozenHeading);
  assert.strictEqual(container.childNodes[1], frozenPara);

  // Approval buttons post exact decisions and clear pendingApproval.
  postedMessages.length = 0;
  state.pendingApproval = { run_id: "run_1", approval_id: "appr_1", risk: "L1", title: "Edit" };
  dom.btnDeny.click();
  assert.equal(state.pendingApproval, null);
  assert.deepEqual(JSON.parse(JSON.stringify(postedMessages[0])), {
    type: "agent_approve",
    run_id: "run_1",
    approval_id: "appr_1",
    decision: "deny",
    note: null,
  });

  state.pendingApproval = { run_id: "run_2", approval_id: "appr_2", risk: "L1", title: "Edit" };
  dom.btnAllowSession.click();
  assert.deepEqual(JSON.parse(JSON.stringify(postedMessages[1])), {
    type: "agent_approve",
    run_id: "run_2",
    approval_id: "appr_2",
    decision: "allow_session",
    note: null,
  });
});

test("app.js Q&A streaming Markdown freezes closed blocks and RAF schedule flushes cleanly on completion", () => {
  const { sandbox, document, runScript, flushRaf } = createSandbox({
    preloadLocales: true,
  });
  runScript("i18n.js");
  runScript("app.js");

  const { splitClosedQaMarkdownPrefix, scheduleQaMarkdownRender } = sandbox.window.__LUMEN_TEST__.app;

  // Paragraph followed by blank line WITHOUT trailing newline must not freeze early.
  const partial = splitClosedQaMarkdownPrefix("hello\n");
  assert.equal(partial.consumedLen, 0);

  // Fenced block without trailing newline after closing fence stays active.
  const unclosedFence = splitClosedQaMarkdownPrefix("```py\nprint(1)\n```");
  assert.equal(unclosedFence.consumedLen, 0);

  const container = document.createElement("div");
  scheduleQaMarkdownRender(container, "# Summary\n\nBody one\n\nStreaming", true);
  // Coalesced before RAF fires: latest streaming text replaces pending.
  scheduleQaMarkdownRender(container, "# Summary\n\nBody one\n\nStreaming more", true);
  assert.equal(container.childNodes.length, 0);
  flushRaf();
  assert.ok(container.childNodes.length >= 2);
  const frozenNode = container.childNodes[0];

  // Final non-streaming update renders synchronously while preserving frozen prefix node.
  scheduleQaMarkdownRender(container, "# Summary\n\nBody one\n\nStreaming complete.", false);
  assert.strictEqual(container.childNodes[0], frozenNode);
  assert.ok(container.textContent.includes("Streaming complete."));
});

test("app.js selectFileRange selects contiguous files in both directions, skips non-files, deduplicates, and caps at 32", () => {
  const { sandbox, runScript } = createSandbox({ preloadLocales: true });
  runScript("i18n.js");
  runScript("app.js");

  const { selectFileRange, clearSelectedFilePaths, state, dom } = sandbox.window.__LUMEN_TEST__.app;

  state.results = [
    { id: "f0", kind: "file", path: "C:\\docs\\a.md", title: "a.md" },
    { id: "app1", kind: "app", path: "C:\\Apps\\calc.exe", title: "Calc" },
    { id: "f2", kind: "file", path: "C:\\docs\\b.pdf", title: "b.pdf" },
    { id: "f3", kind: "file", path: "C:\\docs\\c.txt", title: "c.txt" },
  ];

  // Reverse selection from index 3 down to 0 skips kind:"app".
  selectFileRange(3, 0);
  assert.deepEqual(Array.from(state.selectedFilePaths), ["C:\\docs\\a.md", "C:\\docs\\b.pdf", "C:\\docs\\c.txt"]);
  assert.equal(dom.resultsList.classList.contains("has-multi-select"), true);

  // Re-selecting overlapping range does not duplicate paths.
  selectFileRange(0, 2);
  assert.deepEqual(Array.from(state.selectedFilePaths), ["C:\\docs\\a.md", "C:\\docs\\b.pdf", "C:\\docs\\c.txt"]);

  clearSelectedFilePaths();
  assert.deepEqual(Array.from(state.selectedFilePaths), []);
  assert.equal(dom.resultsList.classList.contains("has-multi-select"), false);

  // Enforce 32-file cap.
  state.results = Array.from({ length: 40 }, (_, i) => ({
    id: `f${i}`,
    kind: "file",
    path: `C:\\docs\\file_${i}.txt`,
    title: `file_${i}.txt`,
  }));
  selectFileRange(0, 39);
  assert.equal(state.selectedFilePaths.length, 32);
});

test("app.js image search progressive pagination dispatches load_more_images on scroll & ArrowDown, deduplicates, and preserves scrollTop & selectedIndex", () => {
  const { sandbox, document, postedMessages, runScript, flushRaf } = createSandbox({
    preloadLocales: true,
  });
  runScript("i18n.js");
  runScript("app.js");

  const { handleHostMessage, emitQueryChanged, state, dom } = sandbox.window.__LUMEN_TEST__.app;

  function makeImgRows(count) {
    return Array.from({ length: count }, (_, i) => ({
      id: `img:${i}`,
      title: `sunset_${i}.jpg`,
      subtitle: "C:\\Photos",
      path: `C:\\Photos\\sunset_${i}.jpg`,
      kind: "file",
      availability: "local",
      category_badge: "IMG",
      icon_data_uri: null,
      symbol: "image",
      snippet: null,
      has_preview: true,
      highlight_ranges: [],
    }));
  }

  dom.searchInput.value = "img sunset";
  emitQueryChanged();
  postedMessages.length = 0;

  // Initial 48 image hits arrive with has_more_images: true.
  dom.resultsPane.clientHeight = 300;
  dom.resultsPane.scrollHeight = 48 * 44; // 2112px
  handleHostMessage({
    type: "results_update",
    query: "img sunset",
    scope_stack: [],
    results: makeImgRows(48),
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 1,
    has_more_images: true,
  });
  assert.equal(state.hasMoreImages, true);
  assert.equal(state.loadingMoreImages, false);
  assert.equal(dom.resultsPane.scrollTop, 0);

  // 1. Scroll above bottom threshold (scrollHeight - 44 * 4 = 1936; 1500 + 300 = 1800 < 1936) does not trigger.
  dom.resultsPane.scrollTop = 1500;
  dom.resultsPane.dispatchEvent({ type: "scroll" });
  flushRaf();
  assert.equal(
    postedMessages.filter((m) => m.type === "load_more_images").length,
    0,
    "scrolling above threshold must not request more images"
  );

  // 2. Scroll within 4 rows of bottom (1660 + 300 = 1960 >= 1936) dispatches load_more_images once and deduplicates.
  dom.resultsPane.scrollTop = 1660;
  dom.resultsPane.dispatchEvent({ type: "scroll" });
  dom.resultsPane.scrollTop = 1720;
  dom.resultsPane.dispatchEvent({ type: "scroll" });
  flushRaf();

  const scrollLoadMsgs = postedMessages.filter((m) => m.type === "load_more_images");
  assert.equal(scrollLoadMsgs.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(scrollLoadMsgs[0])), {
    type: "load_more_images",
    query: "img sunset",
  });
  assert.equal(state.loadingMoreImages, true);

  // 3. Expanded 96-row page with preserve_scroll: true keeps scrollTop (1720) intact and resets loadingMoreImages.
  dom.resultsPane.scrollHeight = 96 * 44; // 4224px
  handleHostMessage({
    type: "results_update",
    query: "img sunset",
    scope_stack: [],
    results: makeImgRows(96),
    selected_index: 0,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 2,
    has_more_images: true,
    preserve_scroll: true,
  });
  assert.equal(dom.resultsPane.scrollTop, 1720, "preserve_scroll must not snap scrollTop back to 0");
  assert.equal(state.selectedIndex, 0);
  assert.equal(state.hasMoreImages, true);
  assert.equal(state.loadingMoreImages, false);

  // 4. Keyboard ArrowDown into the last 6 rows (index >= 96 - 6 = 90) dispatches load_more_images once (deduped).
  postedMessages.length = 0;
  state.selectedIndex = 88;
  state.navigatedSelection = true;
  state.selectedRowId = "img:88";

  // Move 88 -> 89 (< 90): not yet in last 6 rows.
  document.documentElement.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  assert.equal(state.selectedIndex, 89);
  assert.equal(postedMessages.filter((m) => m.type === "load_more_images").length, 0);

  // Move 89 -> 90 (== 96 - 6): triggers load_more_images; 90 -> 91 is deduplicated while loading.
  document.documentElement.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  document.documentElement.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  assert.equal(state.selectedIndex, 91);
  const keyLoadMsgs = postedMessages.filter((m) => m.type === "load_more_images");
  assert.equal(keyLoadMsgs.length, 1);
  assert.equal(keyLoadMsgs[0].query, "img sunset");

  // Expanded 160-row page with preserve_scroll: true keeps selectedIndex = 91 and scrollTop intact!
  const scrollBefore160 = dom.resultsPane.scrollTop;
  dom.resultsPane.scrollHeight = 160 * 44;
  handleHostMessage({
    type: "results_update",
    query: "img sunset",
    scope_stack: [],
    results: makeImgRows(160),
    selected_index: 91,
    panel_mode: "search",
    query_gen: 1,
    results_gen: 3,
    has_more_images: false,
    preserve_scroll: true,
  });
  assert.equal(state.selectedIndex, 91);
  assert.equal(dom.resultsPane.scrollTop, scrollBefore160);
  assert.equal(state.hasMoreImages, false);
  assert.equal(state.loadingMoreImages, false);

  // 5. has_more_images: false stops any further load_more_images on bottom scroll or ArrowDown.
  postedMessages.length = 0;
  dom.resultsPane.scrollTop = 160 * 44 - 300;
  dom.resultsPane.dispatchEvent({ type: "scroll" });
  state.selectedIndex = 156;
  document.documentElement.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  assert.equal(postedMessages.filter((m) => m.type === "load_more_images").length, 0);

  // 6. Query change clears hasMoreImages and loadingMoreImages immediately.
  state.hasMoreImages = true;
  state.loadingMoreImages = true;
  dom.searchInput.value = "img forest";
  emitQueryChanged();
  assert.equal(state.hasMoreImages, false);
  assert.equal(state.loadingMoreImages, false);
});
