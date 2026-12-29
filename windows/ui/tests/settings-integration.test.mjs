import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../../..");
const UI_DIR = path.resolve(__dirname, "..");

const VOID_TAGS = new Set([
  "AREA",
  "BASE",
  "BR",
  "COL",
  "EMBED",
  "HR",
  "IMG",
  "INPUT",
  "LINK",
  "META",
  "PARAM",
  "SOURCE",
  "TRACK",
  "WBR",
]);

function createClassList(onChange) {
  const set = new Set();
  return {
    add(...names) {
      for (const n of names) if (n) set.add(String(n));
      onChange?.();
    },
    remove(...names) {
      for (const n of names) set.delete(String(n));
      onChange?.();
    },
    toggle(name, force) {
      const key = String(name);
      let next;
      if (force === undefined) {
        if (set.has(key)) {
          set.delete(key);
          next = false;
        } else {
          set.add(key);
          next = true;
        }
      } else if (force) {
        set.add(key);
        next = true;
      } else {
        set.delete(key);
        next = false;
      }
      onChange?.();
      return next;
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

function decodeHtmlEntities(raw) {
  return String(raw)
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'");
}

function dataAttrToCamel(name) {
  return name
    .slice(5)
    .replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
}

function matchesSimpleSelector(el, part) {
  if (!el || el.nodeType !== 1) return false;
  let rest = part.trim();
  if (!rest) return false;

  // Match optional leading tag name
  const tagMatch = rest.match(/^[a-zA-Z][a-zA-Z0-9-]*/);
  if (tagMatch) {
    if (el.tagName !== tagMatch[0].toUpperCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }

  // Match remaining #id, .class, [attr] / [attr="val"] tokens
  const tokenRe = /(#[a-zA-Z0-9_-]+)|(\.[a-zA-Z0-9_-]+)|(\[([^\]]+)\])/g;
  let consumed = 0;
  let m;
  while ((m = tokenRe.exec(rest)) !== null) {
    if (m.index !== consumed) return false;
    consumed = tokenRe.lastIndex;
    if (m[1]) {
      if (el.id !== m[1].slice(1)) return false;
    } else if (m[2]) {
      if (!el.classList.contains(m[2].slice(1))) return false;
    } else if (m[4]) {
      const expr = m[4].trim();
      const eq = expr.indexOf("=");
      if (eq < 0) {
        if (!el.hasAttribute(expr)) return false;
      } else {
        const attrName = expr.slice(0, eq).trim();
        const expected = expr
          .slice(eq + 1)
          .trim()
          .replace(/^["']|["']$/g, "");
        if (el.getAttribute(attrName) !== expected) return false;
      }
    }
  }
  return consumed === rest.length;
}

function matchesSelector(el, selector) {
  const groups = String(selector || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  for (const group of groups) {
    // Support simple descendant selectors like ".tab-panel.active" or "section .foo"
    const chain = group.split(/\s+/).filter(Boolean);
    if (chain.length === 1) {
      if (matchesSimpleSelector(el, chain[0])) return true;
    } else if (chain.length > 1) {
      if (!matchesSimpleSelector(el, chain[chain.length - 1])) continue;
      let cur = el.parentNode;
      let idx = chain.length - 2;
      while (cur && idx >= 0) {
        if (matchesSimpleSelector(cur, chain[idx])) idx -= 1;
        cur = cur.parentNode;
      }
      if (idx < 0) return true;
    }
  }
  return false;
}

function createFakeNode(tagName, ownerDoc) {
  const listeners = new Map();
  const attrs = new Map();
  const style = {};
  const node = {
    nodeType: tagName === "#text" ? 3 : tagName === "#fragment" ? 11 : 1,
    tagName: String(tagName || "DIV").toUpperCase(),
    id: "",
    dataset: {},
    style,
    hidden: false,
    disabled: false,
    checked: false,
    open: false,
    value: "",
    title: "",
    placeholder: "",
    type: "",
    name: "",
    src: "",
    href: "",
    lang: "",
    selectionStart: 0,
    selectionEnd: 0,
    scrollTop: 0,
    scrollLeft: 0,
    scrollWidth: 0,
    scrollHeight: 0,
    clientHeight: 600,
    offsetHeight: 36,
    parentNode: null,
    childNodes: [],
    _text: "",
    _focusedCount: 0,
    _scrolledCount: 0,
    classList: createClassList(),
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
    get options() {
      return this.querySelectorAll("option");
    },
    get textContent() {
      if (this.nodeType === 3) return this._text;
      if (this.childNodes.length === 0) return this._text;
      return this.childNodes.map((c) => c.textContent).join("");
    },
    set textContent(val) {
      for (const c of this.childNodes) c.parentNode = null;
      this.childNodes = [];
      this._text = String(val ?? "");
    },
    get nodeValue() {
      return this._text;
    },
    set nodeValue(val) {
      this._text = String(val ?? "");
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
    removeChild(child) {
      const idx = this.childNodes.indexOf(child);
      if (idx >= 0) {
        this.childNodes.splice(idx, 1);
        child.parentNode = null;
      }
      return child;
    },
    remove() {
      if (!this.parentNode) return;
      this.parentNode.removeChild(this);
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
      else if (key === "id") {
        this.id = val;
        if (ownerDoc && val) ownerDoc._byId.set(val, this);
      } else if (key === "hidden") this.hidden = true;
      else if (key === "disabled") this.disabled = true;
      else if (key === "checked") this.checked = true;
      else if (key === "open") this.open = true;
      else if (key === "value") this.value = val;
      else if (key === "title") this.title = val;
      else if (key === "placeholder") this.placeholder = val;
      else if (key === "type") this.type = val;
      else if (key === "name") this.name = val;
      else if (key.startsWith("data-")) {
        this.dataset[dataAttrToCamel(key)] = val;
      }
    },
    getAttribute(k) {
      const key = String(k);
      if (key === "class") return this.className;
      if (key === "id") return this.id || null;
      return attrs.has(key) ? attrs.get(key) : null;
    },
    removeAttribute(k) {
      const key = String(k);
      attrs.delete(key);
      if (key === "hidden") this.hidden = false;
      if (key === "disabled") this.disabled = false;
      if (key === "open") this.open = false;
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
      let stopped = false;
      const origStop = ev.stopPropagation;
      ev.stopPropagation = () => {
        stopped = true;
        origStop.call(ev);
      };
      let cur = this;
      while (cur) {
        ev.currentTarget = cur;
        const list = (cur._listeners.get(ev.type) || []).slice();
        for (const fn of list) fn.call(cur, ev);
        if (stopped || !ev.bubbles) break;
        cur = cur.parentNode;
      }
      return true;
    },
    click() {
      this.dispatchEvent({ type: "click", bubbles: true });
    },
    focus() {
      this._focusedCount += 1;
      if (ownerDoc) ownerDoc.activeElement = this;
    },
    blur() {
      if (ownerDoc && ownerDoc.activeElement === this) {
        ownerDoc.activeElement = null;
      }
    },
    select() {},
    scrollIntoView() {
      this._scrolledCount += 1;
    },
    contains(other) {
      let cur = other;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    },
    getBoundingClientRect() {
      return { top: 80, left: 260, right: 280, bottom: 100, width: 20, height: 20 };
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
    _listeners: listeners,
  };
  return node;
}

/**
 * Parses the real `windows/ui/settings.html` body into our lightweight DOM tree
 * so `settings.js` runs against genuine markup, IDs, data-i18n attributes, and `.help-btn` nodes.
 */
function parseHtmlIntoBody(html, body, ownerDoc) {
  const bodyMatch = html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
  const content = (bodyMatch ? bodyMatch[1] : html)
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<script[\s\S]*?<\/script>/gi, "");

  const stack = [body];
  const tokenRe = /<\/([a-zA-Z][a-zA-Z0-9-]*)\s*>|<([a-zA-Z][a-zA-Z0-9-]*)([^>]*?)(\/?)>|([^<]+)/g;
  let m;
  while ((m = tokenRe.exec(content)) !== null) {
    if (m[1]) {
      const closing = m[1].toUpperCase();
      for (let i = stack.length - 1; i > 0; i--) {
        if (stack[i].tagName === closing) {
          stack.length = i;
          break;
        }
      }
    } else if (m[2]) {
      const tag = m[2].toUpperCase();
      const attrRaw = m[3] || "";
      const selfClosing = m[4] === "/" || VOID_TAGS.has(tag);
      const el = createFakeNode(tag, ownerDoc);
      const attrRe = /([a-zA-Z_:][a-zA-Z0-9_.:-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
      let am;
      while ((am = attrRe.exec(attrRaw)) !== null) {
        const attrName = am[1];
        const attrVal = am[2] ?? am[3] ?? am[4] ?? "";
        el.setAttribute(attrName, decodeHtmlEntities(attrVal));
      }
      stack[stack.length - 1].appendChild(el);
      if (!selfClosing) {
        stack.push(el);
      }
    } else if (m[5]) {
      const text = decodeHtmlEntities(m[5]);
      if (text.trim().length > 0) {
        const tn = createFakeNode("#text", ownerDoc);
        tn._text = text;
        stack[stack.length - 1].appendChild(tn);
      }
    }
  }
}

function bootRealSettingsApp({ hash = "", language = "zh-CN" } = {}) {
  const byId = new Map();
  const postedMessages = [];
  const webviewListeners = [];
  const windowListeners = new Map();

  const document = {
    _byId: byId,
    documentElement: null,
    head: null,
    body: null,
    activeElement: null,
    getElementById(id) {
      return byId.get(id) || null;
    },
    createElement(tag) {
      return createFakeNode(tag, document);
    },
    createElementNS(_ns, tag) {
      return createFakeNode(tag, document);
    },
    createTextNode(text) {
      const n = createFakeNode("#text", document);
      n._text = String(text ?? "");
      return n;
    },
    createDocumentFragment() {
      return createFakeNode("#fragment", document);
    },
    querySelector(sel) {
      if (sel.startsWith("#") && !/[\s.\[]/.test(sel.slice(1))) {
        return this.getElementById(sel.slice(1));
      }
      return this.body.querySelector(sel);
    },
    querySelectorAll(sel) {
      return this.body.querySelectorAll(sel);
    },
    addEventListener(type, fn) {
      this.documentElement.addEventListener(type, fn);
    },
    removeEventListener(type, fn) {
      this.documentElement.removeEventListener(type, fn);
    },
    dispatchEvent(ev) {
      return this.documentElement.dispatchEvent(ev);
    },
  };

  document.documentElement = createFakeNode("HTML", document);
  document.head = createFakeNode("HEAD", document);
  document.body = createFakeNode("BODY", document);
  document.documentElement.appendChild(document.head);
  document.documentElement.appendChild(document.body);

  const html = fs.readFileSync(path.join(UI_DIR, "settings.html"), "utf8");
  parseHtmlIntoBody(html, document.body, document);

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
    innerWidth: 960,
    innerHeight: 720,
    document,
    navigator: {
      language,
      clipboard: { writeText: async () => {} },
    },
    location: { hash, href: "https://lumen-local.invalid/settings.html" + hash },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    requestAnimationFrame: (cb) => cb(Date.now()),
    cancelAnimationFrame: () => {},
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
  for (const relPath of ["i18n.js", "keybindings.js", "settings-assist.js", "settings.js"]) {
    const full = path.join(UI_DIR, relPath);
    vm.runInContext(fs.readFileSync(full, "utf8"), ctx, { filename: full });
  }

  // Trigger real DOMContentLoaded boot sequence.
  document.dispatchEvent({ type: "DOMContentLoaded", bubbles: false });

  function sendHost(msg) {
    for (const fn of webviewListeners) {
      fn({ data: msg });
    }
  }

  return {
    settings: sandbox.window.__LUMEN_TEST__.settings,
    window: sandbox.window,
    document,
    postedMessages,
    sendHost,
  };
}

function makeBaseSnapshot(overrides = {}) {
  return Object.assign(
    {
      app_version: "0.12.1-rc.1",
      app_build: "79",
      theme_mode: "system",
      dark_mode: false,
      locale: "zh-Hans",
      default_file_action: "open",
      show_recent_files: true,
      launch_at_login: false,
      selection_enabled: true,
      clipboard_enabled: false,
      clipboard_limit: 50,
      clipboard_count: 0,
      clipboard_items: [],
      bookmarks_enabled: true,
      currency_auto_refresh: true,
      currency_source: "bundled",
      currency_updated_at: null,
      currency_pair_count: 20,
      hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
      keybindings: [
        {
          action_id: "panel.toggle_floating_preview",
          category: "preview_actions",
          current_canonical: null,
          current_label: null,
          current_keycaps: [],
          default_canonical: "F4",
          is_customized: true,
        },
        {
          action_id: "panel.toggle_context_menu",
          category: "preview_actions",
          current_canonical: "Ctrl+K",
          current_label: "Ctrl+K",
          current_keycaps: ["Ctrl", "K"],
          default_canonical: "Ctrl+K",
          is_customized: false,
        },
        {
          action_id: "panel.copy_path",
          category: "copy_clipboard",
          current_canonical: "Ctrl+Alt+C",
          current_label: "Ctrl+Alt+C",
          current_keycaps: ["Ctrl", "Alt", "C"],
          default_canonical: "Ctrl+Alt+C",
          is_customized: false,
        },
        {
          action_id: "panel.copy_name",
          category: "copy_clipboard",
          current_canonical: "Ctrl+Shift+C",
          current_label: "Ctrl+Shift+C",
          current_keycaps: ["Ctrl", "Shift", "C"],
          default_canonical: "Ctrl+Shift+C",
          is_customized: false,
        },
      ],
      keybinding_conflict: null,
      keybinding_external_conflicts: {},
      settings_catalog: {
        items: [
          {
            id: "general.panel_keybindings",
            tab: "general",
            anchor_id: "settings-sec-keybindings",
            expand_target: "panel_keybindings",
            title_zh: "自定义面板快捷键",
            title_en: "Customize Panel Shortcuts",
            summary_zh: "自定义悬浮预览、动作菜单、复制路径快捷键",
            summary_en: "Customize preview, actions, and copy shortcuts",
            keywords: ["kjj", "keybindings", "快捷键"],
          },
          {
            id: "about.updates",
            tab: "about",
            anchor_id: "settings-sec-updates",
            expand_target: null,
            title_zh: "软件更新与通道",
            title_en: "Software Updates & Channel",
            summary_zh: "检查正式版或 RC 测试版更新",
            summary_en: "Check stable or RC prerelease updates",
            keywords: ["update", "rc", "更新"],
          },
        ],
        help: [
          {
            id: "help.shortcuts",
            title_zh: "快捷键分层规则",
            title_en: "Shortcut Safety Tiers",
            body_zh: "面板快捷键仅在 Lumen 聚焦时生效。",
            body_en: "Panel shortcuts apply only while Lumen is focused.",
            tip_zh: "支持外部冲突检测。",
            tip_en: "Includes external conflict detection.",
          },
        ],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 100,
        documents: 25,
        placeholders: 0,
        entries_unreadable: 0,
        unverified: 0,
        documents_not_read: 0,
        watcher_state: "running",
        watcher_error: null,
        indexing_paused: false,
      },
      index_scope: {
        index_roots: ["C:\\Users\\demo\\Documents"],
        exclude_dirs: [],
        content_roots: ["C:\\Users\\demo\\Documents"],
        content_exclude_dirs: [],
        content_extensions: ["pdf", "md"],
        content_max_file_mb: 25,
      },
      external_volumes: [],
      mft_acceleration_enabled: false,
      mft_ntfs_volumes: [],
      ocr_languages: [],
      gemma_semantic_enabled: false,
      embedding_backend: "gemma",
      local_openai_url: "",
      local_openai_model: "",
      gemma_mirror: "auto",
      gemma_status: { ready: false, downloading: false },
      ai_providers: [],
      active_ai_provider_id: null,
      translation_target_lang: "zh",
      folder_aliases: [],
      custom_quicklinks: [],
      quick_switch_pins: [],
      snippets: [],
      scripts_enabled: false,
      scripts_folder: null,
      scripts: [],
      explorer_quicklook_enabled: false,
      auto_check_updates: true,
      update_channel: "prerelease",
      update_status: {
        state: "idle",
        latest_version: null,
        notes: null,
        error: null,
        checked_at: null,
        download_url: null,
        expected_sha256: null,
        installer_path: null,
        sha256_verified: false,
      },
      data_dir: "C:\\Users\\demo\\AppData\\Local\\Lumen",
      is_portable: false,
      file_diagnosis: null,
    },
    overrides
  );
}

test("settings.js boots cleanly against real settings.html with zero missing DOM IDs", () => {
  const { settings, postedMessages } = bootRealSettingsApp();
  assert.ok(settings, "__LUMEN_TEST__.settings must be exposed");

  const missingKeys = Object.entries(settings.dom)
    .filter(([, el]) => el === null || el === undefined)
    .map(([key]) => key);
  assert.deepEqual(
    missingKeys,
    [],
    `Every DOM element referenced in settings.js must exist in settings.html; missing: ${missingKeys.join(", ")}`
  );

  assert.deepEqual(postedMessages[0], { type: "request_settings_snapshot" });
});

test("settings.js renders update error banner, shows Copy Error button, and posts copy_text to host", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("about", false);
  postedMessages.length = 0;

  const errMsg =
    "网络连接失败（请检查系统代理或防火墙设置）：all prerelease update sources failed: WinHttpSendRequest failed: 0x80072EFD";
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      update_status: {
        state: "error",
        error: errMsg,
        checked_at: 1_765_700_000,
        latest_version: null,
        notes: null,
        download_url: null,
        expected_sha256: null,
        installer_path: null,
        sha256_verified: false,
      },
    }),
  });

  assert.equal(settings.dom.updateStatusBadge.textContent, "更新错误");
  assert.equal(settings.dom.updateErrorBanner.hidden, false);
  assert.equal(settings.dom.updateErrorBanner.textContent, errMsg);
  assert.equal(settings.dom.updateErrorActions.hidden, false);

  // Clicking "复制错误信息" posts native copy_text so Win32 clipboard + toast execute reliably even over RDP.
  settings.dom.updateCopyErrorBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "copy_text",
    text: errMsg,
  });

  // Clearing update error hides both the banner and the copy action row.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      update_status: {
        state: "up_to_date",
        error: null,
        checked_at: 1_765_700_120,
      },
    }),
  });
  assert.equal(settings.dom.updateErrorBanner.hidden, true);
  assert.equal(settings.dom.updateErrorActions.hidden, true);
});

test("settings.js shows Space (Browse) for Floating Preview, marks OS external conflicts, and wires keybinding swap", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      keybinding_external_conflicts: {
        "panel.toggle_context_menu": "External OS/app global hotkey",
      },
      keybinding_conflict: {
        target_action_id: "panel.copy_path",
        existing_action_id: "panel.copy_name",
        candidate_canonical: "Ctrl+Shift+C",
        candidate_label: "Ctrl+Shift+C",
        can_swap: true,
      },
    }),
  });

  // 1. Floating Preview displays Space + 浏览态 badge instead of "未设置" when direct chord is unbound.
  const rows = settings.dom.panelKeybindingsList.querySelectorAll(".kb-row");
  const floatingRow = rows.find((r) => r.dataset.actionId === "panel.toggle_floating_preview");
  assert.ok(floatingRow, "Floating Preview row must render");
  assert.ok(
    floatingRow.textContent.includes("Space") && floatingRow.textContent.includes("浏览态"),
    `Expected Space + 浏览态, got: ${floatingRow.textContent}`
  );
  assert.ok(
    !floatingRow.textContent.includes("未设置"),
    "Floating Preview must never say 未设置"
  );

  // 2. External conflict badge appears on conflicted row & summary banner enters warning state.
  const actionsRow = rows.find((r) => r.dataset.actionId === "panel.toggle_context_menu");
  assert.ok(actionsRow, "Toggle Context Menu row must render");
  const extBadge = actionsRow.querySelector(".kb-ext-badge");
  assert.ok(extBadge, "External conflict badge must render on conflicted row");
  assert.equal(extBadge.textContent, "外部占用");
  assert.equal(settings.dom.keybindingsExternalStatus.classList.contains("is-warn"), true);
  assert.ok(settings.dom.keybindingsExternalStatus.textContent.includes("1"));

  // 3. Internal conflict banner renders Swap button and posts conflict_mode: "swap".
  assert.equal(settings.dom.keybindingConflictBanner.hidden, false);
  const swapBtn = settings.dom.keybindingConflictBanner
    .querySelectorAll("button")
    .find((b) => b.textContent.includes("一键互换"));
  assert.ok(swapBtn, "Swap button must render when can_swap is true");
  swapBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_keybinding",
    action_id: "panel.copy_path",
    chord: "Ctrl+Shift+C",
    conflict_mode: "swap",
  });

  // 4. When Floating Preview has default F4 bound, it renders F4 + "+ 浏览态 Space".
  const defaultKb = makeBaseSnapshot().keybindings.map((entry) =>
    entry.action_id === "panel.toggle_floating_preview"
      ? {
          ...entry,
          current_canonical: "F4",
          current_label: "F4",
          current_keycaps: ["F4"],
          is_customized: false,
        }
      : entry
  );
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ keybindings: defaultKb }),
  });
  const floatingDefaultRow = settings.dom.panelKeybindingsList
    .querySelectorAll(".kb-row")
    .find((r) => r.dataset.actionId === "panel.toggle_floating_preview");
  assert.ok(
    floatingDefaultRow.textContent.includes("F4") && floatingDefaultRow.textContent.includes("+ 浏览态 Space"),
    `Expected F4 + 浏览态 Space, got: ${floatingDefaultRow.textContent}`
  );
});

test("settings.js preserves all contextual ? help buttons across zh-Hans <-> en locale switches and supports search/deep-links", () => {
  const { settings, document, sendHost } = bootRealSettingsApp();

  const initialHelpButtons = document.querySelectorAll(".help-btn");
  assert.ok(
    initialHelpButtons.length >= 14,
    `Expected >=14 .help-btn buttons in settings.html, got ${initialHelpButtons.length}`
  );

  // Switch zh-Hans -> en -> zh-Hans and ensure zero .help-btn nodes are clobbered by textContent writes.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ locale: "en" }),
  });
  assert.equal(
    document.querySelectorAll(".help-btn").length,
    initialHelpButtons.length,
    "Switching locale to English must preserve every .help-btn element"
  );
  assert.equal(settings.dom.updateCopyErrorBtn.textContent, "Copy Error");

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ locale: "zh-Hans" }),
  });
  assert.equal(
    document.querySelectorAll(".help-btn").length,
    initialHelpButtons.length,
    "Switching locale back to zh-Hans must preserve every .help-btn element"
  );
  assert.equal(settings.dom.updateCopyErrorBtn.textContent, "复制错误信息");

  // Clicking a ? help button opens #settings-help-popover with localized copy.
  const shortcutsHelpBtn = initialHelpButtons.find((b) => b.dataset.helpId === "help.shortcuts");
  assert.ok(shortcutsHelpBtn, "Expected help.shortcuts button in settings.html");
  shortcutsHelpBtn.click();
  const popover = document.getElementById("settings-help-popover");
  assert.equal(popover.hidden, false);
  assert.ok(popover.textContent.includes("快捷键分层规则"));

  // Deep-linking to general-keybindings switches to general tab and expands #panel-keybindings-details.
  settings.setActiveTab("about", false);
  assert.equal(settings.getActiveTab(), "about");
  sendHost({ type: "focus_settings_target", tab: "general-keybindings" });
  assert.equal(settings.getActiveTab(), "general");
  assert.equal(settings.dom.panelKeybindingsDetails.open, true);

  // Deep-linking to general-hotkey focuses #hotkey-record-btn.
  const beforeFocus = settings.dom.hotkeyRecordBtn._focusedCount;
  sendHost({ type: "focus_settings_target", tab: "general-hotkey" });
  assert.equal(settings.dom.hotkeyRecordBtn._focusedCount, beforeFocus + 1);

  // Settings search filters catalog by pinyin initials and navigates on Enter.
  const searchInput = document.getElementById("settings-search-input");
  const searchResults = document.getElementById("settings-search-results");
  searchInput.value = "update";
  searchInput.dispatchEvent({ type: "input", bubbles: true });
  assert.equal(searchResults.hidden, false);
  searchInput.dispatchEvent({ type: "keydown", key: "Enter", bubbles: true });
  assert.equal(settings.getActiveTab(), "about");
});

test("settings.js renders Export Logs inside Advanced Maintenance, localizes it, searches it, and posts export_diagnostics_report", () => {
  const { settings, document, postedMessages, sendHost } = bootRealSettingsApp();
  postedMessages.length = 0;

  const base = makeBaseSnapshot();
  const diagCatalog = {
    ...base.settings_catalog,
    items: [
      ...base.settings_catalog.items,
      {
        id: "about.diagnostics",
        tab: "about",
        anchor_id: "settings-sec-diagnostics",
        expand_target: "advanced_maintenance",
        title_zh: "高级维护与导出诊断日志",
        title_en: "Advanced Maintenance & Export Diagnostics",
        summary_zh: "单文件索引诊断，并可一键导出脱敏诊断报告",
        summary_en: "Single-file diagnosis and one-click redacted diagnostics export",
        keywords: ["diagnostics", "log", "export", "导出日志", "诊断报告", "rizhi"],
      },
    ],
  };

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ locale: "zh-Hans", settings_catalog: diagCatalog }),
  });

  assert.ok(settings.dom.diagnosticsExportBtn, "#diagnostics-export-btn must be bound in settings.dom");
  assert.equal(settings.dom.diagnosticsExportBtn.textContent, "导出日志…");

  // Locale switch updates button label cleanly.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ locale: "en", settings_catalog: diagCatalog }),
  });
  assert.equal(settings.dom.diagnosticsExportBtn.textContent, "Export Logs…");

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({ locale: "zh-Hans", settings_catalog: diagCatalog }),
  });
  assert.equal(settings.dom.diagnosticsExportBtn.textContent, "导出日志…");

  // Searching "导出日志" switches to About and auto-expands #about-advanced-maintenance.
  settings.setActiveTab("general", false);
  settings.dom.aboutAdvancedMaintenance.open = false;
  const searchInput = document.getElementById("settings-search-input");
  searchInput.value = "导出日志";
  searchInput.dispatchEvent({ type: "input", bubbles: true });
  searchInput.dispatchEvent({ type: "keydown", key: "Enter", bubbles: true });
  assert.equal(settings.getActiveTab(), "about");
  assert.equal(settings.dom.aboutAdvancedMaintenance.open, true);

  // Clicking Export Logs posts export_diagnostics_report to the native host.
  settings.dom.diagnosticsExportBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "export_diagnostics_report",
    path: null,
  });
});

test("settings.js renders Advanced Filename Exclusions, updates rule badge, and sends filename_deny_* in apply_index_scope", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Work\\UnityGame"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
        filename_deny_extensions: ["meta"],
        filename_deny_folders: ["generated-cache"],
      },
    }),
  });

  assert.equal(settings.dom.scopeFilenameDenyExt.value, "meta");
  assert.equal(settings.dom.scopeFilenameDenyFolders.value, "generated-cache");
  assert.equal(settings.dom.scopeFilenameFilterBadge.hidden, false);
  assert.equal(settings.dom.scopeFilenameFilterBadge.textContent, "已配置 2 项");

  // Edit filename exclusion inputs, verify dirty pill + live count badge, and apply.
  settings.dom.scopeFilenameDenyExt.value = ".meta, byte";
  settings.dom.scopeFilenameDenyExt.dispatchEvent({ type: "input", bubbles: true });
  settings.dom.scopeFilenameDenyFolders.value = "generated-cache, Temp";
  settings.dom.scopeFilenameDenyFolders.dispatchEvent({ type: "input", bubbles: true });
  assert.equal(settings.dom.scopeDirtyPill.hidden, false);
  assert.equal(settings.dom.scopeFilenameFilterBadge.textContent, "已配置 4 项");

  settings.dom.scopeApplyBtn.click();
  const applied = postedMessages.at(-1);
  assert.equal(applied.type, "apply_index_scope");
  assert.deepEqual(applied.scope.filename_deny_extensions, ["meta", "byte"]);
  assert.deepEqual(applied.scope.filename_deny_folders, ["generated-cache", "Temp"]);
});

test("settings.js shows battery-paused banner, posts set_allow_heavy_on_battery on click, and updates continuing badge", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);
  postedMessages.length = 0;

  // 1. On battery with heavy work deferred: banner + Continue on Battery button visible.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      index_status: {
        ready: true,
        indexing: false,
        total_items: 240,
        indexing_paused: false,
        battery_paused: true,
        allow_heavy_on_battery: false,
        semantic_coverage: {
          documents_enabled: true,
          embedded_chunks: 12,
          chunk_limit: 500,
          pending: true,
          limited: false,
          running: false,
          paused: false,
          backend_label: "EmbeddingGemma 2",
        },
      },
    }),
  });

  assert.equal(settings.dom.indexPipelineProgress.hidden, false);
  assert.equal(settings.dom.indexBatteryBanner.hidden, false);
  assert.ok(
    settings.dom.indexBatteryBannerText.textContent.length > 0 &&
      settings.dom.indexBatteryBannerText.textContent !== "settings.battery.paused_notice",
    "Battery paused notice must render human-readable text or fallback"
  );
  assert.ok(
    settings.dom.indexBatteryContinueBtn.textContent.length > 0 &&
      settings.dom.indexBatteryContinueBtn.textContent !== "settings.battery.continue_button",
    "Continue on Battery button must render human-readable text or fallback"
  );
  assert.equal(settings.dom.indexBatteryOverrideBadge.hidden, true);

  // 2. Clicking Continue on Battery dispatches set_allow_heavy_on_battery { allow: true }.
  settings.dom.indexBatteryContinueBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_allow_heavy_on_battery",
    allow: true,
  });

  // 3. Live index_status_update transitions from paused banner to continuing badge.
  sendHost({
    type: "index_status_update",
    index_status: {
      ready: true,
      indexing: false,
      total_items: 240,
      indexing_paused: false,
      battery_paused: false,
      allow_heavy_on_battery: true,
      semantic_coverage: {
        documents_enabled: true,
        embedded_chunks: 24,
        chunk_limit: 500,
        pending: true,
        limited: false,
        running: true,
        paused: false,
        backend_label: "EmbeddingGemma 2",
      },
    },
  });

  assert.equal(settings.dom.indexBatteryBanner.hidden, true);
  assert.equal(settings.dom.indexBatteryOverrideBadge.hidden, false);
  assert.ok(
    settings.dom.indexBatteryOverrideBadge.textContent.length > 0 &&
      settings.dom.indexBatteryOverrideBadge.textContent !== "settings.battery.continuing_notice",
    "Continuing on battery badge must render human-readable text or fallback"
  );

  // 4. Returning to AC power hides both banner and badge.
  sendHost({
    type: "index_status_update",
    index_status: {
      ready: true,
      indexing: false,
      total_items: 240,
      indexing_paused: false,
      battery_paused: false,
      allow_heavy_on_battery: false,
    },
  });
  assert.equal(settings.dom.indexBatteryBanner.hidden, true);
  assert.equal(settings.dom.indexBatteryOverrideBadge.hidden, true);
});

test("settings.js renders opt-in LAN HTTP toggle, dispatches set_allow_lan_http, and enforces LAN/public URL rules (#93)", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("ai", false);
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      allow_lan_http: false,
      embedding_backend: "local_openai",
      local_openai_url: "http://127.0.0.1:11434/v1",
      local_openai_model: "nomic-embed-text",
    }),
  });

  // 1. Toggle renders with readable fallback text (never raw i18n keys) and defaults unchecked.
  assert.ok(settings.dom.allowLanHttpToggle, "#allow-lan-http-toggle must be bound");
  assert.equal(settings.dom.allowLanHttpToggle.checked, false);
  assert.ok(
    settings.dom.allowLanHttpTitle.textContent.length > 0 &&
      settings.dom.allowLanHttpTitle.textContent !== "settings.network.allow_lan_http_title",
    "LAN HTTP title must render human-readable text"
  );
  assert.ok(
    settings.dom.allowLanHttpDesc.textContent.length > 0 &&
      settings.dom.allowLanHttpDesc.textContent !== "settings.network.allow_lan_http_desc",
    "LAN HTTP description must render human-readable text"
  );

  // 2. While allow_lan_http == false, RFC 1918 / ULA / .local / Tailscale HTTP is blocked in UI validation,
  // while loopback (127.0.0.1, localhost, [::1]) remains accepted (#157).
  for (const loopbackUrl of [
    "http://127.0.0.1:11434/v1",
    "http://localhost:11434/v1",
    "http://[::1]:11434/v1",
  ]) {
    assert.equal(
      settings.validateEndpointUrlClient(loopbackUrl, false, { allowHttps: false }).ok,
      true,
      `Expected loopback ${loopbackUrl} accepted when allow_lan_http=false`
    );
  }
  for (const gatedPrivateOrTailscale of [
    "http://192.168.1.50:11434/v1",
    "http://[fd12:3456::1]:11434/v1",
    "http://ollama.local:11434/v1",
    "http://100.64.0.0:11434/v1",
    "http://100.64.0.1:11434/v1",
    "http://100.127.255.254:11434/v1",
    "http://[::ffff:100.64.0.1]:11434/v1",
    "http://[fd7a:115c:a1e0::1]:11434/v1",
    "http://box.ts.net:11434/v1",
    "http://home.tailnet.ts.net:11434/v1",
  ]) {
    const gatedRes = settings.validateEndpointUrlClient(gatedPrivateOrTailscale, false, { allowHttps: true });
    assert.equal(
      gatedRes.ok,
      false,
      `Expected ${gatedPrivateOrTailscale} rejected when allow_lan_http=false`
    );
    assert.match(gatedRes.error || "", /Tailscale|Allow LAN/i);
  }

  const rawSettingsHtml = fs.readFileSync(path.join(UI_DIR, "settings.html"), "utf8");
  assert.match(rawSettingsHtml, /100\.64\.0\.0\/10/);
  assert.match(rawSettingsHtml, /fd7a::\/48/);
  assert.match(rawSettingsHtml, /\*\.ts\.net/);

  settings.dom.aiNameInput.value = "LAN Ollama";
  settings.dom.aiBaseurlInput.value = "http://192.168.1.50:11434/v1";
  settings.dom.aiModelInput.value = "qwen3";
  settings.dom.aiProviderForm.dispatchEvent({ type: "submit", bubbles: true });
  assert.equal(
    postedMessages.some((m) => m.type === "save_ai_provider"),
    false,
    "LAN HTTP AI provider submit must be blocked while allow_lan_http is false"
  );

  settings.dom.aiBaseurlInput.value = "http://home.tailnet.ts.net:11434/v1";
  settings.dom.aiProviderForm.dispatchEvent({ type: "submit", bubbles: true });
  assert.equal(
    postedMessages.some((m) => m.type === "save_ai_provider"),
    false,
    "Tailscale HTTP AI provider submit must be blocked while allow_lan_http is false"
  );

  // 3. Toggling allow_lan_http dispatches set_allow_lan_http { enabled: true } and unlocks private LAN + Tailscale HTTP (#157).
  settings.dom.allowLanHttpToggle.checked = true;
  settings.dom.allowLanHttpToggle.dispatchEvent({ type: "change", bubbles: true });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_allow_lan_http",
    enabled: true,
  });

  for (const allowedLan of [
    "http://10.0.0.8:8000/v1",
    "http://172.16.4.2:11434/v1",
    "http://172.31.255.1:11434/v1",
    "http://192.168.1.50:11434/v1",
    "http://100.64.0.0:11434/v1",
    "http://100.64.0.1:11434/v1",
    "http://100.100.100.100:8000/v1",
    "http://100.127.255.254:11434/v1",
    "http://[fc00::1]:11434/v1",
    "http://[fd12:3456::1]:11434/v1",
    "http://[fd7a:115c:a1e0::1]:11434/v1",
    "http://[::ffff:192.168.1.50]:11434/v1",
    "http://[::ffff:100.64.0.1]:11434/v1",
    "http://[::ffff:100.127.255.254]:11434/v1",
    "http://ollama.local:11434/v1",
    "http://box.ts.net:11434/v1",
    "http://home.tailnet.ts.net:11434/v1",
  ]) {
    assert.equal(
      settings.validateEndpointUrlClient(allowedLan, true, { allowHttps: false }).ok,
      true,
      `Expected ${allowedLan} accepted when allow_lan_http=true`
    );
    assert.equal(
      settings.validateEndpointUrlClient(allowedLan, true, { allowHttps: true }).ok,
      true,
      `Expected ${allowedLan} accepted for AI provider when allow_lan_http=true`
    );
  }

  // Public IPs, 169.254.*, 0.0.0.0, outside-CGNAT boundaries (100.63.255.255 / 100.128.0.0),
  // bare/malformed ts.net, and public domains over http:// remain rejected under both false and true.
  for (const rejectedHttp of [
    "http://8.8.8.8:8000/v1",
    "http://169.254.169.254/v1",
    "http://0.0.0.0:11434/v1",
    "http://100.63.255.255:11434/v1",
    "http://100.128.0.0:11434/v1",
    "http://[::ffff:100.63.255.255]:11434/v1",
    "http://[::ffff:100.128.0.0]:11434/v1",
    "http://172.32.0.1:11434/v1",
    "http://[fe80::1]:11434/v1",
    "http://ts.net:11434/v1",
    "http://.ts.net:11434/v1",
    "http://box.ts.net.:11434/v1",
    "http://foo.ts.net.evil.com:11434/v1",
    "http://evil-ts.net:11434/v1",
    "http://-box.ts.net:11434/v1",
    "http://box-.ts.net:11434/v1",
    "http://example.com/v1",
    "http://api.openai.com/v1",
  ]) {
    for (const allowLan of [false, true]) {
      const res = settings.validateEndpointUrlClient(rejectedHttp, allowLan, { allowHttps: true });
      assert.equal(res.ok, false, `Expected ${rejectedHttp} rejected when allow_lan_http=${allowLan}`);
      assert.ok(res.error && res.error.length > 0, `Expected clear hint for ${rejectedHttp}`);
    }
  }

  // Submitting Tailscale MagicDNS AI provider and Tailscale CGNAT Local OpenAI embedding succeeds and posts to host.
  postedMessages.length = 0;
  settings.dom.aiBaseurlInput.value = "http://home.tailnet.ts.net:11434/v1";
  settings.dom.aiProviderForm.dispatchEvent({ type: "submit", bubbles: true });
  assert.equal(postedMessages.at(-1).type, "save_ai_provider");
  assert.equal(postedMessages.at(-1).base_url, "http://home.tailnet.ts.net:11434/v1");

  settings.dom.embeddingBackendSelect.value = "local_openai";
  settings.dom.localOpenAiUrlInput.value = "http://100.100.42.9:11434/v1";
  settings.dom.localOpenAiModelInput.value = "nomic-embed-text";
  settings.dom.localOpenAiSaveBtn.click();
  assert.equal(postedMessages.at(-1).type, "set_embedding_config");
  assert.equal(postedMessages.at(-1).local_openai_url, "http://100.100.42.9:11434/v1");
});

test("settings.js renders Double-Tap hotkey chips, dispatches double_tap set_hotkey, and records direct Ctrl double-tap (#94)", () => {
  const { settings, document, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("general", false);
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      hotkey_modifiers: 0x0001,
      hotkey_vk: 0x20,
      hotkey_double_tap: null,
      hotkey_status: { active: true, shortcut: "Alt+Space", conflict: null },
    }),
  });

  // 1. Selector renders readable labels and highlights "Standard shortcut" by default.
  assert.ok(settings.dom.hotkeyDoubleTapChips, "#hotkey-double-tap-chips must be bound");
  assert.ok(
    settings.dom.hotkeyDoubleTapLabel.textContent.length > 0 &&
      settings.dom.hotkeyDoubleTapLabel.textContent !== "settings.hotkey.double_tap_label"
  );
  const chips = settings.dom.hotkeyDoubleTapChips.querySelectorAll(".seg-btn");
  assert.equal(chips.length, 5);
  for (const chip of chips) {
    assert.ok(
      chip.textContent.length > 0 && !chip.textContent.startsWith("settings.hotkey."),
      `Chip must not render raw i18n key: ${chip.textContent}`
    );
  }
  const noneChip = chips.find((b) => (b.dataset.doubleTap || "") === "");
  const ctrlChip = chips.find((b) => b.dataset.doubleTap === "Double+Ctrl");
  const winChip = chips.find((b) => b.dataset.doubleTap === "Double+Win");
  assert.equal(noneChip.classList.contains("is-active"), true);
  assert.equal(ctrlChip.classList.contains("is-active"), false);

  // 2. Clicking Double-Ctrl chip dispatches set_hotkey { double_tap: "Double+Ctrl" }.
  ctrlChip.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_hotkey",
    modifiers: 0,
    vk: 0,
    double_tap: "Double+Ctrl",
  });

  // 3. Snapshot update reflects Double+Ctrl active state and updates keycaps + cheat badge.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      hotkey_modifiers: 0,
      hotkey_vk: 0,
      hotkey_double_tap: "Double+Ctrl",
      hotkey_status: { active: true, shortcut: "Double+Ctrl", conflict: null },
    }),
  });
  assert.equal(ctrlChip.classList.contains("is-active"), true);
  assert.equal(noneChip.classList.contains("is-active"), false);
  assert.equal(settings.dom.cheatGlobalHotkey.textContent, "Double+Ctrl");

  // Clicking Double-Win dispatches Double+Win.
  winChip.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_hotkey",
    modifiers: 0,
    vk: 0,
    double_tap: "Double+Win",
  });

  // Clicking Standard shortcut restores standard shortcut (Alt+Space).
  noneChip.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_hotkey",
    modifiers: 0x0001,
    vk: 0x20,
  });

  // 4. Direct double-tap Ctrl while recording binds Double+Ctrl without breaking Ctrl+Space combos.
  postedMessages.length = 0;
  settings.dom.hotkeyRecordBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "set_hotkey_recording", active: true });

  document.dispatchEvent({ type: "keydown", code: "ControlLeft", key: "Control", ctrlKey: true, bubbles: true });
  document.dispatchEvent({ type: "keyup", code: "ControlLeft", key: "Control", ctrlKey: false, bubbles: true });
  document.dispatchEvent({ type: "keydown", code: "ControlLeft", key: "Control", ctrlKey: true, bubbles: true });
  document.dispatchEvent({ type: "keyup", code: "ControlLeft", key: "Control", ctrlKey: false, bubbles: true });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_hotkey",
    modifiers: 0,
    vk: 0,
    double_tap: "Double+Ctrl",
  });

  // Standard Ctrl+Space during recording still binds Ctrl+Space.
  postedMessages.length = 0;
  settings.dom.hotkeyRecordBtn.click();
  document.dispatchEvent({ type: "keydown", code: "ControlLeft", key: "Control", ctrlKey: true, bubbles: true });
  document.dispatchEvent({ type: "keydown", code: "Space", key: " ", ctrlKey: true, bubbles: true });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_hotkey",
    modifiers: 0x0002,
    vk: 0x20,
  });
});

test("clipboard cleanup combines age and kind and waits for explicit confirmation", () => {
  const { document, sendHost, postedMessages } = bootRealSettingsApp();
  sendHost({ type: "settings_snapshot", ...makeBaseSnapshot({
    clipboard_items: [{ id: "clip1", kind: "text", text: "example", pinned: false }],
    skip_clip_delete_confirmation: true
  }) });
  const get = id => document.getElementById(id);
  assert.equal(get("clip-delete-confirm").checked, false);
  get("clip-delete-confirm").checked = true;
  get("clip-delete-confirm").dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages.at(-1), { type: "set_clip_delete_confirmation", enabled: true });
  get("clip-age").value = "15";
  get("clip-age").dispatchEvent({ type: "change" });
  const first = postedMessages.at(-1);
  assert.equal(first.type, "count_clips");
  sendHost({ type: "clip_count", request_id: first.request_id, count: 0 });
  assert.equal(get("clipboard-clear-btn").disabled, true);
  assert.match(get("clipboard-count-label").textContent, /0/);
  get("clip-kind").value = "image";
  get("clip-kind").dispatchEvent({ type: "change" });
  const second = postedMessages.at(-1);
  assert.equal(second.kind, "image");
  sendHost({ type: "clip_count", request_id: second.request_id, count: 2 });
  sendHost({ type: "clip_count", request_id: first.request_id, count: 0 });
  assert.equal(get("clipboard-clear-btn").disabled, false);
  assert.match(get("clipboard-count-label").textContent, /2/);
  get("clipboard-clear-btn").click();
  assert.ok(!postedMessages.some(msg => msg.type === "clean_clips"));
  const start = new Date();
  start.setDate(start.getDate() - 15);
  get("clipboard-clear-confirm-btn").click();
  const end = new Date();
  end.setDate(end.getDate() - 15);
  const msg = postedMessages.findLast(m => m.type === "clean_clips");
  assert.equal(msg.type, "clean_clips");
  assert.equal(msg.kind, "image");
  assert.ok(msg.before_ms >= start.getTime() && msg.before_ms <= end.getTime());
});

test("settings.js blocks volume roots in content_roots / docs-without-content and preserves draft on stale or failed apply", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 120,
        watcher_state: "watching",
        watcher_error: null,
      },
    }),
  });

  // 1. Picking C:\ into content_roots shows localized error toast and refuses to add it.
  sendHost({ type: "picked_folder", target: "scope_content", path: "C:\\" });
  assert.deepEqual(Array.from(settings.getScopeState().scopeDraft.content_roots), []);
  assert.equal(settings.dom.toast.hidden, false);
  assert.equal(settings.dom.toast.classList.contains("is-error"), true);
  assert.ok(!settings.dom.toast.textContent.includes("--content-root"));

  // 2. Whole drive roots C:\ and D:\ with documents enabled and empty content_roots are blocked before submit.
  sendHost({ type: "picked_folder", target: "scope_roots", path: "C:\\" });
  sendHost({ type: "picked_folder", target: "scope_roots", path: "D:\\" });
  settings.dom.scopeDocumentsToggle.checked = true;
  settings.dom.scopeDocumentsToggle.dispatchEvent({ type: "change", bubbles: true });
  postedMessages.length = 0;
  settings.dom.scopeApplyBtn.click();
  assert.equal(postedMessages.some((m) => m.type === "apply_index_scope"), false);
  assert.equal(settings.getScopeState().scopeDirty, true);
  assert.ok(settings.getScopeState().scopeDraft.roots.includes("D:\\"));
  assert.ok(!settings.dom.toast.textContent.includes("--content-root"));

  // 3. Valid scope apply keeps scopeDirty=true across stale snapshots and preserves edits on failure.
  settings.dom.scopeDocumentsToggle.checked = false;
  settings.dom.scopeDocumentsToggle.dispatchEvent({ type: "change", bubbles: true });
  postedMessages.length = 0;
  settings.dom.scopeApplyBtn.click();
  assert.equal(postedMessages.at(-1).type, "apply_index_scope");
  assert.equal(settings.getScopeState().scopeDirty, true);
  assert.equal(settings.getScopeState().scopeApplyPending, true);

  // Stale snapshot (old roots, not indexing, no error) must NOT erase C:\ or D:\ from scopeDraft.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 120,
        watcher_state: "watching",
        watcher_error: null,
      },
    }),
  });
  assert.equal(settings.getScopeState().scopeDirty, true);
  assert.ok(settings.getScopeState().scopeDraft.roots.includes("D:\\"));

  // Failure snapshot stops pending spinner but KEEPS user draft intact for fixing.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 120,
        watcher_state: "error",
        watcher_error: "document indexing requires an explicit folder; pass --content-root",
        message: "document indexing requires an explicit folder; pass --content-root",
      },
    }),
  });
  assert.equal(settings.getScopeState().scopeApplyPending, false);
  assert.equal(settings.getScopeState().scopeDirty, true);
  assert.ok(settings.getScopeState().scopeDraft.roots.includes("D:\\"));
  assert.ok(!settings.dom.indexStatusMsg.textContent.includes("--content-root"));

  // Re-apply and complete cleanly: now scopeDirty clears and scopeDraft syncs.
  settings.dom.scopeApplyBtn.click();
  sendHost({
    type: "index_status_update",
    index_status: {
      ready: true,
      indexing: true,
      total_items: 120,
      watcher_state: "scanning",
      watcher_error: null,
    },
  });
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo", "C:\\", "D:\\"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 500,
        watcher_state: "watching",
        watcher_error: null,
      },
    }),
  });
  assert.equal(settings.getScopeState().scopeApplyPending, false);
  assert.equal(settings.getScopeState().scopeDirty, false);
  assert.deepEqual(Array.from(settings.getScopeState().scopeDraft.roots), ["C:\\Users\\demo", "C:\\", "D:\\"]);
});

test("settings.js unifies top Reindex button with unsaved scopeDraft", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);
  postedMessages.length = 0;

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      index_status: {
        ready: true,
        indexing: false,
        total_items: 100,
        watcher_state: "watching",
        watcher_error: null,
      },
    }),
  });

  // Clean state: top button triggers plain reindex.
  assert.equal(settings.dom.indexReindexBtn.textContent, "立即重建索引");
  settings.dom.indexReindexBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "trigger_reindex" });

  // Dirty state: top button highlights and applies current draft scope instead of stale trigger_reindex.
  sendHost({ type: "picked_folder", target: "scope_roots", path: "D:\\" });
  assert.equal(settings.dom.indexReindexBtn.textContent, "应用范围并重建索引");
  assert.equal(settings.dom.indexReindexBtn.classList.contains("btn-primary"), true);
  postedMessages.length = 0;
  settings.dom.indexReindexBtn.click();
  assert.equal(postedMessages.at(-1).type, "apply_index_scope");
  assert.deepEqual(Array.from(postedMessages.at(-1).scope.roots), ["C:\\Users\\demo", "D:\\"]);
});

test("settings.js filters external fixed drives out of primary quick-add pills and shows guidance", () => {
  const { settings, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      index_scope: {
        roots: ["C:\\Users\\demo"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: [],
      },
      mft_status: {
        enabled: false,
        volumes: [
          {
            drive_letter: "C:",
            root_path: "C:\\",
            volume_label: "Windows",
            filesystem: "NTFS",
            mft_accessible: false,
            access_state: "requires_elevation",
            fallback_reason: null,
            is_external: false,
          },
          {
            drive_letter: "D:",
            root_path: "D:\\",
            volume_label: "Data",
            filesystem: "NTFS",
            mft_accessible: false,
            access_state: "requires_elevation",
            fallback_reason: null,
            is_external: false,
          },
          {
            drive_letter: "E:",
            root_path: "E:\\",
            volume_label: "USB SSD",
            filesystem: "NTFS",
            mft_accessible: false,
            access_state: "requires_elevation",
            fallback_reason: null,
            is_external: true,
          },
        ],
      },
      external_volumes: [
        {
          id: "vol-e",
          name: "USB SSD",
          path: "E:\\",
          kind: "external",
          available: true,
          indexed: false,
          needs_refresh: false,
        },
      ],
    }),
  });

  const buttons = settings.dom.scopeLocalDrivesList.querySelectorAll("button");
  assert.deepEqual(
    buttons.map((b) => b.textContent),
    ["+ D:\\ (NTFS)"],
    "primary quick-add pills must omit C:\\ (covered by C:\\Users\\demo) and external fixed drive E:\\"
  );
  assert.ok(
    settings.dom.scopeLocalDrivesList.textContent.includes("E:\\") &&
      settings.dom.scopeLocalDrivesList.textContent.includes("外置卷"),
    "external fixed drive must show guidance pointing to External Volumes card"
  );
});

test("settings.js shows installed local models, handles cascade uninstall confirmation, and resets UI state", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("ai", false);
  postedMessages.length = 0;

  // 1. Uninstalled state: installed models well and delete confirmation stay hidden.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      gemma_semantic_enabled: false,
      gemma_status: {
        has_model: false,
        has_projector: false,
        has_runtime: false,
        model_size_bytes: 0,
        projector_size_bytes: 0,
        runtime_size_bytes: 0,
        downloading: false,
        uninstalling: false,
        indexing: false,
      },
    }),
  });
  assert.equal(settings.dom.gemmaInstalledWell.hidden, true);
  assert.equal(settings.dom.gemmaDeleteConfirm.hidden, true);
  assert.equal(settings.dom.gemmaDownloadBtn.hidden, false);

  // 2. Both models installed: rows and sizes render cleanly.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      gemma_semantic_enabled: true,
      gemma_status: {
        has_model: true,
        has_projector: true,
        has_runtime: true,
        model_size_bytes: 309855456,
        projector_size_bytes: 554821056,
        runtime_size_bytes: 33377746,
        downloading: false,
        uninstalling: false,
        indexing: false,
      },
    }),
  });
  assert.equal(settings.dom.gemmaInstalledWell.hidden, false);
  assert.equal(settings.dom.gemmaInstalledTextRow.hidden, false);
  assert.equal(settings.dom.gemmaInstalledImageRow.hidden, false);
  assert.equal(settings.dom.gemmaInstalledDivider.hidden, false);
  assert.equal(settings.dom.gemmaInstalledRuntimeRow.hidden, true);
  assert.equal(settings.dom.gemmaDownloadBtn.hidden, true);

  // 3. Clicking Text Uninstall opens cascade warning showing combined disk space; Cancel posts nothing.
  settings.dom.gemmaDeleteTextBtn.click();
  assert.equal(settings.dom.gemmaDeleteConfirm.hidden, false);
  assert.ok(
    settings.dom.gemmaDeleteConfirmText.textContent.includes("898 MB"),
    `expected combined reclaim size in confirmation text, got: ${settings.dom.gemmaDeleteConfirmText.textContent}`
  );
  settings.dom.gemmaDeleteCancelBtn.click();
  assert.equal(settings.dom.gemmaDeleteConfirm.hidden, true);
  assert.equal(postedMessages.length, 0);

  // 4. Confirming Text Uninstall posts { type: "delete_gemma_assets", target: "text" }.
  settings.dom.gemmaDeleteTextBtn.click();
  settings.dom.gemmaDeleteConfirmBtn.click();
  assert.equal(settings.dom.gemmaDeleteConfirm.hidden, true);
  assert.deepEqual(postedMessages.at(-1), { type: "delete_gemma_assets", target: "text" });

  // 5. Image Uninstall shows image-only size and posts target: "image".
  settings.dom.gemmaDeleteImageBtn.click();
  assert.equal(settings.dom.gemmaDeleteConfirm.hidden, false);
  assert.ok(
    settings.dom.gemmaDeleteConfirmText.textContent.includes("555 MB"),
    `expected image reclaim size in confirmation text, got: ${settings.dom.gemmaDeleteConfirmText.textContent}`
  );
  settings.dom.gemmaDeleteConfirmBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "delete_gemma_assets", target: "image" });

  // 6. Uninstalling state disables controls and shows progress banner.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      gemma_semantic_enabled: true,
      gemma_status: {
        has_model: true,
        has_projector: true,
        has_runtime: true,
        model_size_bytes: 309855456,
        projector_size_bytes: 554821056,
        runtime_size_bytes: 33377746,
        downloading: false,
        uninstalling: true,
        indexing: false,
      },
    }),
  });
  assert.equal(settings.dom.gemmaDeleteTextBtn.disabled, true);
  assert.equal(settings.dom.gemmaDeleteImageBtn.disabled, true);
  assert.equal(settings.dom.gemmaSemanticToggle.disabled, true);
  assert.equal(settings.dom.gemmaProgressWrap.hidden, false);

  // 7. After deletion completes, installed well hides and Download & Configure returns.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en",
      gemma_semantic_enabled: false,
      gemma_status: {
        has_model: false,
        has_projector: false,
        has_runtime: false,
        model_size_bytes: 0,
        projector_size_bytes: 0,
        runtime_size_bytes: 0,
        downloading: false,
        uninstalling: false,
        indexing: false,
      },
    }),
  });
  assert.equal(settings.dom.gemmaInstalledWell.hidden, true);
  assert.equal(settings.dom.gemmaDownloadBtn.hidden, false);
  assert.equal(settings.dom.gemmaSemanticToggle.checked, false);
  assert.equal(settings.dom.gemmaSemanticToggle.disabled, false);
});

test("MFT acceleration toggle dispatches policy update and separates USN readability from MFT access", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      mft_acceleration_enabled: true,
      mft_status: {
        enabled: true,
        volumes: [
          {
            drive_letter: "C:",
            root_path: "C:\\",
            volume_label: "Windows",
            filesystem: "NTFS",
            mft_accessible: false,
            usn_journal_readable: true,
            access_state: "requires_elevation",
            fallback_reason: "mft_access_denied",
            is_external: false,
          },
          {
            drive_letter: "D:",
            root_path: "D:\\",
            volume_label: "Data",
            filesystem: "NTFS",
            mft_accessible: true,
            usn_journal_readable: true,
            access_state: "available",
            fallback_reason: null,
            is_external: false,
          },
        ],
        telemetry: [
          {
            drive: "C:",
            requested_engine: "mft",
            effective_engine: "standard",
            fallback_reason: "mft_incomplete_paths",
            phase: "done",
            elapsed_ms: 420,
            enumerated: 1200,
            indexed: 1100,
            skipped: 100,
            unreadable: 0,
            peak_working_set_bytes: 0,
            baseline_usn: 1000,
            committed_usn: 1000,
            replayed_changes: 0,
            full_scan_count: 1,
            recovery_reason: null,
          },
          {
            drive: "D:",
            requested_engine: "mft",
            effective_engine: "mft",
            fallback_reason: null,
            phase: "done",
            elapsed_ms: 95,
            enumerated: 50000,
            indexed: 48000,
            skipped: 2000,
            unreadable: 0,
            peak_working_set_bytes: 40960000,
            baseline_usn: 5000,
            committed_usn: 5024,
            replayed_changes: 12,
            full_scan_count: 0,
            recovery_reason: null,
          },
        ],
      },
    }),
  });

  assert.equal(settings.dom.mftAccelerationToggle.checked, true);
  const rowsText = settings.dom.mftVolumesList.children.map((c) => c.textContent).join("\n");
  assert.ok(
    rowsText.includes("常规扫描 + USN 增量 (无 UAC)"),
    `C: with usn_journal_readable=true and mft_accessible=false must NOT claim MFT ready: ${rowsText}`
  );
  assert.ok(
    rowsText.includes("MFT 可用 (免 UAC)"),
    `D: with mft_accessible=true should show MFT ready: ${rowsText}`
  );
  assert.ok(rowsText.includes("mft · done"), `telemetry badge missing: ${rowsText}`);
  assert.ok(rowsText.includes("mft_incomplete_paths"), "show the actual build fallback even if the later probe disagrees");
  assert.ok(rowsText.includes("39.1 MiB"), "show measured process peak when available");
  assert.ok(!rowsText.includes("0.0 MiB"), "missing peak is not a measurement");
  assert.ok(rowsText.includes("回放 12"), `replayed_changes telemetry missing: ${rowsText}`);

  postedMessages.length = 0;
  settings.dom.mftAccelerationToggle.checked = false;
  settings.dom.mftAccelerationToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages[0], { type: "set_mft_acceleration", enabled: false });
});

test("file_indexing_enabled master toggle shows neutral banner, dims lower controls, preserves rules, and dispatches IPC", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("index", false);

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      file_indexing_enabled: false,
      index_status: {
        file_indexing_enabled: false,
        ready: false,
        indexing: false,
        total_items: 0,
        message: null,
        watcher_state: "disabled",
      },
      index_scope: {
        roots: ["C:\\Users\\alice\\Documents"],
        content_roots: ["C:\\Users\\alice\\Documents"],
        allow: [],
        deny: ["C:\\Users\\alice\\AppData"],
        documents: true,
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
    }),
  });

  assert.equal(settings.dom.fileIndexingEnabledToggle.checked, false);
  assert.equal(settings.dom.fileIndexingOffBanner.hidden, false);
  assert.equal(settings.dom.settingsSecContentIndex.getAttribute("aria-disabled"), "true");
  assert.equal(settings.dom.scopeDocumentsToggle.disabled, true);
  assert.equal(settings.dom.indexReindexBtn.disabled, true);
  assert.equal(settings.dom.indexPipelineProgress.hidden, true);
  assert.ok(
    settings.dom.indexStatusSummary.textContent.includes("File indexing off") ||
      settings.dom.indexStatusSummary.textContent.includes("文件索引已关闭")
  );
  // Saved folder rules remain preserved in DOM.
  assert.ok(
    settings.dom.scopeRootsList.children.some((c) => c.textContent.includes("C:\\Users\\alice\\Documents"))
  );

  // Toggling back on dispatches set_file_indexing_enabled.
  postedMessages.length = 0;
  settings.dom.fileIndexingEnabledToggle.checked = true;
  settings.dom.fileIndexingEnabledToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages[0], { type: "set_file_indexing_enabled", enabled: true });
  assert.equal(settings.dom.fileIndexingOffBanner.hidden, true);
  assert.equal(settings.dom.settingsSecContentIndex.getAttribute("aria-disabled"), "false");
  assert.equal(settings.dom.scopeDocumentsToggle.disabled, false);
});

test("settings.js renders clipboard_ignored_apps, adds normalized process names, and removes entries via set_clipboard_ignored_apps", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp();

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      clipboard_enabled: true,
      clipboard_ignored_apps: ["1password"],
    }),
  });

  assert.equal(settings.dom.clipboardIgnoredAppsList.children.length, 1);
  assert.ok(settings.dom.clipboardIgnoredAppsList.children[0].textContent.includes("1password"));

  // Adding a path/uppercase/.exe entry normalizes and posts set_clipboard_ignored_apps.
  postedMessages.length = 0;
  settings.dom.clipboardIgnoredAppInput.value = "  C:\\Program Files\\KeePassXC\\KeePassXC.EXE  ";
  settings.dom.clipboardIgnoredAppAddBtn.dispatchEvent({ type: "click" });
  assert.deepEqual(postedMessages[0], {
    type: "set_clipboard_ignored_apps",
    apps: ["1password", "keepassxc"],
  });
  assert.equal(settings.dom.clipboardIgnoredAppInput.value, "");
  assert.equal(settings.dom.clipboardIgnoredAppsList.children.length, 2);

  // Removing an entry updates the list and posts set_clipboard_ignored_apps.
  postedMessages.length = 0;
  const firstRow = settings.dom.clipboardIgnoredAppsList.children[0];
  const removeBtn = firstRow.querySelector("button");
  assert.ok(removeBtn);
  removeBtn.dispatchEvent({ type: "click" });
  assert.deepEqual(postedMessages[0], {
    type: "set_clipboard_ignored_apps",
    apps: ["keepassxc"],
  });
  assert.equal(settings.dom.clipboardIgnoredAppsList.children.length, 1);
});

test("settings.js renders clipboard_feedback_sound and clipboard_feedback_hud (both default OFF) and posts independent set_clipboard_feedback updates", () => {
  const { settings, document, postedMessages, sendHost } = bootRealSettingsApp();

  // Omitted fields default both sound and HUD to false (OFF) in v0.17.0.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      clipboard_enabled: true,
    }),
  });

  const soundToggle = document.getElementById("clipboard-feedback-sound-toggle");
  const hudToggle = document.getElementById("clipboard-feedback-hud-toggle");
  const soundLabel = document.querySelector("[for=\"clipboard-feedback-sound-toggle\"]");
  const hudLabel = document.querySelector("[for=\"clipboard-feedback-hud-toggle\"]");

  assert.ok(soundToggle && hudToggle);
  assert.equal(soundToggle.checked, false);
  assert.equal(hudToggle.checked, false);
  assert.equal(
    soundLabel.getAttribute("data-i18n-key"),
    "settings.clipboard_feedback_sound_label"
  );
  assert.equal(
    hudLabel.getAttribute("data-i18n-key"),
    "settings.clipboard_feedback_hud_label"
  );
  assert.equal(soundLabel.textContent, "复制与粘贴提示音");
  assert.equal(hudLabel.textContent, "右下角轻提示");

  // Opt sound ON while HUD stays OFF.
  postedMessages.length = 0;
  soundToggle.checked = true;
  soundToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages, [
    { type: "set_clipboard_feedback", sound: true, hud: false },
  ]);

  // Turn sound OFF and opt HUD ON -> posts { sound: false, hud: true }.
  postedMessages.length = 0;
  soundToggle.checked = false;
  hudToggle.checked = true;
  hudToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages, [
    { type: "set_clipboard_feedback", sound: false, hud: true },
  ]);

  // Host snapshot update re-renders English labels and syncs independent toggle states.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      clipboard_enabled: true,
      clipboard_feedback_sound: true,
      clipboard_feedback_hud: true,
    }),
  });
  assert.equal(soundToggle.checked, true);
  assert.equal(hudToggle.checked, true);
  assert.equal(soundLabel.textContent, "Copy & Paste Sound");
  assert.equal(hudLabel.textContent, "Bottom-Right Notification");
});

test("settings.js Mira one-click discovery handles failure, open discovery + auto-fetch, and auth_required key prompt", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp({ language: "en-US" });

  const existingOpenAi = {
    id: "openai",
    name: "OpenAI",
    base_url: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
    api_format: "openai_chat",
    has_api_key: true,
    active: true,
  };
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      ai_providers: [existingOpenAi],
    }),
  });
  settings.setActiveTab("ai", false);

  assert.equal(settings.dom.aiDiscoverMiraBtn.textContent, "Discover Local Mira");

  // 1. Failure leaves existing providers untouched and renders inline error status.
  postedMessages.length = 0;
  settings.dom.aiDiscoverMiraBtn.dispatchEvent({ type: "click" });
  assert.equal(settings.dom.aiDiscoverMiraBtn.disabled, true);
  assert.deepEqual(postedMessages, [{ type: "discover_mira", base_url: null }]);

  postedMessages.length = 0;
  sendHost({
    type: "mira_discovery_result",
    ok: false,
    version: null,
    openai_base_url: null,
    auth_required: false,
    local_models: 0,
    cloud_providers: 0,
    error: "connection refused",
  });
  assert.equal(settings.dom.aiDiscoverMiraBtn.disabled, false);
  assert.equal(settings.dom.aiDiscoverMiraStatus.hidden, false);
  assert.ok(settings.dom.aiDiscoverMiraStatus.textContent.includes("connection refused"));
  assert.equal(postedMessages.length, 0);
  assert.equal(settings.getSnapshot().ai_providers.length, 1);

  // 2. Success with auth_required=false upserts Mira, shows counts, auto-fetches /v1/models, and auto-picks first model.
  postedMessages.length = 0;
  settings.dom.aiDiscoverMiraBtn.dispatchEvent({ type: "click" });
  assert.deepEqual(postedMessages, [{ type: "discover_mira", base_url: null }]);

  postedMessages.length = 0;
  sendHost({
    type: "mira_discovery_result",
    ok: true,
    version: "0.5.0",
    openai_base_url: "http://127.0.0.1:8003/v1",
    auth_required: false,
    local_models: 2,
    cloud_providers: 0,
    error: null,
  });
  assert.equal(
    settings.dom.aiDiscoverMiraStatus.textContent,
    "Found Mira v0.5.0 (2 local / 0 cloud)"
  );
  assert.deepEqual(postedMessages, [
    {
      type: "save_ai_provider",
      id: null,
      name: "Mira",
      base_url: "http://127.0.0.1:8003/v1",
      model: "",
      api_format: "openai_chat",
      api_key: null,
      clear_api_key: false,
      set_active: true,
    },
    {
      type: "fetch_ai_models",
      base_url: "http://127.0.0.1:8003/v1",
      api_key: null,
    },
  ]);

  postedMessages.length = 0;
  sendHost({
    type: "ai_models_result",
    models: ["mlx-community/Qwen3-8B-4bit", "deepseek/deepseek-chat"],
    error: null,
  });
  assert.equal(settings.dom.aiModelInput.value, "mlx-community/Qwen3-8B-4bit");
  assert.deepEqual(postedMessages, [
    {
      type: "save_ai_provider",
      id: "mira",
      name: "Mira",
      base_url: "http://127.0.0.1:8003/v1",
      model: "mlx-community/Qwen3-8B-4bit",
      api_format: "openai_chat",
      api_key: null,
      clear_api_key: false,
      set_active: true,
    },
  ]);

  // 3. Success with auth_required=true and no saved key focuses API key field and prompts instead of fetching models.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      ai_providers: [],
    }),
  });
  settings.dom.aiModelInput.value = "";
  settings.dom.aiApikeyInput.value = "";
  const focusBefore = settings.dom.aiApikeyInput._focusedCount;
  postedMessages.length = 0;

  sendHost({
    type: "mira_discovery_result",
    ok: true,
    version: "0.5.0",
    openai_base_url: "http://127.0.0.1:8003/v1",
    auth_required: true,
    local_models: 3,
    cloud_providers: 1,
    error: null,
  });
  assert.ok(
    settings.dom.aiDiscoverMiraStatus.textContent.includes(
      "Found Mira v0.5.0 (3 local / 1 cloud)"
    )
  );
  assert.ok(settings.dom.aiDiscoverMiraStatus.textContent.includes("Bearer"));
  assert.equal(settings.dom.aiApikeyInput._focusedCount, focusBefore + 1);
  assert.equal(
    postedMessages.filter((m) => m.type === "fetch_ai_models").length,
    0,
    "must wait for API key before fetching models when auth_required is true"
  );
});

test("settings.js Web Search & Fetch disclosure defaults collapsed/off, validates SearXNG LAN policy, and clears password input on save", () => {
  const { settings, postedMessages, sendHost } = bootRealSettingsApp({ language: "en-US" });

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      allow_lan_http: false,
      web_search_enabled: false,
      web_search_provider: "",
      web_search_base_url: "",
      web_search_allow_fetch: false,
      has_web_search_api_key: false,
    }),
  });
  settings.setActiveTab("ai", false);

  // Collapsed progressive disclosure and default-off privacy state.
  assert.equal(settings.dom.aiWebToolsDisclosure.open, false);
  assert.equal(settings.dom.aiWebToolsEnableToggle.checked, false);
  assert.equal(settings.dom.aiWebSearchKeyBadge.textContent, "No Key");
  assert.equal(settings.dom.aiWebSearchClearKeyWrap.hidden, true);

  // SearXNG rejects LAN HTTP when allow_lan_http is false.
  postedMessages.length = 0;
  settings.dom.aiWebToolsEnableToggle.checked = true;
  settings.dom.aiWebSearchProviderSelect.value = "searxng";
  settings.dom.aiWebSearchBaseurlInput.value = "http://192.168.1.50:8080";
  settings.dom.aiWebSearchForm.dispatchEvent({ type: "submit" });
  assert.equal(
    postedMessages.filter((m) => m.type === "set_web_search_config").length,
    0
  );
  assert.equal(settings.dom.aiWebSearchStatus.hidden, false);

  // Loopback SearXNG succeeds without allow_lan_http; LAN SearXNG succeeds once allow_lan_http is enabled.
  settings.dom.allowLanHttpToggle.checked = true;
  postedMessages.length = 0;
  settings.dom.aiWebSearchForm.dispatchEvent({ type: "submit" });
  assert.deepEqual(postedMessages[0], {
    type: "set_web_search_config",
    enabled: true,
    provider: "searxng",
    base_url: "http://192.168.1.50:8080",
    allow_fetch: true,
    api_key: null,
    clear_api_key: false,
  });

  // Saving Tavily with API key clears raw password value from DOM and displays Key Saved on snapshot.
  postedMessages.length = 0;
  settings.dom.aiWebSearchProviderSelect.value = "tavily";
  settings.dom.aiWebSearchBaseurlInput.value = "";
  settings.dom.aiWebSearchApikeyInput.value = "tvly-secret-key-999";
  settings.dom.aiWebSearchForm.dispatchEvent({ type: "submit" });
  assert.deepEqual(postedMessages[0], {
    type: "set_web_search_config",
    enabled: true,
    provider: "tavily",
    base_url: "",
    allow_fetch: true,
    api_key: "tvly-secret-key-999",
    clear_api_key: false,
  });
  assert.equal(settings.dom.aiWebSearchApikeyInput.value, "");

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "en-US",
      web_search_enabled: true,
      web_search_provider: "tavily",
      web_search_base_url: "",
      web_search_allow_fetch: true,
      has_web_search_api_key: true,
    }),
  });
  assert.equal(settings.dom.aiWebSearchKeyBadge.textContent, "Key Saved");
  assert.equal(settings.dom.aiWebSearchClearKeyWrap.hidden, false);
});

test("v0.16-rc2 settings controls: collapsed tiling hotkeys, browser tab blend default ON, sensitive TTL 90s, and reopen quick tour", () => {
  const { settings, document, postedMessages, sendHost } = bootRealSettingsApp();
  settings.setActiveTab("general", false);

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      clipboard_items: [
        {
          id: "clip-otp",
          kind: "text",
          preview: "OTP 482910",
          text: "482910",
          pinned: false,
          expires_at_ms: 1700090000000,
        },
      ],
    }),
  });

  // 1. Tiling hotkeys disclosure is collapsed by default with all 6 actions unbound, and expiring clip badge renders.
  assert.equal(Boolean(settings.dom.tilingHotkeysDetails.open), false);
  assert.ok(settings.dom.clipboardItemsList.textContent.includes("敏感 · 自动过期"));
  const tilingRows = settings.dom.tilingHotkeysList.querySelectorAll(".kb-row");
  assert.equal(tilingRows.length, 6);
  assert.deepEqual(
    tilingRows.map((r) => r.dataset.tilingAction),
    ["left_half", "right_half", "maximize", "center", "swap", "rotate"]
  );

  // Record a shortcut on `swap`, then clear it.
  postedMessages.length = 0;
  const swapRow = tilingRows.find((r) => r.dataset.tilingAction === "swap");
  const swapRecBtn = swapRow.querySelector(".tiling-hotkey-record-btn");
  const swapClearBtn = swapRow.querySelector(".tiling-hotkey-clear-btn");
  assert.equal(swapClearBtn.disabled, true);

  swapRecBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "set_hotkey_recording", active: true });
  document.dispatchEvent({
    type: "keydown",
    code: "KeyS",
    key: "s",
    ctrlKey: true,
    altKey: true,
    bubbles: true,
  });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_tiling_hotkey",
    action: "swap",
    shortcut: "Ctrl+Alt+S",
  });

  // Host confirms active swap hotkey -> Clear button enables and posts null shortcut on click.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      tiling_hotkey_statuses: {
        swap: { active: true, shortcut: "Ctrl+Alt+S", conflict: null },
      },
    }),
  });
  const activeSwapRow = settings.dom.tilingHotkeysList
    .querySelectorAll(".kb-row")
    .find((r) => r.dataset.tilingAction === "swap");
  const activeClearBtn = activeSwapRow.querySelector(".tiling-hotkey-clear-btn");
  assert.equal(activeClearBtn.disabled, false);
  postedMessages.length = 0;
  activeClearBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_tiling_hotkey",
    action: "swap",
    shortcut: null,
  });

  // 2. Browser tabs section clearly explains zero-extension Win32 UIA across all 6 browsers + blend toggle default ON.
  assert.ok(settings.dom.browserTabsNativeBadge.textContent.includes("Win32 UIA"));
  assert.ok(settings.dom.browserTabsNativeDesc.textContent.includes("--remote-debugging-port"));
  for (const browserName of ["Chrome", "Edge", "Brave", "Vivaldi", "Arc", "Firefox"]) {
    assert.ok(
      settings.dom.browserTabsSupportedRow.textContent.includes(browserName),
      `expected ${browserName} badge in Browser Tabs settings row`
    );
  }
  assert.equal(settings.dom.browserTabsBlendToggle.checked, true);
  postedMessages.length = 0;
  settings.dom.browserTabsBlendToggle.checked = false;
  settings.dom.browserTabsBlendToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_browser_tabs_blend_enabled",
    enabled: false,
  });

  // 3. Clipboard sensitive auto-expiry TTL defaults to 90s and updates cleanly.
  assert.equal(settings.dom.clipboardSensitiveTtlSelect.value, "90");
  postedMessages.length = 0;
  settings.dom.clipboardSensitiveTtlSelect.value = "60";
  settings.dom.clipboardSensitiveTtlSelect.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_clipboard_sensitive_ttl",
    ttl_secs: 60,
  });

  // 4. Open 30s Quick Tour button dispatches open_quick_tour.
  postedMessages.length = 0;
  settings.dom.openQuickTourBtn.click();
  assert.deepEqual(postedMessages.at(-1), { type: "open_quick_tour" });
});

test("v0.17.0 settings controls: panel density & custom width, Explorer FAYT default OFF, and translation style & custom prompt", () => {
  const { settings, document, postedMessages, sendHost } = bootRealSettingsApp();

  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-Hans",
      explorer_fayt_enabled: false,
      panel_layout: {
        density: "standard",
        custom_width: null,
        default_width: 680,
      },
      translation_style: "standard",
      translation_custom_prompt: "",
    }),
  });

  // 1. Panel Density & Custom Width (#175)
  const compactBtn = settings.dom.panelDensitySegmented.querySelector('[data-density="compact"]');
  const standardBtn = settings.dom.panelDensitySegmented.querySelector('[data-density="standard"]');
  assert.ok(compactBtn && standardBtn);
  assert.equal(standardBtn.classList.contains("is-active"), true);
  assert.equal(compactBtn.classList.contains("is-active"), false);

  postedMessages.length = 0;
  compactBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_panel_layout",
    density: "compact",
    custom_width: null,
  });

  postedMessages.length = 0;
  settings.dom.panelWidthRange.value = "620";
  settings.dom.panelWidthRange.dispatchEvent({ type: "input" });
  assert.equal(settings.dom.panelWidthValue.textContent, "620 px");
  settings.dom.panelWidthRange.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_panel_layout",
    density: "compact",
    custom_width: 620,
  });

  postedMessages.length = 0;
  settings.dom.panelWidthResetBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_panel_layout",
    density: "compact",
    custom_width: null,
  });

  // 2. Explorer Find-As-You-Type toggle defaults OFF and has help.explorer_fayt button (#174)
  assert.equal(settings.dom.explorerFaytToggle.checked, false);
  const faytHelpBtn = document.querySelector('[data-help-id="help.explorer_fayt"]');
  assert.ok(faytHelpBtn, "settings.html must mount help.explorer_fayt button");
  postedMessages.length = 0;
  settings.dom.explorerFaytToggle.checked = true;
  settings.dom.explorerFaytToggle.dispatchEvent({ type: "change" });
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_explorer_fayt_enabled",
    enabled: true,
  });

  // 3. Translation Style & Custom Prompt (#178)
  const techBtn = settings.dom.translationStyleSegmented.querySelector('[data-style="technical"]');
  assert.ok(techBtn);
  postedMessages.length = 0;
  techBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_translation_prompt_config",
    style: "technical",
    custom_prompt: "",
  });

  settings.dom.translationCustomPromptInput.value = "Keep API names in English.";
  settings.dom.translationCustomPromptInput.dispatchEvent({ type: "input" });
  assert.equal(settings.dom.translationCustomPromptCount.textContent, "26 / 600");
  postedMessages.length = 0;
  settings.dom.translationCustomPromptSaveBtn.click();
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_translation_prompt_config",
    style: "technical",
    custom_prompt: "Keep API names in English.",
  });

  postedMessages.length = 0;
  settings.dom.translationCustomPromptResetBtn.click();
  assert.equal(settings.dom.translationCustomPromptInput.value, "");
  assert.deepEqual(postedMessages.at(-1), {
    type: "set_translation_prompt_config",
    style: "technical",
    custom_prompt: "",
  });
});

test("settings.js clearly marks semantic search optional and guides users to add/enable Content Folders when missing", () => {
  const { settings, sendHost } = bootRealSettingsApp({ language: "zh-CN" });

  // 1. No content folders -> optional semantic badge on Index tab + prerequisite banner on AI tab.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-CN",
      gemma_semantic_enabled: false,
      index_scope: {
        roots: ["C:\\Users\\Alice"],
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
      },
    }),
  });
  settings.setActiveTab("index", false);
  assert.ok(
    settings.dom.indexSemanticBadge.textContent.includes("可选"),
    "index semantic badge must clarify semantic enhancement is optional when off"
  );

  settings.setActiveTab("ai", false);
  assert.equal(settings.dom.gemmaNoContentBanner.hidden, false);
  assert.ok(settings.dom.gemmaNoContentText.textContent.includes("尚未添加文档内容目录"));
  assert.equal(settings.dom.gemmaGotoContentFoldersBtn.textContent, "前往添加目录");

  // Clicking the jump button routes directly to the Index tab.
  settings.dom.gemmaGotoContentFoldersBtn.click();
  assert.equal(settings.getActiveTab(), "index");

  // 2. Content folders exist, but documents toggle is OFF -> banner guides enabling document indexing.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-CN",
      gemma_semantic_enabled: false,
      index_scope: {
        roots: ["C:\\Users\\Alice"],
        allow: [],
        deny: [],
        documents: false,
        content_roots: ["C:\\Users\\Alice\\Documents"],
        image_ocr: false,
        enable_images: true,
        enable_code: false,
        enable_pdf: true,
        enable_docx: true,
        enable_text: true,
      },
    }),
  });
  settings.setActiveTab("ai", false);
  assert.equal(settings.dom.gemmaNoContentBanner.hidden, false);
  assert.ok(settings.dom.gemmaNoContentText.textContent.includes("启用文档正文内容索引"));
  assert.equal(settings.dom.gemmaGotoContentFoldersBtn.textContent, "前往开启");

  // 3. Content folders configured AND documents enabled -> banner hides cleanly.
  sendHost({
    type: "settings_snapshot",
    ...makeBaseSnapshot({
      locale: "zh-CN",
      gemma_semantic_enabled: false,
      index_scope: {
        roots: ["C:\\Users\\Alice"],
        allow: [],
        deny: [],
        documents: true,
        content_roots: ["C:\\Users\\Alice\\Documents"],
        image_ocr: false,
        enable_images: true,
        enable_code: false,
        enable_pdf: true,
        enable_docx: true,
        enable_text: true,
      },
    }),
  });
  settings.setActiveTab("ai", false);
  assert.equal(settings.dom.gemmaNoContentBanner.hidden, true);
});
