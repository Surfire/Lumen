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
    } else if (part.startsWith("[") && part.endsWith("]")) {
      const attr = part.slice(1, -1).trim();
      if (el.hasAttribute(attr)) return true;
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
    replaceChildren(...items) {
      for (const old of this.childNodes) {
        old.parentNode = null;
      }
      this.childNodes = [];
      this._text = "";
      for (const item of items) {
        if (typeof item === "string") {
          const textNode = createFakeNode("#text");
          textNode._text = item;
          this.appendChild(textNode);
        } else if (item) {
          this.appendChild(item);
        }
      }
    },
    remove() {
      if (!this.parentNode) return;
      const idx = this.parentNode.childNodes.indexOf(this);
      if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
      this.parentNode = null;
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

function createAppSandbox() {
  const byId = new Map();
  const postedMessages = [];
  const docListeners = new Map();
  const windowListeners = new Map();

  const documentElement = createFakeNode("HTML");
  const head = createFakeNode("HEAD");
  const body = createFakeNode("BODY");
  documentElement.appendChild(head);
  documentElement.appendChild(body);

  function ensureById(id) {
    if (!byId.has(id)) {
      const tag = id.includes("textarea")
        ? "TEXTAREA"
        : id.includes("sep") || id.includes("select")
        ? "SELECT"
        : id.includes("input") || id.includes("search")
        ? "INPUT"
        : id.includes("btn")
        ? "BUTTON"
        : "DIV";
      const el = createFakeNode(tag, id);
      if (id === "clipboard-merge-sep") {
        for (const val of ["\n", "\n\n", " ", ", "]) {
          const opt = createFakeNode("OPTION");
          opt.value = val;
          el.appendChild(opt);
        }
        el.value = "\n";
      }
      if (id === "clipboard-filter-pills") {
        for (const filter of ["all", "text", "image", "file", "pinned"]) {
          const pill = createFakeNode("BUTTON", `clipboard-filter-${filter}`);
          pill.className = "clipboard-filter-pill" + (filter === "all" ? " is-active" : "");
          pill.dataset.filter = filter;
          pill.setAttribute("role", "tab");
          pill.setAttribute("data-filter", filter);
          pill.setAttribute("aria-selected", filter === "all" ? "true" : "false");
          el.appendChild(pill);
          byId.set(pill.id, pill);
        }
      }
      body.appendChild(el);
      byId.set(id, el);
    }
    return byId.get(id);
  }

  const document = {
    documentElement,
    head,
    body,
    hidden: false,
    activeElement: null,
    getElementById: ensureById,
    createElement: (tag) => createFakeNode(tag),
    createElementNS: (_ns, tag) => createFakeNode(tag),
    createTextNode(text) {
      const n = createFakeNode("#text");
      n._text = String(text ?? "");
      return n;
    },
    createDocumentFragment: () => createFakeNode("#fragment"),
    querySelector(sel) {
      if (sel.startsWith("#")) {
        const id = sel.slice(1).split(/\s+/)[0];
        return ensureById(id);
      }
      return body.querySelector(sel);
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel),
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = docListeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatchDocEvent(type, ev) {
      const list = (docListeners.get(type) || []).slice();
      const payload = Object.assign({ type, preventDefault() {}, stopPropagation() {} }, ev || {});
      for (const fn of list) fn.call(document, payload);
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
    navigator: { language: "en-US", clipboard: { writeText: async () => {} } },
    location: { hash: "", href: "https://lumen-local.invalid/" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    requestAnimationFrame: (cb) => {
      cb(Date.now());
      return 1;
    },
    cancelAnimationFrame() {},
    chrome: {
      webview: {
        postMessage(msg) {
          postedMessages.push(JSON.parse(JSON.stringify(msg)));
        },
        addEventListener() {},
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
    vm.runInContext(fs.readFileSync(full, "utf8"), ctx, { filename: full });
  }

  return { sandbox, document, postedMessages, runScript };
}

function makeClipboardStateUpdate(items, selectedIndex = 0, extra = {}) {
  return Object.assign(
    {
      type: "state_update",
      query: "clip ",
      scope_stack: [],
      results: items.map((it) => ({
        id: it.id,
        title: it.preview || it.text || it.kind,
        subtitle: it.source_app || it.kind,
        path: it.text || it.file_path || "",
        kind: "clipboard_item",
        availability: "local",
        category_badge: it.kind === "image" ? "IMG" : it.kind === "files" ? "FILES" : "Clipboard",
        icon_data_uri: it.image_data_uri || null,
        symbol: it.kind === "image" ? "image" : it.kind === "files" ? "file" : "clipboard",
        snippet: null,
        has_preview: false,
        highlight_ranges: [],
      })),
      selected_index: selectedIndex,
      panel_mode: "clipboard",
      overlay: { type: "none" },
      file_dialog_banner: null,
      quick_switch_folders: [],
      hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
      default_file_action: "open",
      dark_mode: false,
      locale: "en-US",
      index_status: { ready: true, indexing: false, total_items: 0, message: null },
      clipboard_items: items,
      force_query_sync: true,
    },
    extra
  );
}

test("Clipboard inline edit: Save, Cancel, Escape does not hide launcher, non-text hides Edit", () => {
  const { sandbox, document, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");

  const app = sandbox.window.__LUMEN_TEST__.app;
  const items = [
    { id: "clip-1", kind: "text", preview: "hello world", text: "hello world", pinned: false, captured_at: 1000 },
    { id: "clip-img", kind: "image", preview: "Image", text: null, image_data_uri: "data:image/png;base64,iVBORw0KGgo=", pinned: false, captured_at: 900 },
    { id: "clip-files", kind: "files", preview: "a.pdf", text: null, paths: ["C:\\cloud\\a.pdf"], pinned: false, captured_at: 800 },
  ];

  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  postedMessages.length = 0;

  // Text item shows Edit button.
  assert.equal(app.dom.clipboardEditBtn.hidden, false);
  assert.equal(app.dom.clipboardEditWrap.hidden, true);
  assert.equal(app.dom.clipboardDetailText.hidden, false);

  // Clicking Edit enters inline edit mode with textarea populated.
  app.dom.clipboardEditBtn.click();
  assert.equal(app.state.clipboardEditingId, "clip-1");
  assert.equal(app.dom.clipboardEditWrap.hidden, false);
  assert.equal(app.dom.clipboardDetailText.hidden, true);
  assert.equal(app.dom.clipboardEditTextarea.value, "hello world");

  // Pressing Escape cancels edit mode WITHOUT closing panel or clearing query!
  document.dispatchDocEvent("keydown", { key: "Escape" });
  assert.equal(app.state.clipboardEditingId, null);
  assert.equal(app.dom.clipboardEditWrap.hidden, true);
  assert.equal(app.dom.clipboardDetailText.hidden, false);
  assert.equal(
    postedMessages.some((m) => m.type === "close_panel"),
    false,
    "Escape while editing must NOT close launcher panel"
  );
  assert.equal(app.dom.searchInput.value, "clip ");

  // Re-enter edit, modify text, press Ctrl+Enter -> sends clipboard_edit_text.
  app.dom.clipboardEditBtn.click();
  app.dom.clipboardEditTextarea.value = "updated text body";
  app.dom.clipboardEditTextarea.dispatchEvent({ type: "keydown", key: "Enter", ctrlKey: true });
  assert.equal(app.state.clipboardEditingId, null);
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "clipboard_edit_text",
    id: "clip-1",
    text: "updated text body",
  });

  // Cancel button also cancels cleanly without IPC.
  postedMessages.length = 0;
  app.dom.clipboardEditBtn.click();
  app.dom.clipboardEditTextarea.value = "discarded";
  app.dom.clipboardEditCancelBtn.click();
  assert.equal(app.state.clipboardEditingId, null);
  assert.equal(postedMessages.length, 0);

  // Non-text items (image & files) hide Edit button and refuse startClipboardEdit.
  app.handleHostMessage(makeClipboardStateUpdate(items, 1));
  assert.equal(app.dom.clipboardEditBtn.hidden, true);
  app.startClipboardEdit(items[1]);
  assert.equal(app.state.clipboardEditingId, null);

  app.handleHostMessage(makeClipboardStateUpdate(items, 2));
  assert.equal(app.dom.clipboardEditBtn.hidden, true);
  app.startClipboardEdit(items[2]);
  assert.equal(app.state.clipboardEditingId, null);
});

test("Clipboard multi-select merge preserves order, enforces >=2 text guard, and supports batch delete", () => {
  const { sandbox, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");

  const app = sandbox.window.__LUMEN_TEST__.app;
  const items = [
    { id: "clip-1", kind: "text", preview: "First", text: "First", pinned: false, captured_at: 3000 },
    { id: "clip-img", kind: "image", preview: "Image", text: null, pinned: false, captured_at: 2000 },
    { id: "clip-3", kind: "text", preview: "Third", text: "Third", pinned: false, captured_at: 1000 },
  ];

  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  postedMessages.length = 0;

  assert.equal(app.dom.clipboardMultiBar.hidden, true);

  // Enter multi-select mode.
  app.dom.clipboardSelectModeBtn.click();
  assert.equal(app.state.clipboardMultiSelect, true);
  assert.equal(app.dom.clipboardMultiBar.hidden, false);
  assert.equal(app.dom.clipboardMergeBtn.disabled, true);
  assert.equal(app.dom.clipboardDeleteManyBtn.disabled, true);

  // Select clip-3 first, then clip-img: only 1 text selected -> Merge MUST remain disabled!
  app.toggleClipboardSelectedId("clip-3");
  app.toggleClipboardSelectedId("clip-img");
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-3", "clip-img"]);
  assert.equal(app.dom.clipboardMergeBtn.disabled, true);
  assert.equal(app.dom.clipboardDeleteManyBtn.disabled, false);

  // Select clip-1 -> now 2 text items selected in order [clip-3, clip-1].
  app.toggleClipboardSelectedId("clip-1");
  assert.equal(app.dom.clipboardMergeBtn.disabled, false);

  // Change separator to blank line and click Merge & Copy.
  app.dom.clipboardMergeSep.value = "\n\n";
  app.dom.clipboardMergeSep.dispatchEvent({ type: "change" });
  app.dom.clipboardMergeBtn.click();

  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "clipboard_merge",
    ids: ["clip-3", "clip-1"],
    separator: "\n\n",
    copy_after: true,
  });
  assert.equal(app.state.clipboardMultiSelect, false);
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), []);

  // Batch delete flow.
  postedMessages.length = 0;
  app.dom.clipboardSelectModeBtn.click();
  app.toggleClipboardSelectedId("clip-img");
  app.toggleClipboardSelectedId("clip-1");
  app.dom.clipboardDeleteManyBtn.click();
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "clipboard_delete_many",
    ids: ["clip-img", "clip-1"],
  });
  assert.equal(app.state.clipboardMultiSelect, false);

  // Leaving clipboard mode (user types non-clip query) clears multi-select state cleanly.
  app.dom.clipboardSelectModeBtn.click();
  app.toggleClipboardSelectedId("clip-1");
  app.dom.searchInput.value = "docs";
  app.handleHostMessage(
    makeClipboardStateUpdate([], 0, {
      query: "docs",
      panel_mode: "search",
      results: [],
      clipboard_items: [],
      force_query_sync: false,
    })
  );
  assert.equal(app.state.clipboardMultiSelect, false);
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), []);

  // Re-opening / hiding via host force_query_sync also clears edit & multi-select state cleanly.
  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  app.dom.clipboardEditBtn.click();
  assert.equal(app.state.clipboardEditingId, "clip-1");
  app.handleHostMessage(
    makeClipboardStateUpdate([], 0, {
      query: "",
      panel_mode: "search",
      results: [],
      clipboard_items: [],
      force_query_sync: true,
    })
  );
  assert.equal(app.state.clipboardEditingId, null);
  assert.equal(app.state.clipboardMultiSelect, false);
});

test("Settings UI clipboard hotkey renders status, records shortcut, cancels on Esc, and clears", () => {
  const { sandbox, document, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("settings.js");

  // Trigger DOMContentLoaded to wire Settings events.
  document.dispatchDocEvent("DOMContentLoaded", {});
  const settings = sandbox.window.__LUMEN_TEST__.settings;
  postedMessages.length = 0;

  // 1. Default snapshot (unset) shows "Not set" and disables Clear button.
  settings.handleHostMessage({
    type: "settings_snapshot",
    locale: "en-US",
    theme_mode: "light",
    dark_mode: false,
    hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    clipboard_hotkey_status: null,
    clipboard_enabled: true,
    clipboard_limit: 200,
    clipboard_items: [],
  });
  assert.ok(settings.dom.clipboardHotkeyKeycaps.textContent.includes("Not set"));
  assert.equal(settings.dom.clipboardHotkeyClearBtn.disabled, true);
  assert.equal(settings.dom.clipboardHotkeyConflictBanner.hidden, true);

  // 2. Click Record -> pauses global hotkeys; press Escape -> cancels cleanly.
  settings.dom.clipboardHotkeyRecordBtn.click();
  assert.equal(settings.dom.clipboardHotkeyKeycaps.classList.contains("is-recording"), true);
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_panel_keybinding_recording",
    active: true,
  });

  document.dispatchDocEvent("keydown", { key: "Escape", code: "Escape" });
  assert.equal(settings.dom.clipboardHotkeyKeycaps.classList.contains("is-recording"), false);
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_panel_keybinding_recording",
    active: false,
  });

  // 3. Click Record and press Ctrl+Shift+V -> sends set_clipboard_hotkey.
  postedMessages.length = 0;
  settings.dom.clipboardHotkeyRecordBtn.click();
  document.dispatchDocEvent("keydown", {
    key: "V",
    code: "KeyV",
    ctrlKey: true,
    shiftKey: true,
    altKey: false,
    metaKey: false,
  });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_hotkey",
    shortcut: "Ctrl+Shift+V",
  });

  // 4. Snapshot with active shortcut & conflict renders kbd tokens and conflict banner, enables Clear.
  settings.handleHostMessage({
    type: "settings_snapshot",
    locale: "en-US",
    theme_mode: "light",
    dark_mode: false,
    hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    clipboard_hotkey_status: {
      active: false,
      shortcut: "Ctrl+Shift+V",
      conflict: "Ctrl+Shift+V is already registered by another application",
    },
    clipboard_enabled: true,
    clipboard_limit: 200,
    clipboard_items: [],
  });
  assert.equal(settings.dom.clipboardHotkeyKeycaps.textContent, "CtrlShiftV");
  assert.equal(settings.dom.clipboardHotkeyClearBtn.disabled, false);
  assert.equal(settings.dom.clipboardHotkeyConflictBanner.hidden, false);
  assert.ok(
    settings.dom.clipboardHotkeyConflictBanner.textContent.includes("already registered")
  );

  // 5. Clicking Clear sends set_clipboard_hotkey with null.
  postedMessages.length = 0;
  settings.dom.clipboardHotkeyClearBtn.click();
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_hotkey",
    shortcut: null,
  });
});

test("Clipboard Ctrl+Click deselect normalizes to remaining item and Esc clears multi-select", () => {
  const { sandbox, document, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");

  const app = sandbox.window.__LUMEN_TEST__.app;
  const items = [
    { id: "clip-1", kind: "text", preview: "Alpha", text: "Alpha", pinned: false, captured_at: 3000 },
    { id: "clip-2", kind: "text", preview: "Beta", text: "Beta", pinned: false, captured_at: 2000 },
    { id: "clip-3", kind: "text", preview: "Gamma", text: "Gamma", pinned: false, captured_at: 1000 },
  ];
  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  postedMessages.length = 0;

  const rowNodes = () => app.dom.resultsList.querySelectorAll(".result-row");
  // Ctrl+Click row 2 -> selects [clip-1, clip-3], moves focus to index 2.
  rowNodes()[2].dispatchEvent({ type: "click", ctrlKey: true });
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-1", "clip-3"]);
  assert.equal(app.state.selectedIndex, 2);
  assert.equal(app.dom.clipboardDetailActions.hidden, true);

  // Ctrl+Click row 2 again (deselecting clicked row) -> normalizes to clip-1 at index 0.
  rowNodes()[2].dispatchEvent({ type: "click", ctrlKey: true });
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), []);
  assert.equal(app.state.selectedIndex, 0);
  assert.equal(app.dom.clipboardDetailActions.hidden, false);
  assert.equal(app.dom.clipboardDetailText.textContent, "Alpha");

  // Ctrl+Click row 2 again, then deselect original row 0 -> normalizes to clip-3 at index 2.
  rowNodes()[2].dispatchEvent({ type: "click", ctrlKey: true });
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-1", "clip-3"]);
  rowNodes()[0].dispatchEvent({ type: "click", ctrlKey: true });
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), []);
  assert.equal(app.state.selectedIndex, 2);
  assert.equal(app.dom.clipboardDetailText.textContent, "Gamma");

  // Pressing Enter now activates the remaining item (index 2).
  postedMessages.length = 0;
  document.dispatchDocEvent("keydown", { key: "Enter", code: "Enter" });
  const activate = postedMessages.find((m) => m.type === "activate");
  assert.ok(activate, "Enter after deselect must activate remaining item");
  assert.equal(activate.index, 2);

  // Shift+Down then Esc clears multi-select without closing panel.
  postedMessages.length = 0;
  rowNodes()[0].dispatchEvent({ type: "click" });
  document.dispatchDocEvent("keydown", { key: "ArrowDown", code: "ArrowDown", shiftKey: true });
  assert.equal(app.state.clipboardSelectedIds.length, 2);
  document.dispatchDocEvent("keydown", { key: "Escape", code: "Escape" });
  assert.equal(app.state.clipboardSelectedIds.length, 0);
  assert.equal(
    postedMessages.some((m) => m.type === "close_panel"),
    false,
    "Esc after Shift multi-select must clear selection instead of closing panel"
  );
});

test("Clipboard check-badge updates detail pane in click order, empty multi-select ignores Delete, and modal Delete Cancel preserves selection", () => {
  const { sandbox, document, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");

  const app = sandbox.window.__LUMEN_TEST__.app;
  const items = [
    { id: "clip-1", kind: "text", preview: "First", text: "First", pinned: false, captured_at: 3000 },
    { id: "clip-2", kind: "text", preview: "Second", text: "Second", pinned: false, captured_at: 2000 },
    { id: "clip-3", kind: "text", preview: "Third", text: "Third", pinned: false, captured_at: 1000 },
  ];
  let dialogOpen = false;
  app.dom.deleteDialog.showModal = () => {
    dialogOpen = true;
  };
  app.dom.deleteDialog.close = () => {
    dialogOpen = false;
  };

  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  postedMessages.length = 0;

  // Enter multi-select mode with 0 checked items -> Delete key must be a no-op.
  app.dom.clipboardSelectModeBtn.click();
  assert.equal(app.state.clipboardMultiSelect, true);
  document.dispatchDocEvent("keydown", { key: "Delete", code: "Delete" });
  assert.equal(dialogOpen, false);
  assert.equal(postedMessages.some((m) => m.type === "clipboard_delete_many"), false);

  // Clicking check badges in reverse order (clip-3, then clip-1) updates right detail pane in click order
  // and hides single-item actions while selection.length > 1.
  const badges = () => app.dom.resultsList.querySelectorAll(".clip-check-badge");
  badges()[2].click();
  assert.equal(app.dom.clipboardDetailActions.hidden, false);
  badges()[0].click();
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-3", "clip-1"]);
  assert.equal(app.dom.clipboardDetailActions.hidden, true);
  const previewTexts = app.dom.clipboardDetailText.childNodes.map((n) => n.textContent);
  assert.deepEqual(previewTexts, ["Third", "First"]);

  // Clicking Delete Selected opens modal confirmation; Cancel preserves selection.
  app.dom.clipboardDeleteManyBtn.click();
  assert.equal(dialogOpen, true);
  assert.equal(app.state.clipboardMultiSelect, true);
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-3", "clip-1"]);
  app.dom.deleteCancel.click();
  assert.equal(dialogOpen, false);
  assert.equal(app.state.clipboardMultiSelect, true);
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), ["clip-3", "clip-1"]);
  assert.equal(postedMessages.some((m) => m.type === "clipboard_delete_many"), false);

  // Re-open Delete Selected and confirm -> posts clipboard_delete_many and exits multi-select.
  app.dom.clipboardDeleteManyBtn.click();
  assert.equal(dialogOpen, true);
  app.dom.deleteAccept.click();
  assert.equal(dialogOpen, false);
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "clipboard_delete_many",
    ids: ["clip-3", "clip-1"],
  });
  assert.equal(app.state.clipboardMultiSelect, false);
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), []);
});

test("clipboard detail pane exposes offline OCR button on image clips and expiring badge on unpinned sensitive clips", () => {
  const { sandbox, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");
  const app = sandbox.window.__LUMEN_TEST__.app;
  const items = [
    {
      id: "clip-img",
      kind: "image",
      preview: "Screenshot 1280×720",
      image_data_uri: "data:image/png;base64,iVBORw0KGgo=",
      pinned: false,
      captured_at: 4000,
    },
    {
      id: "clip-otp",
      kind: "text",
      preview: "Code 849201",
      text: "849201",
      pinned: false,
      expires_at_ms: 1700090000000,
      captured_at: 3000,
    },
    {
      id: "clip-pinned-key",
      kind: "text",
      preview: "sk-proj-pinned",
      text: "sk-proj-pinned",
      pinned: true,
      expires_at_ms: 1700090000000,
      captured_at: 2000,
    },
  ];

  // 1. Image clip selected: OCR button visible, expiring badge hidden, click posts clipboard_action ocr.
  app.handleHostMessage(makeClipboardStateUpdate(items, 0));
  assert.equal(app.dom.clipboardOcrBtn.hidden, false);
  assert.equal(app.dom.clipboardDetailExpiring.hidden, true);
  postedMessages.length = 0;
  app.dom.clipboardOcrBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "clipboard_action",
    action: "ocr",
    id: "clip-img",
  });

  // 2. Unpinned sensitive text clip selected: OCR button hidden, expiring badge visible in both row & detail pane.
  app.handleHostMessage(makeClipboardStateUpdate(items, 1));
  assert.equal(app.dom.clipboardOcrBtn.hidden, true);
  assert.equal(app.dom.clipboardDetailExpiring.hidden, false);
  assert.equal(app.dom.clipboardDetailExpiring.textContent, "Auto-expires");
  const expiringRowBadges = app.dom.resultsList.querySelectorAll(".row-badge--expiring");
  assert.equal(expiringRowBadges.length, 1);

  // Switch locale to zh-CN -> expiring badge localizes cleanly.
  app.handleHostMessage(Object.assign(makeClipboardStateUpdate(items, 1), { locale: "zh-CN" }));
  assert.equal(app.dom.clipboardDetailExpiring.textContent, "敏感 · 自动过期");

  // 3. Pinned clip selected: expiring badge is strictly suppressed.
  app.handleHostMessage(makeClipboardStateUpdate(items, 2));
  assert.equal(app.dom.clipboardDetailExpiring.hidden, true);
});

test("clipboard image and files rows emit start_file_drag (single & multi-select) while text clips do not drag", () => {
  const { sandbox, document, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");
  const app = sandbox.window.__LUMEN_TEST__.app;

  const items = [
    {
      id: "clip-text",
      kind: "text",
      preview: "Meeting notes",
      text: "Meeting notes",
      pinned: false,
      captured_at: 4000,
    },
    {
      id: "clip-img",
      kind: "image",
      preview: "Screenshot 1920×1080",
      file_path: "C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-img.png",
      image_data_uri: "data:image/png;base64,iVBORw0KGgo=",
      pinned: false,
      captured_at: 3000,
    },
    {
      id: "clip-files",
      kind: "files",
      preview: "2 files",
      paths: ["C:\\Docs\\deck.pptx", "C:\\Docs\\chart.png"],
      file_path: "C:\\Docs\\deck.pptx",
      pinned: false,
      captured_at: 2000,
    },
  ];

  app.handleHostMessage(makeClipboardStateUpdate(items, 0, { results_gen: 12 }));
  postedMessages.length = 0;

  const rowNodes = () => app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(rowNodes().length, 3);

  // 1. Plain text clip row must NOT start a file drag.
  rowNodes()[0].dispatchEvent({ type: "pointerdown", button: 0, clientX: 10, clientY: 10 });
  document.dispatchDocEvent("pointermove", { buttons: 1, clientX: 25, clientY: 10 });
  document.dispatchDocEvent("pointerup", {});
  assert.equal(postedMessages.some((m) => m.type === "start_file_drag"), false);

  // 2. Single clipboard image row drag >= 6px emits start_file_drag with persisted PNG path.
  rowNodes()[1].dispatchEvent({ type: "pointerdown", button: 0, clientX: 10, clientY: 10 });
  document.dispatchDocEvent("pointermove", { buttons: 1, clientX: 22, clientY: 10 });
  document.dispatchDocEvent("pointerup", {});
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 1,
    expected_id: "clip-img",
    results_gen: 12,
    paths: ["C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-img.png"],
  });

  // 3. Single clipboard files row drag >= 6px emits start_file_drag with all copied file paths.
  postedMessages.length = 0;
  rowNodes()[2].dispatchEvent({ type: "pointerdown", button: 0, clientX: 10, clientY: 10 });
  document.dispatchDocEvent("pointermove", { buttons: 1, clientX: 10, clientY: 20 });
  document.dispatchDocEvent("pointerup", {});
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 2,
    expected_id: "clip-files",
    results_gen: 12,
    paths: ["C:\\Docs\\deck.pptx", "C:\\Docs\\chart.png"],
  });

  // 4. Clipboard multi-select mode: normal checkbox clicks (< 6px) toggle selection, while drag >= 6px
  // on a selected row drags all selected image + file clip paths together (skipping text clips).
  app.dom.clipboardSelectModeBtn.click();
  assert.equal(app.state.clipboardMultiSelect, true);
  const checkBadges = () => app.dom.resultsList.querySelectorAll(".clip-check-badge");
  checkBadges()[0].click(); // text clip
  checkBadges()[1].click(); // image clip
  checkBadges()[2].click(); // files clip
  assert.deepEqual(Array.from(app.state.clipboardSelectedIds), [
    "clip-text",
    "clip-img",
    "clip-files",
  ]);

  postedMessages.length = 0;
  rowNodes()[1].dispatchEvent({ type: "pointerdown", button: 0, clientX: 30, clientY: 30 });
  document.dispatchDocEvent("pointermove", { buttons: 1, clientX: 42, clientY: 30 });
  document.dispatchDocEvent("pointerup", {});
  assert.deepEqual(postedMessages.at(-1), {
    type: "start_file_drag",
    index: 1,
    expected_id: "clip-img",
    results_gen: 12,
    paths: [
      "C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-img.png",
      "C:\\Docs\\deck.pptx",
      "C:\\Docs\\chart.png",
    ],
  });
});

test("clipboard rows render leading source app icon + inline image thumbnail and 16px detail source icon (#173)", () => {
  const { sandbox, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");
  const app = sandbox.window.__LUMEN_TEST__.app;

  const textItem = {
    id: "clip-src-text",
    kind: "text",
    preview: "hello from VS Code",
    text: "hello from VS Code",
    source_app: "Code",
    source_app_icon: "https://lumen-local.invalid/icon/code-exe",
    pinned: false,
    captured_at: 1760000000000,
    paths: [],
  };
  const imgItem = {
    id: "clip-src-img",
    kind: "image",
    preview: "Image",
    file_path: "C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-src-img.png",
    image_data_uri: "https://lumen-local.invalid/res/cb-clip-src-img",
    source_app: "SnippingTool",
    source_app_icon: "https://lumen-local.invalid/icon/snippingtool-exe",
    pinned: false,
    captured_at: 1760000001000,
    paths: [],
  };

  app.handleHostMessage(makeClipboardStateUpdate([textItem, imgItem], 0, { locale: "en-US" }));

  const rows = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(rows.length, 2);

  // Text row has leading source app icon with tooltip and no inline image thumbnail.
  const textIconWrap = rows[0].querySelector(".row-icon--cb-source");
  assert.ok(textIconWrap);
  assert.equal(textIconWrap.title, "Code");
  const textSrcImg = textIconWrap.querySelector(".row-icon-img--cb-source");
  assert.ok(textSrcImg);
  assert.equal(textSrcImg.src, "https://lumen-local.invalid/icon/code-exe");
  assert.equal(rows[0].querySelector(".cb-row-inline-thumb"), null);

  // Detail preview header shows 16px source app icon beside source label.
  assert.equal(app.dom.clipboardDetailSourceIcon.hidden, false);
  assert.equal(
    app.dom.clipboardDetailSourceIcon.src,
    "https://lumen-local.invalid/icon/code-exe"
  );
  assert.equal(app.dom.clipboardDetailSource.textContent, "Code");

  // Image row renders BOTH leading source app icon AND compact rounded inline image thumbnail.
  const imgIconWrap = rows[1].querySelector(".row-icon--cb-source");
  assert.ok(imgIconWrap);
  assert.equal(imgIconWrap.title, "SnippingTool");
  assert.equal(
    imgIconWrap.querySelector(".row-icon-img--cb-source").src,
    "https://lumen-local.invalid/icon/snippingtool-exe"
  );
  const inlineThumb = rows[1].querySelector(".cb-row-inline-thumb-img");
  assert.ok(inlineThumb);
  assert.equal(inlineThumb.src, "https://lumen-local.invalid/res/cb-clip-src-img");
});

test("v0.17.0 clipboard filter bar visibility, pill click, Tab/Shift+Tab cycling, match badges, and OCR detail block", () => {
  const { sandbox, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");
  const app = sandbox.window.__LUMEN_TEST__.app;
  // Mount pills inside filter bar so delegated click & querySelectorAll match index.html structure.
  app.dom.clipboardFilterBar.appendChild(app.dom.clipboardFilterPills);

  // 1. Filter bar stays hidden in normal search mode.
  app.handleHostMessage({
    type: "state_update",
    query: "budget",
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
    locale: "zh-CN",
    index_status: { ready: true, indexing: false, total_items: 1, message: null },
    clipboard_items: [],
    force_query_sync: true,
    query_gen: 1,
    results_gen: 1,
  });
  assert.equal(app.dom.clipboardFilterBar.hidden, true);

  // 2. Entering clipboard mode shows filter bar with localized labels and active pill.
  const bodyItem = {
    id: "clip-body-1",
    kind: "text",
    preview: "Long contract summary…",
    text: "Long contract summary containing aurora settlement terms",
    source_app: "Word",
    pinned: false,
    captured_at: 1760000000000,
    paths: [],
    match_kind: "body",
    match_excerpt: "…containing aurora settlement terms…",
  };
  const ocrImgItem = {
    id: "clip-ocr-2",
    kind: "image",
    preview: "Image",
    file_path: "C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-ocr-2.png",
    image_data_uri: "https://lumen-local.invalid/res/cb-clip-ocr-2",
    source_app: "SnippingTool",
    pinned: false,
    captured_at: 1760000001000,
    paths: [],
    ocr_text: "发票号码 2026-8848",
    match_kind: "ocr",
    match_excerpt: "发票号码 2026-8848",
  };
  const semanticItem = {
    id: "clip-sem-3",
    kind: "text",
    preview: "Architecture review notes",
    text: "Architecture review notes",
    source_app: "Notion",
    pinned: true,
    captured_at: 1760000002000,
    paths: [],
    match_kind: "semantic_text",
  };

  app.handleHostMessage(
    Object.assign(makeClipboardStateUpdate([bodyItem, ocrImgItem, semanticItem], 0, { locale: "zh-CN" }), {
      clipboard_filter: "all",
    })
  );
  assert.equal(app.dom.clipboardFilterBar.hidden, false);
  const pills = app.dom.clipboardFilterPills.querySelectorAll(".clipboard-filter-pill");
  assert.equal(pills.length, 5);
  assert.equal(pills[0].getAttribute("aria-selected"), "true");
  assert.equal(pills[0].textContent, "全部");
  assert.equal(pills[2].textContent, "图片");

  // 3. Match-source badges & excerpt render on rows.
  const rows = app.dom.resultsList.querySelectorAll(".result-row");
  assert.equal(rows.length, 3);
  assert.equal(rows[0].querySelector(".row-badge--match-body").textContent, "正文");
  assert.equal(
    rows[0].querySelector(".row-snippet--clipboard").textContent,
    "…containing aurora settlement terms…"
  );
  assert.equal(rows[1].querySelector(".row-badge--match-ocr").textContent, "图内文字");
  assert.equal(rows[2].querySelector(".row-badge--match-semantic").textContent, "语义");

  // 4. Detail pane shows excerpt on row 0 and OCR recognized text block + copy button on image row 1.
  assert.equal(app.dom.clipboardDetailMatchExcerpt.hidden, false);
  assert.equal(
    app.dom.clipboardDetailMatchExcerpt.textContent,
    "…containing aurora settlement terms…"
  );
  assert.equal(app.dom.clipboardDetailOcrBlock.hidden, true);

  app.handleHostMessage({ type: "selection_update", selected_index: 1 });
  assert.equal(app.dom.clipboardDetailOcrBlock.hidden, false);
  assert.equal(app.dom.clipboardDetailOcrText.textContent, "发票号码 2026-8848");
  postedMessages.length = 0;
  app.dom.clipboardDetailOcrCopyBtn.dispatchEvent({ type: "click" });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "copy_text",
    text: "发票号码 2026-8848",
  });

  // 5. Clicking a filter pill sends set_clipboard_filter and updates aria-selected.
  postedMessages.length = 0;
  app.dom.clipboardFilterBar.dispatchEvent({ type: "click", target: pills[2] });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "image",
  });
  assert.equal(pills[2].getAttribute("aria-selected"), "true");
  assert.equal(pills[0].getAttribute("aria-selected"), "false");

  // 6. Tab cycles forward (image -> file -> pinned -> all) and Shift+Tab reverses (all -> pinned).
  postedMessages.length = 0;
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "file",
  });
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "pinned",
  });
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "all",
  });
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: true });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "pinned",
  });

  // 7. Filter bar remains visible even when a filter returns 0 results so user is never trapped.
  app.handleHostMessage({
    type: "results_update",
    query: "",
    scope_stack: [],
    results: [],
    selected_index: 0,
    panel_mode: "clipboard",
    clipboard_items: [],
    clipboard_filter: "image",
    query_gen: 1,
    results_gen: 5,
  });
  assert.equal(app.dom.clipboardFilterBar.hidden, false);
  assert.equal(pills[2].getAttribute("aria-selected"), "true");
});

test("v0.17.0-rc.2 clipboard Tab filter hints bar, dual-mode Tab, recent apps, and indexing progress pill", () => {
  const { sandbox, postedMessages, runScript } = createAppSandbox();
  runScript("i18n.js");
  runScript("keybindings.js");
  runScript("app.js");
  const app = sandbox.window.__LUMEN_TEST__.app;
  app.dom.clipboardFilterBar.appendChild(app.dom.clipboardFilterPills);
  app.dom.clipboardFilterBar.appendChild(app.dom.clipboardIndexingStatus);

  const sampleClip = {
    id: "clip-hint-1",
    kind: "image",
    preview: "Image",
    file_path: "C:\\Users\\alice\\AppData\\Local\\Lumen\\clipboard-media\\clip-hint-1.png",
    source_app: "WeChat",
    pinned: false,
    captured_at: 1760000000000,
    paths: [],
  };

  // Enter clipboard mode with recent apps and active indexing status pill.
  app.handleHostMessage(
    Object.assign(makeClipboardStateUpdate([sampleClip], 0, { locale: "zh-CN", query: "cb " }), {
      clipboard_filter: "all",
      clipboard_recent_apps: ["WeChat", "Code", "Chrome"],
      clipboard_indexing_status: "语义索引 12/43…",
    })
  );
  assert.equal(app.dom.clipboardIndexingStatus.hidden, false);
  assert.equal(app.dom.clipboardIndexingStatus.textContent, "语义索引 12/43…");

  const typeQuery = (val) => {
    app.dom.searchInput.value = val;
    app.dom.searchInput.dispatchEvent({ type: "input" });
  };
  const visibleChipCodes = () =>
    app.dom.filterHintsList
      .querySelectorAll(".filter-chip-code")
      .map((el) => el.textContent);

  // 1. `cb k` shows kind: + kind:image/text/file/pin in #filter-hints-strip with Tab badge.
  typeQuery("cb k");
  assert.equal(app.dom.filterHintsStrip.hidden, false);
  assert.deepEqual(visibleChipCodes(), [
    "kind:",
    "kind:image",
    "kind:text",
    "kind:file",
    "kind:pin",
  ]);
  assert.equal(
    app.dom.filterHintsList.querySelector(".filter-chip-kbd").textContent,
    "Tab"
  );

  // 2. `cb s`, `cb ti`, `cb a` (with recent apps!), and `cb img` show expected suggestions.
  typeQuery("cb s");
  assert.deepEqual(visibleChipCodes(), [
    "size:",
    "size:>100kb",
    "size:>1mb",
    "size:<10kb",
  ]);

  typeQuery("cb ti");
  assert.deepEqual(visibleChipCodes(), [
    "time:",
    "time:today",
    "time:7d",
    "time:30d",
    "time:desc",
    "time:asc",
  ]);

  typeQuery("cb a");
  assert.deepEqual(visibleChipCodes(), [
    "app:",
    "app:WeChat",
    "app:Code",
    "app:Chrome",
  ]);

  typeQuery("cb img");
  assert.deepEqual(visibleChipCodes(), ["kind:image"]);

  // 3. Pressing Tab when hints are visible completes `cb kind:` instead of cycling pill bar!
  typeQuery("cb k");
  postedMessages.length = 0;
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.equal(app.dom.searchInput.value, "cb kind:");
  assert.ok(
    !postedMessages.some((m) => m.type === "set_clipboard_filter"),
    "Tab with active filter hint must NOT cycle clipboard filter pills"
  );
  assert.equal(postedMessages[postedMessages.length - 1].type, "query_changed");
  assert.equal(postedMessages[postedMessages.length - 1].query, "cb kind:");

  // Second Tab completes `cb kind:image ` preserving `cb ` prefix.
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.equal(app.dom.searchInput.value, "cb kind:image ");
  assert.equal(app.dom.filterHintsStrip.hidden, true);

  // 4. Pressing Tab when NO hints are visible cycles clipboard filter pills (`all -> text`),
  //    and Shift+Tab ALWAYS cycles backwards (`text -> all`) even when hints are visible!
  postedMessages.length = 0;
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: false });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "text",
  });

  typeQuery("剪贴板 k");
  assert.equal(app.dom.filterHintsStrip.hidden, false);
  postedMessages.length = 0;
  sandbox.document.dispatchDocEvent("keydown", { key: "Tab", shiftKey: true });
  assert.deepEqual(postedMessages[postedMessages.length - 1], {
    type: "set_clipboard_filter",
    filter: "all",
  });

  // 5. `#clipboard-indexing-status` hides cleanly when clipboard_indexing_status becomes null/absent.
  app.handleHostMessage({
    type: "results_update",
    query: "cb ",
    scope_stack: [],
    results: [
      {
        id: sampleClip.id,
        kind: "clipboard_item",
        title: "Image",
        subtitle: "WeChat",
      },
    ],
    selected_index: 0,
    panel_mode: "clipboard",
    clipboard_items: [sampleClip],
    clipboard_filter: "all",
    clipboard_recent_apps: ["WeChat"],
    clipboard_indexing_status: null,
    query_gen: 10,
    results_gen: 10,
  });
  assert.equal(app.dom.clipboardIndexingStatus.hidden, true);
  assert.equal(app.dom.clipboardIndexingStatus.textContent, "");

  // 6. Bare Backspace after navigating clipboard rows NEVER opens delete confirmation;
  //    only Forward Delete (`Delete`) triggers clip deletion.
  app.dom.deleteDialog.showModal = () => {
    app.dom.deleteDialog.open = true;
  };
  app.dom.deleteDialog.close = () => {
    app.dom.deleteDialog.open = false;
  };
  app.dom.deleteDialog.open = false;
  typeQuery("cb img");
  sandbox.document.dispatchDocEvent("keydown", { key: "ArrowDown" });
  sandbox.document.dispatchDocEvent("keydown", { key: "Backspace", code: "Backspace" });
  assert.equal(
    app.dom.deleteDialog.open,
    false,
    "Backspace while browsing clipboard must edit search input, not prompt to delete clip"
  );
  sandbox.document.dispatchDocEvent("keydown", { key: "Delete", code: "Delete" });
  assert.equal(
    app.dom.deleteDialog.open,
    true,
    "Forward Delete (Del) must prompt to delete the selected clip"
  );
});
