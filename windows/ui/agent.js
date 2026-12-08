(function () {
  "use strict";

  const state = {
    locale: "en",
    darkMode: false,
    sessions: [],
    activeSessionId: null,
    messages: [],
    toolRuns: [],
    workspaceDir: "",
    activeSkill: null,
    skills: [],
    memoryContent: "",
    memoryMaxBytes: 12288,
    activeRunId: null,
    streamingText: "",
    liveTools: [],
    pendingApproval: null,
    terminalHandoffOpened: false,
    nextRpcId: 1,
    pendingRpcs: new Map(),
  };

  const dom = {
    sidebar: document.getElementById("sidebar"),
    btnToggleSidebar: document.getElementById("btn-toggle-sidebar"),
    btnNewSession: document.getElementById("btn-new-session"),
    sessionSearch: document.getElementById("session-search"),
    sessionList: document.getElementById("session-list"),
    memoryEditor: document.getElementById("memory-editor"),
    memoryBytes: document.getElementById("memory-bytes"),
    memorySaved: document.getElementById("memory-saved"),
    btnSaveMemory: document.getElementById("btn-save-memory"),
    skillsList: document.getElementById("skills-list"),
    btnWorkspace: document.getElementById("btn-workspace"),
    workspaceLabel: document.getElementById("workspace-label"),
    activeSkillPill: document.getElementById("active-skill-pill"),
    btnAiSettings: document.getElementById("btn-ai-settings"),
    timeline: document.getElementById("timeline"),
    errorBanner: document.getElementById("error-banner"),
    errorText: document.getElementById("error-text"),
    btnErrorSettings: document.getElementById("btn-error-settings"),
    statusBanner: document.getElementById("status-banner"),
    statusText: document.getElementById("status-text"),
    approvalCard: document.getElementById("approval-card"),
    approvalRisk: document.getElementById("approval-risk"),
    approvalTitle: document.getElementById("approval-title"),
    approvalTimeout: document.getElementById("approval-timeout"),
    approvalCwd: document.getElementById("approval-cwd"),
    approvalCode: document.getElementById("approval-code"),
    btnOpenTerminal: document.getElementById("btn-open-terminal"),
    btnRanTerminal: document.getElementById("btn-ran-terminal"),
    btnDeny: document.getElementById("btn-deny"),
    btnAllow: document.getElementById("btn-allow"),
    composerInput: document.getElementById("composer-input"),
    btnSend: document.getElementById("btn-send"),
    btnStop: document.getElementById("btn-stop"),
  };

  function postToHost(msg) {
    if (window.chrome && window.chrome.webview) {
      window.chrome.webview.postMessage(msg);
    }
  }

  function tKey(key, vars) {
    if (window.LumenI18n && typeof window.LumenI18n.t === "function") {
      return window.LumenI18n.t(key, vars);
    }
    return key;
  }

  function callRpc(payload) {
    return new Promise((resolve, reject) => {
      const requestId = "rpc_" + String(state.nextRpcId++);
      state.pendingRpcs.set(requestId, { resolve, reject });
      postToHost({
        type: "agent_rpc",
        request_id: requestId,
        payload_json: JSON.stringify(payload),
      });
    });
  }

  function showError(msg) {
    dom.errorText.textContent = msg || "";
    dom.errorBanner.hidden = !msg;
  }

  function showStatus(msg) {
    dom.statusText.textContent = msg || "";
    dom.statusBanner.hidden = !msg;
  }

  function updateWorkspaceLabel() {
    const raw = state.workspaceDir || "";
    const parts = raw.replace(/[\\/]+$/, "").split(/[\\/]/);
    dom.workspaceLabel.textContent = parts[parts.length - 1] || raw || "Home";
    dom.btnWorkspace.title = raw;
  }

  function updateSkillPill() {
    if (state.activeSkill) {
      dom.activeSkillPill.textContent = "/" + state.activeSkill + " ×";
      dom.activeSkillPill.hidden = false;
    } else {
      dom.activeSkillPill.hidden = true;
    }
  }

  async function refreshSessions() {
    const q = dom.sessionSearch.value.trim();
    const res = await callRpc(
      q ? { op: "search_sessions", query: q, limit: 50 } : { op: "list_sessions", limit: 80 }
    );
    state.sessions = (res && res.sessions) || [];
    renderSessions();
  }

  async function selectSession(id) {
    const res = await callRpc({ op: "get_session", session_id: id });
    if (!res || !res.detail) return;
    state.activeSessionId = res.detail.session.id;
    state.messages = res.detail.messages || [];
    state.toolRuns = res.detail.tool_runs || [];
    if (res.detail.session.workspace_dir) {
      state.workspaceDir = res.detail.session.workspace_dir;
      updateWorkspaceLabel();
    }
    renderSessions();
    renderTimeline();
  }

  async function refreshMemory() {
    const doc = await callRpc({ op: "get_memory" });
    if (!doc) return;
    state.memoryContent = doc.content || "";
    state.memoryMaxBytes = doc.max_bytes || 12288;
    dom.memoryEditor.value = state.memoryContent;
    updateMemoryBytes();
  }

  function updateMemoryBytes() {
    const bytes = new TextEncoder().encode(dom.memoryEditor.value).length;
    dom.memoryBytes.textContent = bytes + " / " + state.memoryMaxBytes + " B";
  }

  async function refreshSkills() {
    const res = await callRpc({ op: "list_skills" });
    state.skills = (res && res.skills) || [];
    renderSkills();
  }

  function renderSessions() {
    dom.sessionList.innerHTML = "";
    if (!state.sessions.length) {
      const empty = document.createElement("p");
      empty.className = "pane-hint";
      empty.textContent = tKey("agent.no_sessions");
      dom.sessionList.appendChild(empty);
      return;
    }
    for (const s of state.sessions) {
      const item = document.createElement("div");
      item.className = "session-item" + (s.id === state.activeSessionId ? " active" : "");

      const top = document.createElement("div");
      top.className = "session-item-top";
      const name = document.createElement("span");
      name.className = "session-name";
      name.textContent = (s.pinned ? "📌 " : "") + s.title;
      top.appendChild(name);

      const actions = document.createElement("div");
      actions.className = "session-item-actions";

      const pinBtn = document.createElement("button");
      pinBtn.className = "mini-btn";
      pinBtn.textContent = s.pinned ? "★" : "☆";
      pinBtn.title = tKey(s.pinned ? "agent.unpin" : "agent.pin");
      pinBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        await callRpc({ op: "set_pinned", session_id: s.id, pinned: !s.pinned });
        refreshSessions();
      });

      const delBtn = document.createElement("button");
      delBtn.className = "mini-btn";
      delBtn.textContent = "✕";
      delBtn.title = tKey("agent.delete");
      delBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        await callRpc({ op: "delete_session", session_id: s.id });
        if (state.activeSessionId === s.id) {
          state.activeSessionId = null;
          state.messages = [];
          state.toolRuns = [];
          renderTimeline();
        }
        refreshSessions();
      });

      actions.appendChild(pinBtn);
      actions.appendChild(delBtn);
      top.appendChild(actions);
      item.appendChild(top);

      if (s.preview) {
        const prev = document.createElement("div");
        prev.className = "session-preview";
        prev.textContent = s.preview;
        item.appendChild(prev);
      }

      item.addEventListener("click", () => selectSession(s.id));
      dom.sessionList.appendChild(item);
    }
  }

  function renderSkills() {
    dom.skillsList.innerHTML = "";
    if (!state.skills.length) {
      const empty = document.createElement("p");
      empty.className = "pane-hint";
      empty.textContent = tKey("agent.no_skills");
      dom.skillsList.appendChild(empty);
      return;
    }
    for (const sk of state.skills) {
      const item = document.createElement("div");
      item.className = "skill-item" + (state.activeSkill === sk.slug ? " active" : "");
      const title = document.createElement("div");
      title.className = "session-name";
      title.textContent = "/" + sk.slug + " · " + sk.title;
      item.appendChild(title);
      if (sk.description) {
        const desc = document.createElement("div");
        desc.className = "session-preview";
        desc.textContent = sk.description;
        item.appendChild(desc);
      }
      item.addEventListener("click", () => {
        state.activeSkill = state.activeSkill === sk.slug ? null : sk.slug;
        updateSkillPill();
        renderSkills();
      });
      dom.skillsList.appendChild(item);
    }
  }

  function renderTimeline() {
    dom.timeline.innerHTML = "";
    const visible = state.messages.filter((m) => m.role === "user" || m.role === "assistant");
    if (!visible.length && !state.streamingText && !state.liveTools.length) {
      const box = document.createElement("div");
      box.className = "welcome-box";
      const h2 = document.createElement("h2");
      h2.textContent = tKey("agent.welcome_title");
      const p = document.createElement("p");
      p.textContent = tKey("agent.welcome_subtitle");
      const chips = document.createElement("div");
      chips.className = "suggestions";
      for (const k of ["agent.suggest_inspect", "agent.suggest_search", "agent.suggest_install"]) {
        const btn = document.createElement("button");
        btn.className = "suggestion-chip";
        btn.textContent = tKey(k);
        btn.addEventListener("click", () => sendPrompt(tKey(k)));
        chips.appendChild(btn);
      }
      box.appendChild(h2);
      box.appendChild(p);
      box.appendChild(chips);
      dom.timeline.appendChild(box);
      return;
    }

    for (const m of visible) {
      if (m.role === "user") {
        const el = document.createElement("div");
        el.className = "msg-user";
        el.textContent = m.content;
        dom.timeline.appendChild(el);
      } else {
        const runs = state.toolRuns.filter((tr) => tr.message_id === m.id);
        for (const tr of runs) {
          dom.timeline.appendChild(buildToolCard(tr));
        }
        if ((m.content || "").trim()) {
          dom.timeline.appendChild(buildAssistantBubble(m.content, false));
        }
      }
    }

    for (const lt of state.liveTools) {
      dom.timeline.appendChild(buildToolCard(lt));
    }
    if (state.streamingText) {
      dom.timeline.appendChild(buildAssistantBubble(state.streamingText, true));
    }
    dom.timeline.scrollTop = dom.timeline.scrollHeight;
  }

  function buildAssistantBubble(text, streaming) {
    const el = document.createElement("div");
    el.className = "msg-assistant";
    const meta = document.createElement("div");
    meta.className = "msg-meta";
    meta.textContent = streaming ? "✦ Lumen AI …" : "✦ Lumen AI";
    const body = document.createElement("div");
    body.textContent = text;
    el.appendChild(meta);
    el.appendChild(body);
    return el;
  }

  function buildToolCard(tr) {
    const card = document.createElement("div");
    card.className = "tool-card";
    const head = document.createElement("div");
    head.className = "tool-head";
    const badge = document.createElement("span");
    badge.className = "risk-badge " + (tr.risk_level || "L0");
    badge.textContent = tr.risk_level || "L0";
    const name = document.createElement("strong");
    name.textContent = tr.tool_name;
    const status = document.createElement("span");
    status.className = "mono-muted";
    status.textContent = tr.status + (tr.duration_ms ? " · " + tr.duration_ms + "ms" : "");
    head.appendChild(badge);
    head.appendChild(name);
    head.appendChild(status);
    card.appendChild(head);

    const detailText = tr.diff_preview || tr.output_summary || "";
    if (detailText) {
      const body = document.createElement("div");
      body.className = "tool-body";
      body.textContent = detailText;
      card.appendChild(body);
    }
    if (tr.backup_path && tr.id) {
      const btn = document.createElement("button");
      btn.className = "btn-secondary-sm";
      btn.style.marginTop = "6px";
      btn.textContent = tKey("agent.restore_backup");
      btn.addEventListener("click", async () => {
        try {
          const res = await callRpc({ op: "restore_backup", tool_run_id: tr.id });
          if (res && res.restored) {
            showStatus(tKey("agent.backup_restored", { path: res.target_path }));
          }
        } catch (err) {
          showError(String(err));
        }
      });
      card.appendChild(btn);
    }
    return card;
  }

  function renderApproval() {
    const p = state.pendingApproval;
    dom.approvalCard.hidden = !p;
    if (!p) return;
    dom.approvalRisk.textContent = p.risk_level || "L2";
    dom.approvalRisk.className = "risk-badge " + (p.risk_level || "L2");
    dom.approvalTitle.textContent = p.title || p.tool_name;
    dom.approvalTimeout.textContent = p.timeout_secs ? p.timeout_secs + "s" : "";
    if (p.cwd) {
      dom.approvalCwd.textContent = "cwd: " + p.cwd;
      dom.approvalCwd.hidden = false;
    } else {
      dom.approvalCwd.hidden = true;
    }
    const preview = p.command_preview || p.diff_preview || "";
    if (preview) {
      dom.approvalCode.textContent = preview;
      dom.approvalCode.hidden = false;
    } else {
      dom.approvalCode.hidden = true;
    }
    const isShell = p.tool_name === "run_shell";
    dom.btnOpenTerminal.hidden = !isShell;
    dom.btnRanTerminal.hidden = !(isShell && (p.requires_terminal_handoff || state.terminalHandoffOpened));
  }

  function updateRunControls() {
    const running = Boolean(state.activeRunId);
    dom.btnSend.hidden = running;
    dom.btnStop.hidden = !running;
  }

  function sendPrompt(overrideText) {
    const text = (overrideText !== undefined ? overrideText : dom.composerInput.value).trim();
    if (!text || state.activeRunId) return;
    if (overrideText === undefined) dom.composerInput.value = "";
    showError("");
    showStatus("");
    state.streamingText = "";
    state.liveTools = [];
    state.pendingApproval = null;
    state.messages.push({
      id: -Date.now(),
      role: "user",
      content: text,
    });
    renderTimeline();
    renderApproval();
    postToHost({
      type: "agent_start_run",
      session_id: state.activeSessionId,
      prompt: text,
      workspace_dir: state.workspaceDir || null,
      active_skill: state.activeSkill,
    });
  }

  function handleAgentEvent(ev) {
    if (!ev || !ev.type) return;
    switch (ev.type) {
      case "run_started":
        state.activeRunId = ev.run_id;
        if (ev.session_id) state.activeSessionId = ev.session_id;
        updateRunControls();
        refreshSessions();
        break;
      case "escalated_to_window":
        state.activeRunId = ev.run_id;
        state.activeSessionId = ev.session_id;
        state.streamingText = "";
        state.liveTools = [];
        updateRunControls();
        selectSession(ev.session_id);
        refreshSessions();
        break;
      case "text_delta":
        state.streamingText += ev.delta || "";
        renderTimeline();
        break;
      case "tool_start":
        state.liveTools.push({
          id: ev.tool_call_id,
          tool_name: ev.tool_name,
          risk_level: ev.risk_level,
          status: "running",
          output_summary: ev.summary || "",
        });
        renderTimeline();
        break;
      case "tool_output_delta": {
        const t = state.liveTools.find((x) => x.id === ev.tool_call_id);
        if (t) {
          t.output_summary = (t.output_summary ? t.output_summary + "\n" : "") + (ev.chunk || "");
          renderTimeline();
        }
        break;
      }
      case "approval_required":
        state.pendingApproval = ev.prompt;
        state.terminalHandoffOpened = false;
        renderApproval();
        break;
      case "tool_done": {
        const idx = state.liveTools.findIndex((x) => x.tool_name === ev.tool_run.tool_name && x.status === "running");
        if (idx >= 0) {
          state.liveTools[idx] = ev.tool_run;
        }
        renderTimeline();
        break;
      }
      case "memory_updated":
        refreshMemory();
        break;
      case "workflow_saved":
        refreshSkills();
        showStatus(tKey("agent.workflow_saved", { name: ev.name || "" }));
        break;
      case "turn_done":
        state.activeRunId = null;
        state.streamingText = "";
        state.liveTools = [];
        state.pendingApproval = null;
        updateRunControls();
        renderApproval();
        if (ev.session_id || state.activeSessionId) {
          selectSession(ev.session_id || state.activeSessionId);
        }
        refreshSessions();
        break;
      case "error":
        state.activeRunId = null;
        state.pendingApproval = null;
        updateRunControls();
        renderApproval();
        showError(ev.message || "Agent error");
        break;
      default:
        break;
    }
  }

  function handleHostMessage(msg) {
    if (!msg || !msg.type) return;
    switch (msg.type) {
      case "agent_init_state":
        state.darkMode = Boolean(msg.dark_mode);
        document.body.classList.toggle("dark", state.darkMode);
        if (msg.workspace_dir && !state.workspaceDir) {
          state.workspaceDir = msg.workspace_dir;
          updateWorkspaceLabel();
        }
        if (msg.locale && window.LumenI18n && window.LumenI18n.setLocale) {
          window.LumenI18n.setLocale(msg.locale).then(() => {
            renderSessions();
            renderSkills();
            renderTimeline();
          });
        }
        refreshSessions();
        refreshMemory();
        refreshSkills();
        if (msg.select_session_id) {
          selectSession(msg.select_session_id);
        }
        break;
      case "agent_rpc_reply": {
        const entry = state.pendingRpcs.get(msg.request_id);
        if (entry) {
          state.pendingRpcs.delete(msg.request_id);
          if (msg.error) entry.reject(new Error(msg.error));
          else entry.resolve(msg.result_json ? JSON.parse(msg.result_json) : null);
        }
        break;
      }
      case "agent_event":
        try {
          handleAgentEvent(JSON.parse(msg.event_json));
        } catch (_) {}
        break;
      case "picked_folder":
        if (msg.target === "agent_workspace" && msg.path) {
          state.workspaceDir = msg.path;
          updateWorkspaceLabel();
        }
        break;
      default:
        break;
    }
  }

  // Event bindings
  document.querySelectorAll(".tab-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const tab = btn.getAttribute("data-tab");
      document.querySelectorAll(".tab-btn").forEach((b) => b.classList.toggle("active", b === btn));
      document.getElementById("pane-sessions").hidden = tab !== "sessions";
      document.getElementById("pane-memory").hidden = tab !== "memory";
      document.getElementById("pane-skills").hidden = tab !== "skills";
    });
  });

  dom.btnToggleSidebar.addEventListener("click", () => {
    dom.sidebar.hidden = !dom.sidebar.hidden;
  });
  dom.btnNewSession.addEventListener("click", () => {
    state.activeSessionId = null;
    state.messages = [];
    state.toolRuns = [];
    state.streamingText = "";
    state.liveTools = [];
    renderSessions();
    renderTimeline();
  });
  dom.sessionSearch.addEventListener("input", () => refreshSessions());
  dom.memoryEditor.addEventListener("input", updateMemoryBytes);
  dom.btnSaveMemory.addEventListener("click", async () => {
    try {
      await callRpc({ op: "save_memory", content: dom.memoryEditor.value });
      dom.memorySaved.hidden = false;
      setTimeout(() => { dom.memorySaved.hidden = true; }, 2000);
    } catch (err) {
      showError(String(err));
    }
  });
  dom.btnWorkspace.addEventListener("click", () => postToHost({ type: "agent_pick_workspace" }));
  dom.activeSkillPill.addEventListener("click", () => {
    state.activeSkill = null;
    updateSkillPill();
    renderSkills();
  });
  dom.btnAiSettings.addEventListener("click", () => postToHost({ type: "open_settings", tab: "ai" }));
  dom.btnErrorSettings.addEventListener("click", () => postToHost({ type: "open_settings", tab: "ai" }));
  dom.btnSend.addEventListener("click", () => sendPrompt());
  dom.btnStop.addEventListener("click", () => {
    if (state.activeRunId) {
      postToHost({ type: "agent_cancel", run_id: state.activeRunId });
    }
  });
  dom.composerInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      sendPrompt();
    }
  });

  dom.btnAllow.addEventListener("click", () => {
    if (!state.pendingApproval) return;
    const p = state.pendingApproval;
    state.pendingApproval = null;
    renderApproval();
    postToHost({ type: "agent_approve", run_id: p.run_id, approval_id: p.approval_id, decision: "allow_once", note: null });
  });
  dom.btnDeny.addEventListener("click", () => {
    if (!state.pendingApproval) return;
    const p = state.pendingApproval;
    state.pendingApproval = null;
    renderApproval();
    postToHost({ type: "agent_approve", run_id: p.run_id, approval_id: p.approval_id, decision: "deny", note: null });
  });
  dom.btnOpenTerminal.addEventListener("click", () => {
    if (!state.pendingApproval) return;
    state.terminalHandoffOpened = true;
    renderApproval();
    postToHost({
      type: "agent_open_terminal",
      command: state.pendingApproval.command_preview || "",
      cwd: state.pendingApproval.cwd || null,
    });
  });
  dom.btnRanTerminal.addEventListener("click", () => {
    if (!state.pendingApproval) return;
    const p = state.pendingApproval;
    state.pendingApproval = null;
    renderApproval();
    postToHost({ type: "agent_approve", run_id: p.run_id, approval_id: p.approval_id, decision: "ran_in_terminal", note: null });
  });

  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", (event) => handleHostMessage(event.data));
  }
  postToHost({ type: "agent_window_ready" });
})();
