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
        const rawVal = inner.slice(eq + 1).trim().replace(/^["']|["']$/g, "");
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
    get parentElement() {
      return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null;
    },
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
    replaceChild(newChild, oldChild) {
      const idx = this.childNodes.indexOf(oldChild);
      if (idx < 0) return oldChild;
      if (newChild.parentNode && typeof newChild.remove === "function") {
        newChild.remove();
      }
      oldChild.parentNode = null;
      newChild.parentNode = this;
      this.childNodes[idx] = newChild;
      return oldChild;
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

function createAgentHarness() {
  const byId = new Map();
  const postedMessages = [];
  const webviewListeners = [];
  let rafSeq = 1;
  const rafQueue = new Map();

  // In-memory mock agent session store for RPCs (`list_sessions`, `get_session`, `delete_session`).
  const sessionStore = new Map();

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
        if (id === "btn-stop" || id === "approval-card" || id === "error-banner" || id === "status-banner") {
          el.hidden = true;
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
  };

  const locales = {
    en: JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "locales/en.json"), "utf8")),
  };

  function dispatchHost(msg) {
    for (const fn of webviewListeners) {
      fn({ data: msg });
    }
  }

  function handleRpcMessage(msg) {
    const req = JSON.parse(msg.payload_json);
    let result = null;
    if (req.op === "list_sessions" || req.op === "search_sessions") {
      result = {
        sessions: Array.from(sessionStore.values()).map((entry) => entry.session),
      };
    } else if (req.op === "get_session") {
      const entry = sessionStore.get(req.session_id);
      result = {
        detail: entry
          ? {
              session: entry.session,
              messages: entry.messages,
              tool_runs: entry.tool_runs || [],
            }
          : null,
      };
    } else if (req.op === "delete_session") {
      sessionStore.delete(req.session_id);
      result = { deleted: true };
    } else if (req.op === "get_memory") {
      result = { content: "", max_bytes: 12288 };
    } else if (req.op === "list_skills") {
      result = { skills: [] };
    }
    queueMicrotask(() => {
      dispatchHost({
        type: "agent_rpc_reply",
        request_id: msg.request_id,
        result_json: JSON.stringify(result),
        error: null,
      });
    });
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
    navigator: {
      language: "en-US",
      clipboard: {
        writeText: async () => {},
      },
    },
    location: { hash: "", href: "https://lumen-local.invalid/agent.html" },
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
          if (msg && msg.type === "agent_rpc") {
            handleRpcMessage(msg);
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
    const code = fs.readFileSync(full, "utf8");
    vm.runInContext(code, ctx, { filename: full });
  }

  const agent = sandbox.window.__LUMEN_TEST__.agent;

  function emitAgentEvent(ev) {
    dispatchHost({
      type: "agent_event",
      event_json: JSON.stringify(ev),
    });
  }

  function flushRaf() {
    const entries = Array.from(rafQueue.entries());
    rafQueue.clear();
    for (const [, cb] of entries) cb(Date.now());
  }

  async function flushMicrotasks() {
    for (let i = 0; i < 6; i++) {
      await Promise.resolve();
    }
  }

  function upsertSession(id, title, messages = [], tool_runs = []) {
    sessionStore.set(id, {
      session: { id, title, preview: "", pinned: false, workspace_dir: "C:\\work" },
      messages,
      tool_runs,
    });
  }

  function findSessionItem(sessionId) {
    return agent.dom.sessionList
      .querySelectorAll(".session-item")
      .find((el) => el.dataset.sessionId === sessionId);
  }

  return {
    agent,
    postedMessages,
    sessionStore,
    emitAgentEvent,
    flushRaf,
    flushMicrotasks,
    upsertSession,
    findSessionItem,
  };
}

test("parallel runs: start run 1 -> New Session -> start run 2 concurrently with double-submit guard", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks, upsertSession, findSessionItem } = h;
  const { dom, state, runsById } = agent;

  postedMessages.length = 0;

  // Send prompt 1 from initial draft.
  dom.composerInput.value = "Inspect project A";
  dom.btnSend.click();

  // Pending-start guard blocks double-submit into the same draft before run_started arrives.
  assert.equal(dom.btnSend.disabled, true);
  dom.composerInput.value = "Duplicate submit before run_started";
  dom.btnSend.click();
  const startsAfterFirst = postedMessages.filter((m) => m.type === "agent_start_run");
  assert.equal(startsAfterFirst.length, 1);
  assert.equal(startsAfterFirst[0].prompt, "Inspect project A");
  assert.equal(startsAfterFirst[0].session_id, null);

  // Host starts run-1 on sess-1.
  upsertSession("sess-1", "Project A", [{ id: 1, role: "user", content: "Inspect project A" }]);
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  assert.equal(state.activeSessionId, "sess-1");
  assert.equal(runsById.size, 1);
  assert.equal(dom.btnSend.hidden, true);
  assert.equal(dom.btnStop.hidden, false);

  const s1Item = findSessionItem("sess-1");
  assert.ok(s1Item, "sess-1 should render in sidebar");
  assert.equal(s1Item.classList.contains("is-running"), true);
  assert.ok(s1Item.querySelector(".session-status-badge--running"));

  // Click New Session while run-1 is still running: must NOT cancel run-1.
  dom.btnNewSession.click();
  assert.equal(state.activeSessionId, null);
  assert.equal(runsById.has("run-1"), true);
  assert.equal(postedMessages.filter((m) => m.type === "agent_cancel").length, 0);
  assert.equal(dom.btnSend.hidden, false);
  assert.equal(dom.btnSend.disabled, false);
  assert.equal(dom.btnStop.hidden, true);

  // Start run-2 immediately in the new draft.
  dom.composerInput.value = "Summarize docs B";
  dom.btnSend.click();
  const startsAfterSecond = postedMessages.filter((m) => m.type === "agent_start_run");
  assert.equal(startsAfterSecond.length, 2);
  assert.equal(startsAfterSecond[1].prompt, "Summarize docs B");
  assert.equal(startsAfterSecond[1].session_id, null);

  upsertSession("sess-2", "Docs B", [{ id: 2, role: "user", content: "Summarize docs B" }]);
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();

  assert.equal(state.activeSessionId, "sess-2");
  assert.equal(runsById.size, 2);
  assert.equal(dom.btnSend.hidden, true);
  assert.equal(dom.btnStop.hidden, false);

  // Both sessions show running badges in sidebar.
  assert.ok(findSessionItem("sess-1").querySelector(".session-status-badge--running"));
  assert.ok(findSessionItem("sess-2").querySelector(".session-status-badge--running"));
});

test("switching to New Session before run_started arrives does not hijack the new draft", async () => {
  const h = createAgentHarness();
  const { agent, emitAgentEvent, flushMicrotasks, upsertSession } = h;
  const { dom, state, runsById } = agent;

  // Submit in draft 1, then immediately click New Session (draft 2) before run_started arrives.
  dom.composerInput.value = "Early task 1";
  dom.btnSend.click();
  dom.btnNewSession.click();
  dom.composerInput.value = "Early task 2";
  dom.btnSend.click();

  upsertSession("sess-1", "Early task 1", [{ id: 1, role: "user", content: "Early task 1" }]);
  upsertSession("sess-2", "Early task 2", [{ id: 2, role: "user", content: "Early task 2" }]);

  // run_started for draft 1 arrives while user is on draft 2 -> must NOT hijack activeSessionId.
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();
  assert.equal(state.activeSessionId, null);
  assert.equal(runsById.get("run-1").sessionId, "sess-1");

  // run_started for draft 2 arrives -> binds activeSessionId to sess-2.
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();
  assert.equal(state.activeSessionId, "sess-2");
  assert.equal(runsById.size, 2);
});

test("interleaved text/thinking/tool deltas have zero cross-session bleed and survive switching", async () => {
  const h = createAgentHarness();
  const { agent, emitAgentEvent, flushRaf, flushMicrotasks, upsertSession } = h;
  const { dom, state, runsById } = agent;

  upsertSession("sess-1", "Alpha", [{ id: 1, role: "user", content: "Alpha task" }]);
  upsertSession("sess-2", "Beta", [{ id: 2, role: "user", content: "Beta task" }]);

  // Start run-1 on sess-1, then switch to New Session and start run-2 on sess-2.
  dom.composerInput.value = "Alpha task";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Beta task";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();

  // Interleave events across run-1 (background) and run-2 (visible).
  emitAgentEvent({ type: "thinking_delta", run_id: "run-1", session_id: "sess-1", delta: "ALPHA_THINK" });
  emitAgentEvent({ type: "thinking_delta", run_id: "run-2", session_id: "sess-2", delta: "BETA_THINK" });
  emitAgentEvent({
    type: "tool_start",
    run_id: "run-1",
    session_id: "sess-1",
    tool_call_id: "tc-a1",
    tool_name: "read_file",
    risk_level: "L0",
    summary: "reading alpha1.rs",
  });
  emitAgentEvent({
    type: "tool_start",
    run_id: "run-1",
    session_id: "sess-1",
    tool_call_id: "tc-a2",
    tool_name: "read_file",
    risk_level: "L0",
    summary: "reading alpha2.rs",
  });
  emitAgentEvent({
    type: "tool_output_delta",
    run_id: "run-1",
    session_id: "sess-1",
    tool_call_id: "tc-a1",
    chunk: "alpha1 chunk",
  });
  // Complete tc-a1 by exact tool_call_id even though two read_file calls are running.
  emitAgentEvent({
    type: "tool_done",
    run_id: "run-1",
    session_id: "sess-1",
    tool_call_id: "tc-a1",
    tool_run: {
      id: "tr-a1",
      tool_name: "read_file",
      risk_level: "L0",
      status: "ok",
      output_summary: "alpha1 done",
      duration_ms: 12,
    },
  });
  emitAgentEvent({
    type: "tool_start",
    run_id: "run-2",
    session_id: "sess-2",
    tool_call_id: "tc-b1",
    tool_name: "list_dir",
    risk_level: "L0",
    summary: "listing beta/",
  });
  emitAgentEvent({ type: "text_delta", run_id: "run-1", session_id: "sess-1", delta: "ALPHA_ANSWER_PART_1 " });
  emitAgentEvent({ type: "text_delta", run_id: "run-2", session_id: "sess-2", delta: "BETA_ANSWER_ONLY" });
  emitAgentEvent({ type: "text_delta", run_id: "run-1", session_id: "sess-1", delta: "ALPHA_ANSWER_PART_2" });

  flushRaf();

  // Visible DOM (sess-2) must contain ONLY beta content and zero alpha content.
  const liveBetaText = dom.timeline.querySelector(".timeline-live").textContent;
  assert.ok(liveBetaText.includes("BETA_ANSWER_ONLY"));
  assert.ok(liveBetaText.includes("BETA_THINK"));
  assert.ok(liveBetaText.includes("list_dir"));
  assert.equal(liveBetaText.includes("ALPHA_ANSWER"), false);
  assert.equal(liveBetaText.includes("ALPHA_THINK"), false);
  assert.equal(liveBetaText.includes("alpha1"), false);

  // Verify tool_done matched tc-a1 specifically while tc-a2 stayed running.
  const run1 = runsById.get("run-1");
  assert.equal(run1.liveTools[0].status, "ok");
  assert.equal(run1.liveTools[0].output_summary, "alpha1 done");
  assert.equal(run1.liveTools[1].status, "running");

  // Switch to sess-1: live stream for run-1 is restored into DOM with zero beta bleed.
  await agent.selectSession("sess-1");
  const liveAlphaText = dom.timeline.querySelector(".timeline-live").textContent;
  assert.equal(state.activeSessionId, "sess-1");
  assert.ok(liveAlphaText.includes("ALPHA_ANSWER_PART_1 ALPHA_ANSWER_PART_2"));
  assert.ok(liveAlphaText.includes("ALPHA_THINK"));
  assert.ok(liveAlphaText.includes("alpha1 done"));
  assert.equal(liveAlphaText.includes("BETA_ANSWER_ONLY"), false);
  assert.equal(liveAlphaText.includes("BETA_THINK"), false);

  // Switch back to sess-2: run-2 live stream is still intact.
  await agent.selectSession("sess-2");
  const liveBetaRestored = dom.timeline.querySelector(".timeline-live").textContent;
  assert.ok(liveBetaRestored.includes("BETA_ANSWER_ONLY"));
  assert.equal(liveBetaRestored.includes("ALPHA_ANSWER"), false);
});

test("cancelling run 2 does not affect run 1", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushRaf, flushMicrotasks, upsertSession, findSessionItem } = h;
  const { dom, runsById } = agent;

  upsertSession("sess-1", "Run One", [{ id: 1, role: "user", content: "One" }]);
  upsertSession("sess-2", "Run Two", [{ id: 2, role: "user", content: "Two" }]);

  dom.composerInput.value = "One";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Two";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();

  postedMessages.length = 0;

  // Click Stop while viewing sess-2 -> cancels ONLY run-2.
  dom.btnStop.click();
  const cancels = postedMessages.filter((m) => m.type === "agent_cancel");
  assert.equal(cancels.length, 1);
  assert.equal(cancels[0].run_id, "run-2");

  // Host confirms run-2 cancelled.
  emitAgentEvent({
    type: "turn_done",
    run_id: "run-2",
    session_id: "sess-2",
    answer: "",
    cancelled: true,
  });
  await flushMicrotasks();

  assert.equal(runsById.has("run-2"), false);
  assert.equal(runsById.has("run-1"), true);
  assert.equal(dom.btnSend.hidden, false);
  assert.equal(dom.btnStop.hidden, true);

  // Sidebar badge cleared on sess-2, preserved on sess-1.
  assert.equal(findSessionItem("sess-2").querySelector(".session-status-badge"), null);
  assert.ok(findSessionItem("sess-1").querySelector(".session-status-badge--running"));

  // run-1 continues streaming normally.
  emitAgentEvent({ type: "text_delta", run_id: "run-1", session_id: "sess-1", delta: "Still alive!" });
  await agent.selectSession("sess-1");
  flushRaf();
  assert.equal(dom.btnStop.hidden, false);
  assert.ok(dom.timeline.querySelector(".timeline-live").textContent.includes("Still alive!"));
});

test("background approval_required surfaces prompt and amber badge without losing sibling run", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks, upsertSession, findSessionItem } = h;
  const { dom, state, runsById } = agent;

  upsertSession("sess-1", "Needs Approval", [{ id: 1, role: "user", content: "Run shell" }]);
  upsertSession("sess-2", "Sibling Stream", [{ id: 2, role: "user", content: "Write summary" }]);

  dom.composerInput.value = "Run shell";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Write summary";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();
  emitAgentEvent({ type: "text_delta", run_id: "run-2", session_id: "sess-2", delta: "Sibling still streaming" });

  // While user views sess-2, background run-1 requests approval.
  emitAgentEvent({
    type: "approval_required",
    prompt: {
      run_id: "run-1",
      session_id: "sess-1",
      approval_id: "appr-99",
      tool_call_id: "tc-99",
      tool_name: "run_shell",
      risk_level: "L2",
      title: "Install ripgrep",
      command_preview: "winget install BurntSushi.ripgrep",
      cwd: "C:\\work",
      timeout_secs: 60,
      requires_terminal_handoff: false,
    },
  });
  await flushMicrotasks();

  // UI switched to sess-1 to surface approval, while run-2 remains intact in runsById.
  assert.equal(state.activeSessionId, "sess-1");
  assert.equal(dom.approvalCard.hidden, false);
  assert.equal(dom.approvalTitle.textContent, "Install ripgrep");
  assert.equal(runsById.has("run-2"), true);
  assert.equal(runsById.get("run-2").streamingText, "Sibling still streaming");

  // Sidebar shows amber approval badge on sess-1 and running spinner on sess-2.
  const s1Item = findSessionItem("sess-1");
  const s2Item = findSessionItem("sess-2");
  assert.equal(s1Item.classList.contains("has-approval"), true);
  assert.ok(s1Item.querySelector(".session-status-badge--approval"));
  assert.ok(s2Item.querySelector(".session-status-badge--running"));

  // Approving clears pendingApproval on run-1, reverts sess-1 badge to running spinner, keeps run-2.
  postedMessages.length = 0;
  dom.btnAllow.click();
  assert.equal(dom.approvalCard.hidden, true);
  assert.equal(runsById.get("run-1").pendingApproval, null);
  assert.equal(findSessionItem("sess-1").classList.contains("has-approval"), false);
  assert.ok(findSessionItem("sess-1").querySelector(".session-status-badge--running"));
  assert.deepEqual(JSON.parse(JSON.stringify(postedMessages[0])), {
    type: "agent_approve",
    run_id: "run-1",
    approval_id: "appr-99",
    decision: "allow_once",
    note: null,
  });

  // Switching back to sess-2 restores run-2 live stream cleanly.
  await agent.selectSession("sess-2");
  assert.ok(dom.timeline.querySelector(".timeline-live").textContent.includes("Sibling still streaming"));
});

test("empty-run_id error clears pending-start guard and shows error without clobbering active runs", async () => {
  const h = createAgentHarness();
  const { agent, emitAgentEvent, flushMicrotasks, upsertSession, findSessionItem } = h;
  const { dom, runsById } = agent;

  upsertSession("sess-1", "Healthy Run", [{ id: 1, role: "user", content: "Keep going" }]);
  dom.composerInput.value = "Keep going";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  emitAgentEvent({ type: "text_delta", run_id: "run-1", session_id: "sess-1", delta: "Healthy output" });
  await flushMicrotasks();

  // Open new session and attempt to launch another run that fails with empty run_id.
  dom.btnNewSession.click();
  dom.composerInput.value = "Will fail to start";
  dom.btnSend.click();
  assert.equal(dom.btnSend.disabled, true);

  emitAgentEvent({
    type: "error",
    run_id: "",
    code: "start_failed",
    message: "Provider unavailable",
  });
  await flushMicrotasks();

  // Error banner is shown with plain-language headline and raw detail in collapsed Details,
  // while run-1 is completely untouched.
  assert.equal(dom.errorBanner.hidden, false);
  assert.equal(dom.errorText.textContent, "Something went wrong while running your request");
  assert.equal(dom.errorDetailsText.textContent, "Provider unavailable");
  assert.equal(dom.errorDetailsPanel.hidden, true);
  assert.equal(dom.btnSend.hidden, false);
  assert.equal(dom.btnSend.disabled, false);
  assert.equal(runsById.has("run-1"), true);
  assert.equal(runsById.get("run-1").streamingText, "Healthy output");
  assert.ok(findSessionItem("sess-1").querySelector(".session-status-badge--running"));
});

test("deleting a session with an active run cancels that run and removes it without disturbing siblings", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks, upsertSession, findSessionItem } = h;
  const { dom, state, runsById } = agent;

  upsertSession("sess-1", "Delete Me", [{ id: 1, role: "user", content: "Task 1" }]);
  upsertSession("sess-2", "Keep Me", [{ id: 2, role: "user", content: "Task 2" }]);

  dom.composerInput.value = "Task 1";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Task 2";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" });
  await flushMicrotasks();

  postedMessages.length = 0;

  // Delete background running sess-1 via its delete button in sidebar.
  const s1Item = findSessionItem("sess-1");
  const buttons = s1Item.querySelectorAll(".mini-btn");
  const delBtn = buttons[buttons.length - 1];
  delBtn.click();
  await flushMicrotasks();

  const cancels = postedMessages.filter((m) => m.type === "agent_cancel");
  assert.equal(cancels.length, 1);
  assert.equal(cancels[0].run_id, "run-1");
  assert.equal(runsById.has("run-1"), false);
  assert.equal(runsById.has("run-2"), true);
  assert.equal(state.activeSessionId, "sess-2");
  assert.equal(dom.btnStop.hidden, false);
});

test("pre-run_started error with non-empty run_id clears pendingStarts for drafts and background sessions", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks, upsertSession } = h;
  const { dom, state, runsById } = agent;

  upsertSession("sess-1", "Active Run", [{ id: 1, role: "user", content: "Task 1" }]);
  upsertSession("sess-2", "Idle Session", [{ id: 2, role: "user", content: "Old msg" }]);

  // Start healthy run-1 on sess-1.
  dom.composerInput.value = "Task 1";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" });
  await flushMicrotasks();

  // Case 1: New draft fails before run_started with non-empty run_id and session_id: null.
  dom.btnNewSession.click();
  dom.composerInput.value = "Failing draft";
  dom.btnSend.click();
  assert.equal(dom.btnSend.disabled, true);
  assert.equal(state.pendingStarts.length, 1);

  emitAgentEvent({
    type: "error",
    run_id: "run-draft-fail",
    code: "create_session_failed",
    message: "Failed to create session",
  });
  await flushMicrotasks();

  assert.equal(state.pendingStarts.length, 0);
  assert.equal(dom.btnSend.disabled, false);
  assert.equal(dom.errorBanner.hidden, false);
  assert.equal(dom.errorText.textContent, "Something went wrong while running your request");
  assert.equal(dom.errorDetailsText.textContent, "Failed to create session");
  assert.equal(runsById.has("run-1"), true);

  // Case 2: Start in existing sess-2, switch back to sess-1 before run_started, then sess-2 fails pre-run_started.
  await agent.selectSession("sess-2");
  dom.composerInput.value = "Will fail claim_session";
  dom.btnSend.click();
  assert.equal(dom.btnSend.disabled, true);
  assert.equal(state.pendingStarts.length, 1);

  await agent.selectSession("sess-1");
  dom.errorBanner.hidden = true;
  dom.errorText.textContent = "";

  emitAgentEvent({
    type: "error",
    run_id: "run-s2-fail",
    session_id: "sess-2",
    code: "claim_session_failed",
    message: "Session already locked",
  });
  await flushMicrotasks();

  // Background pendingStart cleared without hijacking sess-1's banner or Stop button.
  assert.equal(state.pendingStarts.length, 0);
  assert.equal(dom.errorBanner.hidden, true);
  assert.equal(dom.btnStop.hidden, false);
  assert.equal(runsById.has("run-1"), true);

  // Switching back to sess-2 must allow submitting again (not permanently disabled).
  await agent.selectSession("sess-2");
  assert.equal(dom.btnSend.hidden, false);
  assert.equal(dom.btnSend.disabled, false);

  // Case 3: Trailing error for an unknown/deleted session_id does NOT steal an unrelated draft pendingStart.
  dom.btnNewSession.click();
  postedMessages.length = 0;
  dom.composerInput.value = "Fresh draft";
  dom.btnSend.click();
  assert.equal(state.pendingStarts.length, 1);
  emitAgentEvent({
    type: "error",
    run_id: "run-deleted-old",
    session_id: "sess-deleted",
    code: "cancelled",
    message: "Cancelled",
  });
  assert.equal(state.pendingStarts.length, 1);
  assert.equal(dom.btnSend.disabled, true);
});

test("IME composition guards Enter key in Agent composer so pinyin confirm never submits", () => {
  const h = createAgentHarness();
  const { agent, postedMessages } = h;
  const { dom } = agent;
  postedMessages.length = 0;

  dom.composerInput.value = "nihao";
  const countRuns = () => postedMessages.filter((m) => m && m.type === "agent_start_run").length;

  // 1. Native isComposing flag blocks Enter.
  let prevented = false;
  dom.composerInput.dispatchEvent({
    type: "keydown",
    key: "Enter",
    shiftKey: false,
    isComposing: true,
    keyCode: 13,
    preventDefault() {
      prevented = true;
    },
  });
  assert.equal(countRuns(), 0);
  assert.equal(prevented, false);

  // 2. WebView2/Chromium keyCode 229 or key="Process" blocks Enter.
  dom.composerInput.dispatchEvent({
    type: "keydown",
    key: "Enter",
    shiftKey: false,
    isComposing: false,
    keyCode: 229,
    preventDefault() {},
  });
  dom.composerInput.dispatchEvent({
    type: "keydown",
    key: "Process",
    shiftKey: false,
    isComposing: false,
    keyCode: 13,
    preventDefault() {},
  });
  assert.equal(countRuns(), 0);

  // 3.compositionstart..compositionend bracket blocks Enter even without event flags.
  dom.composerInput.dispatchEvent({ type: "compositionstart" });
  dom.composerInput.dispatchEvent({
    type: "keydown",
    key: "Enter",
    shiftKey: false,
    isComposing: false,
    keyCode: 13,
    preventDefault() {},
  });
  assert.equal(countRuns(), 0);

  // 4. After compositionend, normal Enter submits cleanly.
  dom.composerInput.dispatchEvent({ type: "compositionend" });
  dom.composerInput.dispatchEvent({
    type: "keydown",
    key: "Enter",
    shiftKey: false,
    isComposing: false,
    keyCode: 13,
    preventDefault() {
      prevented = true;
    },
  });
  assert.equal(prevented, true);
  assert.equal(countRuns(), 1);
});

test("structured rate_limited and server_error show Retry, Details, Dismiss and retry once without duplicating user bubble", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks, upsertSession } = h;
  const { dom, state } = agent;

  dom.composerInput.value = "Summarize the failing unit tests in src/agent";
  dom.btnSend.click();
  assert.equal(state.messages.filter((m) => m.role === "user").length, 1);

  upsertSession("sess-rl", "Inspect build logs", [
    { id: 1, role: "user", content: "Summarize the failing unit tests in src/agent" },
  ]);
  emitAgentEvent({ type: "run_started", run_id: "run-rl-1", session_id: "sess-rl", mode: "workspace_agent" });
  emitAgentEvent({
    type: "error",
    run_id: "run-rl-1",
    session_id: "sess-rl",
    code: "rate_limited",
    message: 'HTTP 429: {"error":{"message":"Rate limit reached; retry-after: 15"}}',
    retryable: true,
    suggested_action: "wait_and_retry",
    retry_after_secs: 15,
    technical_detail: 'HTTP 429: {"error":{"message":"Rate limit reached; retry-after: 15"}}',
  });
  await flushMicrotasks();

  assert.equal(dom.errorBanner.hidden, false);
  assert.equal(dom.errorText.textContent, "Model service is temporarily rate-limited");
  assert.ok(dom.errorHint.textContent.includes("15s"), "hint should include retry_after_secs");
  assert.ok(!dom.errorText.textContent.includes("HTTP 429"), "headline must not leak raw HTTP string");
  assert.equal(dom.btnErrorRetry.hidden, false);
  assert.equal(dom.btnErrorSettings.hidden, true);
  assert.equal(dom.btnErrorDetails.hidden, false);
  assert.equal(dom.errorDetailsPanel.hidden, true);

  // Expanding Details reveals full technical text without truncation
  dom.btnErrorDetails.click();
  assert.equal(dom.errorDetailsPanel.hidden, false);
  assert.equal(dom.btnErrorDetails.getAttribute("aria-expanded"), "true");
  assert.ok(dom.errorDetailsText.textContent.includes("HTTP 429"));

  // Clicking Retry re-submits once with saved prompt, clears banner, and does NOT duplicate user bubble
  postedMessages.length = 0;
  dom.btnErrorRetry.click();
  const starts = postedMessages.filter((m) => m.type === "agent_start_run");
  assert.equal(starts.length, 1);
  assert.equal(starts[0].prompt, "Summarize the failing unit tests in src/agent");
  assert.equal(starts[0].session_id, "sess-rl");
  assert.equal(dom.errorBanner.hidden, true);
  assert.equal(
    state.messages.filter((m) => m.role === "user").length,
    1,
    "Retry must not duplicate the user bubble"
  );
});

test("auth, provider_unconfigured, and unsupported_transport show AI Settings instead of Retry; active_run hides internal IDs", async () => {
  const h = createAgentHarness();
  const { agent, postedMessages, emitAgentEvent, flushMicrotasks } = h;
  const { dom } = agent;

  // 1. Auth 401 -> AI Settings primary, Retry hidden
  dom.composerInput.value = "Check repo";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-auth", session_id: null, mode: "workspace_agent" });
  emitAgentEvent({
    type: "error",
    run_id: "run-auth",
    code: "auth",
    message: "HTTP 401: invalid_api_key",
    retryable: false,
    suggested_action: "open_settings",
    technical_detail: "HTTP 401: invalid_api_key",
  });
  await flushMicrotasks();

  assert.equal(dom.errorBanner.hidden, false);
  assert.equal(dom.errorText.textContent, "Authentication failed");
  assert.equal(dom.btnErrorSettings.hidden, false);
  assert.equal(dom.btnErrorRetry.hidden, true);
  assert.equal(dom.btnErrorDetails.hidden, false);

  postedMessages.length = 0;
  dom.btnErrorSettings.click();
  assert.ok(postedMessages.some((m) => m.type === "open_settings" && m.tab === "ai"));

  // Dismiss clears banner immediately
  dom.btnErrorDismiss.click();
  assert.equal(dom.errorBanner.hidden, true);

  // 2. Active-run conflict hides internal session/run IDs from headline and hint
  dom.composerInput.value = "Concurrent prompt";
  dom.btnSend.click();
  emitAgentEvent({
    type: "error",
    run_id: "",
    code: "active_run",
    message: "session 'sess_secret_99' already has an active run (run_internal_77)",
    retryable: true,
    suggested_action: "wait_and_retry",
    technical_detail: "session 'sess_secret_99' already has an active run (run_internal_77)",
  });
  await flushMicrotasks();

  assert.equal(dom.errorBanner.hidden, false);
  assert.equal(dom.errorText.textContent, "Another request is still running in this chat");
  assert.ok(!dom.errorText.textContent.includes("sess_secret_99"));
  assert.ok(!dom.errorText.textContent.includes("run_internal_77"));
  assert.ok(!dom.errorHint.textContent.includes("sess_secret_99"));
  assert.equal(dom.btnErrorRetry.hidden, false);
  assert.equal(dom.btnErrorSettings.hidden, true);
  assert.ok(dom.errorDetailsText.textContent.includes("sess_secret_99"));

  // 3. Unsupported transport hides Rust transport names from headline and highlights AI Settings
  dom.btnErrorDismiss.click();
  dom.composerInput.value = "Remote prompt";
  dom.btnSend.click();
  emitAgentEvent({
    type: "error",
    run_id: "",
    code: "unsupported_transport",
    message: "HTTPS provider requires native host transport (URLSession / WinHTTP)",
    retryable: false,
    suggested_action: "open_settings",
    technical_detail: "HTTPS provider requires native host transport (URLSession / WinHTTP)",
  });
  await flushMicrotasks();

  assert.equal(dom.errorText.textContent, "Provider connection type is not supported");
  assert.ok(!dom.errorText.textContent.includes("URLSession"));
  assert.ok(!dom.errorText.textContent.includes("WinHTTP"));
  assert.equal(dom.btnErrorSettings.hidden, false);
  assert.equal(dom.btnErrorRetry.hidden, true);
});

