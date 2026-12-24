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

function createAgentHarness(skills = []) {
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
        if (
          id === "btn-stop" ||
          id === "approval-card" ||
          id === "error-banner" ||
          id === "status-banner" ||
          id === "btn-jump-bottom" ||
          id === "mention-popover" ||
          id === "attachment-strip"
        ) {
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
    } else if (req.op === "rename_session") {
      const entry = sessionStore.get(req.session_id);
      if (entry) {
        entry.session.title = req.title;
        result = { updated: true };
      } else {
        result = { updated: false };
      }
    } else if (req.op === "get_memory") {
      result = { content: "", max_bytes: 12288 };
    } else if (req.op === "list_skills") {
      result = { skills };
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
        postMessageWithAdditionalObjects(msg, additionalObjects) {
          postedMessages.push(Object.assign({}, msg, { _additionalObjects: additionalObjects }));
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

  function emitAgentEvent(ev, requestId = null) {
    dispatchHost({
      type: "agent_event",
      event_json: JSON.stringify(ev),
      request_id: requestId,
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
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
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
  await flushMicrotasks();
  assert.equal(state.activeSessionId, null);
  assert.equal(runsById.get("run-1").sessionId, "sess-1");

  // run_started for draft 2 arrives -> binds activeSessionId to sess-2.
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Beta task";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Two";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Write summary";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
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
  }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
  await flushMicrotasks();

  dom.btnNewSession.click();
  dom.composerInput.value = "Task 2";
  dom.btnSend.click();
  emitAgentEvent({ type: "run_started", run_id: "run-2", session_id: "sess-2", mode: "workspace_agent" }, 2);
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
  emitAgentEvent({ type: "run_started", run_id: "run-1", session_id: "sess-1", mode: "workspace_agent" }, 1);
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
  }, 2);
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
  }, 3);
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

test("@ mention autocomplete debounces lookup, navigates with keyboard, attaches file, and inserts @filename", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const h = createAgentHarness();
  const { agent, postedMessages } = h;
  const { dom, state } = agent;
  postedMessages.length = 0;

  dom.composerInput.value = "Compare @rel";
  dom.composerInput.selectionStart = dom.composerInput.value.length;
  dom.composerInput.dispatchEvent({ type: "input" });

  // Debounced at 80ms: should not fire synchronously
  assert.equal(
    postedMessages.filter((m) => m && m.type === "agent_search_files").length,
    0
  );

  t.mock.timers.tick(80);
  const searchMsgs = postedMessages.filter((m) => m && m.type === "agent_search_files");
  assert.equal(searchMsgs.length, 1);
  assert.equal(searchMsgs[0].query, "rel");
  assert.equal(searchMsgs[0].limit, 6);

  // Return 7 hits from host -> UI must cap rendered list at 6
  const hits = Array.from({ length: 7 }, (_, i) => ({
    path: `C:\\Users\\dev\\Documents\\release-${i}.md`,
    name: `release-${i}.md`,
    parent: "~/Documents",
    kind: "file",
  }));
  agent.handleHostMessage({
    type: "agent_search_files_result",
    request_id: searchMsgs[0].request_id,
    query: "rel",
    hits,
  });

  assert.equal(dom.mentionPopover.hidden, false);
  const renderedItems = dom.mentionList.querySelectorAll(".mention-item");
  assert.equal(renderedItems.length, 6);
  assert.equal(renderedItems[0].classList.contains("active"), true);

  // ArrowDown moves selection to second item; Enter attaches it without sending prompt
  dom.composerInput.dispatchEvent({ type: "keydown", key: "ArrowDown", shiftKey: false });
  assert.equal(state.mentionSelectedIndex, 1);
  dom.composerInput.dispatchEvent({ type: "keydown", key: "Enter", shiftKey: false });

  assert.equal(dom.mentionPopover.hidden, true);
  assert.equal(dom.composerInput.value, "Compare @release-1.md ");
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Users\\dev\\Documents\\release-1.md"]);
  assert.equal(dom.attachmentStrip.hidden, false);
  assert.equal(dom.attachmentStrip.querySelectorAll(".attachment-chip").length, 1);
  assert.equal(
    postedMessages.filter((m) => m && m.type === "agent_start_run").length,
    0,
    "Enter while picking a mention must not submit the prompt"
  );
});

test("drag-and-drop highlights composer, deduplicates chips, reports cloud rejection, and sends attached_files", () => {
  const h = createAgentHarness();
  const { agent, postedMessages } = h;
  const { dom, state } = agent;
  postedMessages.length = 0;

  // AskAgentWithFiles handoff via agent_init_state renders initial chips
  agent.handleHostMessage({
    type: "agent_init_state",
    dark_mode: false,
    locale: "en",
    workspace_dir: "C:\\Work",
    attached_files: ["C:\\Work\\architecture.md"],
  });
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Work\\architecture.md"]);
  assert.equal(dom.attachmentStrip.hidden, false);

  // Drag enter highlights drop target
  const fakeFile = { name: "metrics.csv", path: "C:\\Work\\metrics.csv" };
  dom.composer.ownerDocument = null;
  h.agent.dom.composer.classList.remove("drop-targeted");
  // Dispatch on document.body (where drop listeners are attached)
  const body = dom.composer.parentNode;
  body.dispatchEvent({
    type: "dragenter",
    dataTransfer: { types: ["Files"], files: [fakeFile] },
  });
  assert.equal(dom.composer.classList.contains("drop-targeted"), true);

  // Drop posts additional objects to WebView2 host and clears highlight
  body.dispatchEvent({
    type: "drop",
    dataTransfer: { types: ["Files"], files: [fakeFile] },
  });
  assert.equal(dom.composer.classList.contains("drop-targeted"), false);
  const dropMsgs = postedMessages.filter((m) => m && m.type === "agent_drop_files");
  assert.equal(dropMsgs.length, 1);
  assert.equal(dropMsgs[0]._additionalObjects.length, 1);

  // Host replies with deduplicated resident file + rejected cloud placeholder
  agent.handleHostMessage({
    type: "agent_dropped_files",
    draft_id: dropMsgs[0].draft_id,
    accepted: ["C:\\Work\\metrics.csv", "c:\\work\\architecture.md"],
    rejected: [
      {
        path: "C:\\OneDrive\\cloud-only.docx",
        name: "cloud-only.docx",
        reason: "cloud_placeholder",
      },
    ],
  });
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Work\\architecture.md", "C:\\Work\\metrics.csv"]);
  assert.equal(dom.attachmentStrip.querySelectorAll(".attachment-chip").length, 2);
  assert.equal(dom.statusBanner.hidden, false);
  assert.ok(dom.statusText.textContent.includes("1"));

  // Removing a chip removes it from state
  const removeButtons = dom.attachmentStrip.querySelectorAll(".attachment-chip-remove");
  removeButtons[0].click();
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Work\\metrics.csv"]);

  // Sending prompt passes attached_files to agent_start_run and clears strip
  dom.composerInput.value = "Summarize metrics";
  agent.sendPrompt();
  const runMsgs = postedMessages.filter((m) => m && m.type === "agent_start_run");
  assert.equal(runMsgs.length, 1);
  assert.deepEqual(Array.from(runMsgs[0].attached_files), ["C:\\Work\\metrics.csv"]);
  assert.deepEqual(Array.from(state.attachedFiles), []);
  assert.equal(dom.attachmentStrip.hidden, true);
});

test("Jump to bottom capsule appears when scrolled > 96px above bottom and scrolls to bottom on click", () => {
  const h = createAgentHarness();
  const { agent } = h;
  const { dom, state } = agent;

  // Empty timeline keeps capsule hidden even if scroll geometry is non-zero
  dom.timeline.scrollHeight = 1200;
  dom.timeline.clientHeight = 300;
  dom.timeline.scrollTop = 100;
  dom.timeline.dispatchEvent({ type: "scroll" });
  assert.equal(dom.btnJumpBottom.hidden, true);

  // Add a message -> scrolled > 96px up reveals capsule
  state.messages.push({ id: 1, role: "user", content: "Hello" });
  dom.timeline.dispatchEvent({ type: "scroll" });
  assert.equal(dom.btnJumpBottom.hidden, false);

  // Clicking Jump to bottom scrolls to bottom and hides capsule
  dom.btnJumpBottom.click();
  assert.equal(dom.timeline.scrollTop, 1200);
  assert.equal(dom.btnJumpBottom.hidden, true);
});

test("inline session rename saves via rename_session RPC on Enter and cancels on Escape", async () => {
  const h = createAgentHarness();
  const { agent, sessionStore, postedMessages, flushMicrotasks } = h;
  const { dom } = agent;

  sessionStore.set("sess-rename-1", {
    session: { id: "sess-rename-1", title: "Original Title", pinned: false, preview: "hi" },
    messages: [],
    tool_runs: [],
  });
  agent.handleHostMessage({
    type: "agent_init_state",
    dark_mode: false,
    locale: "en",
    workspace_dir: "C:\\Work",
  });
  await flushMicrotasks();

  // Trigger rename via button -> Escape cancels without calling rename_session
  const renameBtn = dom.sessionList.querySelector(".session-rename-btn");
  assert.ok(renameBtn, "rename button must be rendered on session row");
  renameBtn.click();
  let renameInput = dom.sessionList.querySelector(".session-rename-input");
  assert.ok(renameInput, "inline rename input must appear");
  assert.equal(renameInput.value, "Original Title");

  renameInput.value = "Discarded Draft";
  renameInput.dispatchEvent({ type: "input" });
  renameInput.dispatchEvent({ type: "keydown", key: "Escape" });
  assert.equal(dom.sessionList.querySelector(".session-rename-input"), null);
  assert.equal(sessionStore.get("sess-rename-1").session.title, "Original Title");

  // Trigger rename again -> edit and press Enter -> persists via rename_session RPC
  postedMessages.length = 0;
  dom.sessionList.querySelector(".session-rename-btn").click();
  renameInput = dom.sessionList.querySelector(".session-rename-input");
  renameInput.value = "Q4 release checklist";
  renameInput.dispatchEvent({ type: "input" });
  renameInput.dispatchEvent({ type: "keydown", key: "Enter" });
  await flushMicrotasks();

  const rpcMsgs = postedMessages
    .filter((m) => m && m.type === "agent_rpc")
    .map((m) => JSON.parse(m.payload_json));
  assert.ok(
    rpcMsgs.some(
      (r) => r.op === "rename_session" && r.session_id === "sess-rename-1" && r.title === "Q4 release checklist"
    ),
    "must invoke rename_session RPC with updated title"
  );
  assert.equal(sessionStore.get("sess-rename-1").session.title, "Q4 release checklist");
  assert.ok(dom.sessionList.textContent.includes("Q4 release checklist"));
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
  emitAgentEvent({ type: "run_started", run_id: "run-rl-1", session_id: "sess-rl", mode: "workspace_agent" }, 1);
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
  emitAgentEvent({ type: "run_started", run_id: "run-auth", session_id: null, mode: "workspace_agent" }, 1);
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
  }, 2);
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
  }, 3);
  await flushMicrotasks();

  assert.equal(dom.errorText.textContent, "Provider connection type is not supported");
  assert.ok(!dom.errorText.textContent.includes("URLSession"));
  assert.ok(!dom.errorText.textContent.includes("WinHTTP"));
  assert.equal(dom.btnErrorSettings.hidden, false);
  assert.equal(dom.btnErrorRetry.hidden, true);
});

test("IME ownership covers rename and @ lookups, including held Enter after confirm", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { agent, postedMessages, upsertSession } = createAgentHarness();
  const { dom, state } = agent;
  const input = dom.composerInput;
  input.value = "比较 @bao";
  input.dispatchEvent({ type: "compositionstart" });
  input.dispatchEvent({ type: "input", isComposing: true });
  t.mock.timers.tick(80);
  assert.equal(postedMessages.some((m) => m.type === "agent_search_files"), false);
  input.value = "比较 @报告";
  input.dispatchEvent({ type: "compositionend" });
  input.dispatchEvent({ type: "keydown", key: "Enter", repeat: true });
  assert.equal(postedMessages.some((m) => m.type === "agent_start_run"), false);
  t.mock.timers.tick(80);
  const lookup = postedMessages.find((m) => m.type === "agent_search_files");
  assert.equal(lookup.query, "报告");
  const result = {
    type: "agent_search_files_result",
    request_id: lookup.request_id,
    query: lookup.query,
    hits: [{ name: "报告.pdf", path: "C:\\报告.pdf", kind: "file" }],
  };
  agent.handleHostMessage(result);
  assert.equal(dom.mentionPopover.hidden, false);
  input.dispatchEvent({ type: "compositionstart" });
  input.dispatchEvent({ type: "keydown", key: "Enter" });
  assert.equal(dom.mentionPopover.hidden, true);
  assert.equal(state.attachedFiles.length, 0);
  input.dispatchEvent({ type: "compositionend" });
  agent.handleHostMessage(result);
  assert.equal(dom.mentionPopover.hidden, true, "late suggestion cannot re-open after IME commit");
  input.dispatchEvent({ type: "blur" });

  upsertSession("s1", "标题");
  agent.handleHostMessage({ type: "agent_init_state", locale: "en" });
  await agent.selectSession("s1");
  agent.startSessionRename({ id: "s1", title: "标题" });
  const rename = dom.sessionList.querySelector(".session-rename-input");
  rename.dispatchEvent({ type: "compositionstart" });
  rename.dispatchEvent({ type: "keydown", key: "Enter" });
  rename.dispatchEvent({ type: "keydown", key: "Escape" });
  assert.equal(state.renamingSessionId, "s1");
  rename.dispatchEvent({ type: "compositionend" });
  rename.dispatchEvent({ type: "keydown", key: "Enter" });
  assert.equal(state.renamingSessionId, null);
});

test("new session and session switches isolate drafts and delayed WebView2 drops", async () => {
  const { agent, postedMessages, upsertSession } = createAgentHarness();
  const { dom, state } = agent;
  upsertSession("work", "Work");
  upsertSession("family", "Family");
  await agent.selectSession("work");
  dom.composerInput.value = "Work draft";
  agent.attachFiles(["C:\\Work\\budget.xlsx"]);
  dom.composer.parentNode.dispatchEvent({
    type: "drop",
    dataTransfer: { types: ["Files"], files: [{ name: "notes.txt" }] },
  });
  const drop = postedMessages.find((msg) => msg.type === "agent_drop_files");
  await agent.selectSession("family");
  agent.handleHostMessage({
    type: "agent_dropped_files",
    draft_id: drop.draft_id,
    accepted: ["C:\\Work\\notes.txt"],
  });
  assert.equal(state.attachedFiles.length, 0);
  assert.equal(dom.composerInput.value, "");
  await agent.selectSession("work");
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Work\\budget.xlsx"]);
  assert.equal(dom.composerInput.value, "Work draft");
  dom.btnNewSession.click();
  assert.equal(dom.attachmentStrip.hidden, true);
  assert.equal(dom.composerInput.value, "");
  dom.composerInput.value = "Family prompt";
  dom.btnSend.click();
  assert.equal(postedMessages.find((msg) => msg.type === "agent_start_run").attached_files.length, 0);
});

test("editing a mention or moving its caret cannot silently attach a stale result", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { agent, postedMessages } = createAgentHarness();
  const { dom, state } = agent;
  const input = dom.composerInput;
  input.value = "Read @sales";
  input.dispatchEvent({ type: "input" });
  t.mock.timers.tick(80);
  const lookup = postedMessages.find((msg) => msg.type === "agent_search_files");
  agent.handleHostMessage({
    type: "agent_search_files_result",
    request_id: lookup.request_id,
    query: "sales",
    hits: [{ name: "sales.pdf", path: "C:\\sales.pdf", kind: "file" }],
  });
  const choice = dom.mentionList.firstChild;
  assert.ok(choice);
  input.selectionStart = 2;
  choice.click();
  assert.equal(state.attachedFiles.length, 0);
  assert.equal(dom.mentionPopover.hidden, true);
});

test("when an attachment becomes unavailable the prompt remains editable for correction", () => {
  const { agent, emitAgentEvent } = createAgentHarness();
  const { dom, state } = agent;
  dom.composerInput.value = "Summarize this";
  agent.attachFiles(["C:\\Work\\budget.xlsx"]);
  dom.btnSend.click();
  emitAgentEvent({ type: "error", run_id: "", code: "attachment_unavailable", message: "Unavailable" }, 1);
  assert.equal(state.pendingStarts.length, 0);
  assert.equal(dom.composerInput.value, "Summarize this");
  assert.equal(dom.attachmentStrip.hidden, false);
  assert.equal(dom.statusText.textContent, "Unavailable");
  assert.equal(state.messages.length, 0);
});

test("oversize drops are visible and do not send a partial file list", () => {
  const { agent, postedMessages } = createAgentHarness();
  const { dom } = agent;
  dom.composer.parentNode.dispatchEvent({
    type: "drop",
    dataTransfer: { types: ["Files"], files: Array.from({ length: 33 }, (_, i) => ({ name: String(i) })) },
  });
  assert.equal(postedMessages.some((m) => m.type === "agent_drop_files"), false);
  assert.match(dom.statusText.textContent, /32/);
});

test("warm Ask AI uses a new draft, including while a previous session lookup is pending", async () => {
  const { agent, postedMessages, upsertSession } = createAgentHarness();
  const { dom, state } = agent;
  upsertSession("personal", "Personal");
  upsertSession("another", "Another");
  await agent.selectSession("personal");
  dom.composerInput.value = "Private question";
  agent.attachFiles(["C:\\Private\\one.txt"]);
  const previousSelection = agent.selectSession("another");
  agent.handleHostMessage({
    type: "agent_init_state",
    workspace_dir: "C:\\Work",
    draft_prompt: "@two.txt\n\n",
    attached_files: ["C:\\Work\\two.txt"],
  });
  await previousSelection;
  assert.equal(state.activeSessionId, null);
  assert.equal(dom.composerInput.value, "@two.txt\n\n");
  assert.equal(postedMessages.some((m) => m.type === "agent_start_run"), false);
  dom.btnSend.click();
  const start = postedMessages.find((m) => m.type === "agent_start_run");
  assert.equal(start.session_id, null);
  assert.equal(start.workspace_dir, "C:\\Work");
  assert.equal(start.prompt, "@two.txt");
  assert.deepEqual(Array.from(start.attached_files), ["C:\\Work\\two.txt"]);
  await agent.selectSession("personal");
  assert.equal(dom.composerInput.value, "Private question");
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\Private\\one.txt"]);
});

test("reordered native starts and retries use only the originating draft's files", async () => {
  const { agent, postedMessages, emitAgentEvent, upsertSession, flushMicrotasks } = createAgentHarness();
  const { dom, state } = agent;
  for (const id of ["A", "B"]) {
    upsertSession(id, id, [{ id: 1, role: "user", content: "Read " + id }]);
    if (id === "B") dom.btnNewSession.click();
    agent.handleHostMessage({ type: "picked_folder", target: "agent_workspace", path: "C:\\" + id });
    dom.composerInput.value = "Read " + id;
    agent.attachFiles(["C:\\" + id + ".txt"]);
    dom.btnSend.click();
  }
  const [a, b] = postedMessages.filter((m) => m.type === "agent_start_run");
  assert.notEqual(a.request_id, b.request_id);
  emitAgentEvent({ type: "run_started", run_id: "launcher", session_id: "external" });
  assert.equal(state.pendingStarts.length, 2);
  emitAgentEvent({ type: "run_started", run_id: "rb", session_id: "B" }, b.request_id);
  emitAgentEvent({ type: "run_started", run_id: "ra", session_id: "A" }, a.request_id);
  assert.equal(state.activeSessionId, "B");
  emitAgentEvent({
    type: "error", run_id: "rb", session_id: "B", code: "server_error",
    retryable: true, message: "server error",
  }, b.request_id);
  await flushMicrotasks();
  agent.handleHostMessage({ type: "picked_folder", target: "agent_workspace", path: "C:\\Next" });
  dom.btnErrorRetry.click();
  const retry = postedMessages.filter((m) => m.type === "agent_start_run").at(-1);
  assert.notEqual(retry.request_id, b.request_id);
  assert.equal(retry.session_id, "B");
  assert.equal(retry.prompt, "Read B");
  assert.equal(retry.workspace_dir, "C:\\B");
  assert.equal(dom.btnWorkspace.title, "C:\\Next");
  assert.deepEqual(Array.from(retry.attached_files), ["C:\\B.txt"]);
});

test("a pre-start error restores only the current request and ignores stale rejections", () => {
  const { agent, postedMessages, emitAgentEvent } = createAgentHarness();
  const { dom, state } = agent;
  for (const id of ["A", "B"]) {
    if (id === "B") dom.btnNewSession.click();
    dom.composerInput.value = id;
    agent.attachFiles(["C:\\" + id + ".txt"]);
    dom.btnSend.click();
  }
  const [a, b] = postedMessages.filter((m) => m.type === "agent_start_run");
  const failed = { type: "error", run_id: "", code: "attachment_unavailable", message: "Unavailable" };
  emitAgentEvent(failed, b.request_id);
  assert.equal(dom.composerInput.value, "B");
  assert.deepEqual(Array.from(state.attachedFiles), ["C:\\B.txt"]);
  emitAgentEvent(failed, a.request_id);
  assert.equal(state.pendingStarts.length, 0);
  assert.equal(dom.composerInput.value, "B");
});

test("switching conversations isolates workspace and skill and restores draft choices", async () => {
  const { agent, postedMessages, upsertSession, sessionStore, flushMicrotasks } =
    createAgentHarness([{ slug: "review", title: "Review" }]);
  const { dom } = agent;
  agent.handleHostMessage({ type: "agent_init_state", locale: "en" });
  await flushMicrotasks();
  upsertSession("work", "Work");
  upsertSession("home", "Home");
  sessionStore.get("home").session.workspace_dir = null;
  await agent.selectSession("work");
  agent.handleHostMessage({ type: "picked_folder", target: "agent_workspace", path: "C:\\Reports" });
  dom.skillsList.querySelector(".skill-item").click();
  dom.composerInput.value = "Review work";
  await agent.selectSession("home");
  dom.composerInput.value = "Home question";
  dom.btnSend.click();
  const home = postedMessages.find((m) => m.type === "agent_start_run");
  assert.equal(home.workspace_dir, null);
  assert.equal(home.active_skill, null);
  await agent.selectSession("work");
  assert.equal(dom.activeSkillPill.hidden, false);
  assert.equal(dom.btnWorkspace.title, "C:\\Reports");
  await agent.selectSession("work");
  dom.btnSend.click();
  const work = postedMessages.filter((m) => m.type === "agent_start_run").at(-1);
  assert.equal(work.prompt, "Review work");
  assert.equal(work.workspace_dir, "C:\\Reports");
  assert.equal(work.active_skill, "review");
  dom.btnNewSession.click();
  dom.composerInput.value = "Fresh";
  dom.btnSend.click();
  const fresh = postedMessages.filter((m) => m.type === "agent_start_run").at(-1);
  assert.equal(fresh.workspace_dir, null);
  assert.equal(fresh.active_skill, null);
});

test("a background attachment rejection restores its own draft without replacing newer edits", async () => {
  for (const newer of [false, true]) {
    const { agent, postedMessages, upsertSession, emitAgentEvent } = createAgentHarness();
    const { dom, state } = agent;
    upsertSession("work", "Work");
    await agent.selectSession("work");
    dom.composerInput.value = "Original";
    agent.attachFiles(["C:\\old.txt"]);
    dom.btnSend.click();
    const request = postedMessages.find((m) => m.type === "agent_start_run");
    if (newer) {
      dom.composerInput.value = "Replacement";
      agent.attachFiles(["C:\\new.txt"]);
    }
    dom.btnNewSession.click();
    dom.composerInput.value = "Unrelated";
    emitAgentEvent({
      type: "error", run_id: "", session_id: "work", code: "attachment_unavailable", message: "Unavailable",
    }, request.request_id);
    assert.equal(dom.composerInput.value, "Unrelated");
    assert.equal(dom.statusBanner.hidden, true);
    await agent.selectSession("work");
    assert.equal(dom.composerInput.value, newer ? "Replacement" : "Original");
    assert.deepEqual(Array.from(state.attachedFiles), [newer ? "C:\\new.txt" : "C:\\old.txt"]);
    if (!newer) {
      assert.equal(dom.statusText.textContent, "Unavailable");
      agent.removeAttachedFile("C:\\old.txt");
    }
    dom.btnSend.click();
    const resent = postedMessages.filter((m) => m.type === "agent_start_run").at(-1);
    assert.equal(resent.session_id, "work");
    assert.deepEqual(Array.from(resent.attached_files), newer ? ["C:\\new.txt"] : []);
  }
});

test("clicking New Session restores defaultWorkspaceDir from agent_init_state instead of wiping workspaceDir", async () => {
  const { agent, postedMessages, upsertSession, sessionStore, flushMicrotasks } = createAgentHarness();
  const { dom, state } = agent;

  agent.handleHostMessage({
    type: "agent_init_state",
    locale: "en",
    workspace_dir: "C:\\ScopedLauncher",
  });
  await flushMicrotasks();
  assert.equal(state.defaultWorkspaceDir, "C:\\ScopedLauncher");
  assert.equal(state.workspaceDir, "C:\\ScopedLauncher");
  assert.equal(dom.btnWorkspace.title, "C:\\ScopedLauncher");

  upsertSession("other", "Other");
  sessionStore.get("other").session.workspace_dir = null;
  await agent.selectSession("other");
  assert.equal(state.workspaceDir, "");
  agent.handleHostMessage({
    type: "picked_folder",
    target: "agent_workspace",
    path: "C:\\CustomSessionFolder",
  });
  assert.equal(state.workspaceDir, "C:\\CustomSessionFolder");

  // Clicking + New Session restores the Launcher's defaultWorkspaceDir rather than "".
  dom.btnNewSession.click();
  assert.equal(state.activeSessionId, null);
  assert.equal(state.workspaceDir, "C:\\ScopedLauncher");
  assert.equal(state.workspacePicked, false);
  assert.equal(dom.btnWorkspace.title, "C:\\ScopedLauncher");

  dom.composerInput.value = "Inspect default scoped workspace";
  dom.btnSend.click();
  const start = postedMessages.filter((m) => m.type === "agent_start_run").at(-1);
  assert.equal(start.session_id, null);
  assert.equal(start.workspace_dir, "C:\\ScopedLauncher");

  // Returning to "other" still restores its custom draft workspace choice.
  await agent.selectSession("other");
  assert.equal(state.workspaceDir, "C:\\CustomSessionFolder");
  assert.equal(dom.btnWorkspace.title, "C:\\CustomSessionFolder");
});
