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

function matchesSelector(el, selector) {
  const parts = String(selector || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  for (const part of parts) {
    if (part.startsWith(".")) {
      const classes = part.slice(1).split(".").filter(Boolean);
      if (classes.every((c) => el.classList.contains(c))) return true;
    } else if (part.startsWith("#")) {
      if (el.id === part.slice(1)) return true;
    } else if (part.startsWith("[") && part.endsWith("]")) {
      const inner = part.slice(1, -1).trim();
      const eq = inner.indexOf("=");
      if (eq >= 0) {
        const attr = inner.slice(0, eq).trim();
        const rawVal = inner
          .slice(eq + 1)
          .trim()
          .replace(/^["']|["']$/g, "");
        if (el.getAttribute(attr) === rawVal) return true;
      } else if (el.hasAttribute(inner)) {
        return true;
      }
    } else if (el.tagName === part.toUpperCase()) {
      return true;
    }
  }
  return false;
}

function createFakeNode(tagName, ownerDoc) {
  const listeners = new Map();
  const attrs = new Map();
  const node = {
    nodeType: tagName === "#text" ? 3 : tagName === "#fragment" ? 11 : 1,
    tagName: String(tagName || "DIV").toUpperCase(),
    id: "",
    dataset: {},
    style: {},
    hidden: false,
    disabled: false,
    selected: false,
    value: "",
    title: "",
    parentNode: null,
    childNodes: [],
    classList: createFakeClassList(),
    _text: "",
    get className() {
      return this.classList.toString();
    },
    set className(val) {
      this.classList._set.clear();
      for (const p of String(val || "").split(/\s+/)) {
        if (p) this.classList.add(p);
      }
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
    appendChild(child) {
      if (!child) return child;
      if (child.parentNode && typeof child.remove === "function") child.remove();
      child.parentNode = this;
      this.childNodes.push(child);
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
      if (this.parentNode) this.parentNode.removeChild(this);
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
      else if (key === "value") this.value = val;
      else if (key === "title") this.title = val;
    },
    getAttribute(k) {
      const key = String(k);
      if (key === "class") return this.className;
      if (key === "id") return this.id || null;
      return attrs.has(key) ? attrs.get(key) : null;
    },
    hasAttribute(k) {
      return attrs.has(String(k));
    },
    removeAttribute(k) {
      const key = String(k);
      attrs.delete(key);
      if (key === "hidden") this.hidden = false;
      if (key === "disabled") this.disabled = false;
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
        { preventDefault() {}, stopPropagation() {}, target: this, currentTarget: this },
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

function parseAgentHtml(html, body, ownerDoc) {
  const bodyMatch = html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
  const inner = bodyMatch ? bodyMatch[1] : html;
  const tokenRe = /<!--[\s\S]*?-->|<\/([a-zA-Z0-9:-]+)\s*>|<([a-zA-Z0-9:-]+)([^>]*?)(\/?)>|([^<]+)/g;
  const stack = [body];
  let m;
  while ((m = tokenRe.exec(inner)) !== null) {
    if (m[1]) {
      const closing = m[1].toUpperCase();
      for (let i = stack.length - 1; i >= 1; i--) {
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
        el.setAttribute(attrName, attrVal.replace(/&amp;/g, "&"));
      }
      stack[stack.length - 1].appendChild(el);
      if (!selfClosing) stack.push(el);
    } else if (m[5] && m[5].trim()) {
      const tn = createFakeNode("#text", ownerDoc);
      tn._text = m[5];
      stack[stack.length - 1].appendChild(tn);
    }
  }
}

function bootRealAgentWindow() {
  const byId = new Map();
  const postedMessages = [];
  const webviewListeners = [];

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
      if (sel.startsWith("#") && !/\s/.test(sel)) {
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
  };

  document.documentElement = createFakeNode("HTML", document);
  document.head = createFakeNode("HEAD", document);
  document.body = createFakeNode("BODY", document);
  document.documentElement.appendChild(document.head);
  document.documentElement.appendChild(document.body);

  parseAgentHtml(fs.readFileSync(path.join(UI_DIR, "agent.html"), "utf8"), document.body, document);

  const locales = {
    en: JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/en.json"), "utf8")),
    "zh-Hans": JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/zh-Hans.json"), "utf8")),
  };

  function sendHost(msg) {
    for (const fn of webviewListeners) {
      fn({ data: msg });
    }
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
    TextEncoder,
    URL,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    document,
    navigator: { language: "en-US", clipboard: { writeText: async () => {} } },
    location: { hash: "", href: "https://lumen-ui.invalid/agent.html" },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    chrome: {
      webview: {
        postMessage(msg) {
          postedMessages.push(JSON.parse(JSON.stringify(msg)));
          if (msg && msg.type === "agent_rpc") {
            const req = JSON.parse(msg.payload_json);
            let result = { sessions: [] };
            if (req.op === "get_memory") result = { content: "", max_bytes: 12288 };
            if (req.op === "list_skills") result = { skills: [] };
            queueMicrotask(() => {
              sendHost({
                type: "agent_rpc_reply",
                request_id: msg.request_id,
                result_json: JSON.stringify(result),
                error: null,
              });
            });
          }
        },
        addEventListener(type, fn) {
          if (type === "message") webviewListeners.push(fn);
        },
      },
    },
    __LUMEN_LOCALES__: locales,
    __LUMEN_TEST__: {},
    addEventListener() {},
    removeEventListener() {},
  };
  sandbox.window = sandbox;
  sandbox.globalThis = sandbox;

  const ctx = vm.createContext(sandbox);
  for (const relPath of ["i18n.js", "agent.js"]) {
    const full = path.join(UI_DIR, relPath);
    vm.runInContext(fs.readFileSync(full, "utf8"), ctx, { filename: full });
  }

  return {
    agent: sandbox.window.__LUMEN_TEST__.agent,
    postedMessages,
    sendHost,
  };
}

test("agent.js renders >20 discovered models without truncation, preserves active custom model, caches per provider, and refreshes on demand", () => {
  const { agent, postedMessages, sendHost } = bootRealAgentWindow();
  const { dom, state } = agent;

  assert.ok(dom.providerSelect, "#provider-select exists in agent.html");
  assert.ok(dom.modelSelect, "#agent-model-select exists in agent.html");
  assert.ok(dom.btnRefreshModels, "#btn-refresh-models exists in agent.html");

  postedMessages.length = 0;
  sendHost({
    type: "agent_init_state",
    dark_mode: false,
    locale: "en",
    workspace_dir: "C:\\Work",
    providers: [
      {
        id: "mira",
        name: "Mira",
        base_url: "http://127.0.0.1:8003/v1",
        model: "mlx-community/Qwen3-8B-4bit",
        api_format: "openai_chat",
        has_api_key: false,
        active: true,
      },
      {
        id: "openai",
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "gpt-4o",
        api_format: "openai_chat",
        has_api_key: true,
        active: false,
      },
    ],
    selected_provider_id: "mira",
    selected_model_override: "custom/experimental-finetune",
  });

  // Before discovery completes, active custom model override & configured default are already visible & selected!
  assert.equal(dom.providerSelect.value, "mira");
  assert.equal(dom.modelSelect.value, "custom/experimental-finetune");
  assert.deepEqual(
    dom.modelSelect.options.map((o) => o.value),
    ["custom/experimental-finetune", "mlx-community/Qwen3-8B-4bit"]
  );
  // Lazy auto-fetch triggered once for active provider "mira".
  assert.deepEqual(
    postedMessages.filter((m) => m.type === "fetch_provider_models"),
    [{ type: "fetch_provider_models", provider_id: "mira" }]
  );

  // Return 35 aggregated local + cloud Mira models (strictly > 20 models, zero truncation!).
  const miraModels = Array.from({ length: 35 }, (_, i) => `mira/model-${String(i + 1).padStart(2, "0")}`);
  sendHost({
    type: "provider_models_result",
    provider_id: "mira",
    models: miraModels,
    error: null,
  });

  const renderedValues = dom.modelSelect.options.map((o) => o.value);
  // Custom override + default + 35 discovered models = 37 options, ZERO 20-model cap!
  assert.equal(renderedValues.length, 37);
  assert.equal(renderedValues[0], "custom/experimental-finetune");
  assert.ok(renderedValues.includes("mira/model-35"));
  assert.equal(dom.modelSelect.value, "custom/experimental-finetune");

  // Selecting model #28 updates selectedModelOverride and notifies host via agent_select_model.
  postedMessages.length = 0;
  dom.modelSelect.value = "mira/model-28";
  dom.modelSelect.dispatchEvent({ type: "change" });
  assert.equal(state.selectedModelOverride, "mira/model-28");
  assert.deepEqual(postedMessages, [
    {
      type: "agent_select_model",
      provider_id: "mira",
      model_override: "mira/model-28",
    },
  ]);

  // Switching to "openai" resets model_override, posts agent_select_model, and lazily fetches "openai" models.
  postedMessages.length = 0;
  dom.providerSelect.value = "openai";
  dom.providerSelect.dispatchEvent({ type: "change" });
  assert.equal(state.selectedProviderId, "openai");
  assert.equal(state.selectedModelOverride, null);
  assert.equal(dom.modelSelect.value, "gpt-4o");
  assert.deepEqual(postedMessages, [
    { type: "agent_select_model", provider_id: "openai", model_override: null },
    { type: "fetch_provider_models", provider_id: "openai" },
  ]);

  sendHost({
    type: "provider_models_result",
    provider_id: "openai",
    models: ["gpt-4o", "gpt-4.1-mini", "o3-mini"],
    error: null,
  });
  assert.deepEqual(
    dom.modelSelect.options.map((o) => o.value),
    ["gpt-4o", "gpt-4.1-mini", "o3-mini"]
  );

  // Switching back to "mira" reuses cached 35 models without redundant fetch_provider_models!
  postedMessages.length = 0;
  dom.providerSelect.value = "mira";
  dom.providerSelect.dispatchEvent({ type: "change" });
  assert.equal(
    postedMessages.filter((m) => m.type === "fetch_provider_models").length,
    0,
    "cached provider models should not re-fetch on simple switch back"
  );
  assert.equal(dom.modelSelect.options.length, 36); // default + 35 discovered

  // Clicking Refresh Models button forces re-fetch and updates status banner with model count.
  postedMessages.length = 0;
  dom.btnRefreshModels.click();
  assert.equal(dom.btnRefreshModels.disabled, true);
  assert.deepEqual(postedMessages, [{ type: "fetch_provider_models", provider_id: "mira" }]);

  const refreshedModels = [...miraModels, "mira/model-36-new"];
  sendHost({
    type: "provider_models_result",
    provider_id: "mira",
    models: refreshedModels,
    error: null,
  });
  assert.equal(dom.btnRefreshModels.disabled, false);
  assert.ok(dom.modelSelect.options.map((o) => o.value).includes("mira/model-36-new"));
  assert.ok(dom.statusText.textContent.includes("37") || dom.statusText.textContent.includes("36"));
});
