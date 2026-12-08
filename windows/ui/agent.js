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
    streamingThinking: "",
    liveTools: [],
    thinkingLevel: "auto",
    providers: [],
    selectedProviderId: null,
    selectedModelOverride: null,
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
    approvalPolicySelect: document.getElementById("approval-policy-select"),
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
    btnAllowSession: document.getElementById("btn-allow-session"),
    btnAllow: document.getElementById("btn-allow"),
    composerInput: document.getElementById("composer-input"),
    providerSelect: document.getElementById("provider-select"),
    thinkingLevelSelect: document.getElementById("thinking-level-select"),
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

  function renderProviderSelect() {
    if (!dom.providerSelect) return;
    dom.providerSelect.innerHTML = "";
    if (!state.providers.length) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = tKey("agent.select_model");
      dom.providerSelect.appendChild(opt);
      return;
    }
    const currentId =
      state.selectedProviderId ||
      (state.providers.find((p) => p.active) || state.providers[0]).id;
    for (const p of state.providers) {
      const opt = document.createElement("option");
      opt.value = p.id;
      const modelLabel =
        p.id === currentId && state.selectedModelOverride
          ? state.selectedModelOverride
          : p.model || p.name;
      opt.textContent = p.name + " · " + modelLabel;
      if (p.id === currentId) opt.selected = true;
      dom.providerSelect.appendChild(opt);
    }
  }

  function extractThinking(msg) {
    if (!msg || !msg.context_json) return "";
    try {
      const parsed = JSON.parse(msg.context_json);
      if (parsed && typeof parsed.thinking === "string") {
        return parsed.thinking.trim();
      }
    } catch (_) {}
    return "";
  }

  function groupConversationTurns(messages, toolRuns) {
    const runsByMsg = new Map();
    for (const tr of toolRuns || []) {
      const key = tr.message_id;
      if (!runsByMsg.has(key)) runsByMsg.set(key, []);
      runsByMsg.get(key).push(tr);
    }
    const turns = [];
    let current = null;
    for (const m of messages || []) {
      if (m.role === "user") {
        if (current) turns.push(current);
        current = {
          userMessage: m,
          thinkingBlocks: [],
          toolRuns: [],
          finalAnswers: [],
        };
      } else if (m.role === "assistant") {
        if (!current) {
          current = {
            userMessage: null,
            thinkingBlocks: [],
            toolRuns: [],
            finalAnswers: [],
          };
        }
        const t = extractThinking(m);
        if (t) current.thinkingBlocks.push(t);
        const runs = runsByMsg.get(m.id) || [];
        for (const r of runs) current.toolRuns.push(r);

        // Only intermediate tool-calling steps carry `tool_calls_json`.
        // Promoted launcher QA turns attach `tool_runs` to the final assistant message (`tool_calls_json == null`).
        const trimmedCalls = (m.tool_calls_json || "").trim();
        const isIntermediate = Boolean(trimmedCalls) && trimmedCalls !== "[]";
        const body = (m.content || "").trim();
        if (isIntermediate) {
          if (body) current.thinkingBlocks.push(body);
        } else if (body) {
          current.finalAnswers.push(body);
        }
      }
    }
    if (current) turns.push(current);
    return turns;
  }

  function appendInlineMarkdown(container, text) {
    const pattern = /(\*\*[^*]+\*\*|`[^`]+`|\*[^*\n]+\*|\[[^\]]+\]\(https?:\/\/[^)\s]+\))/g;
    let lastIndex = 0;
    let match;
    while ((match = pattern.exec(text)) !== null) {
      if (match.index > lastIndex) {
        container.appendChild(document.createTextNode(text.slice(lastIndex, match.index)));
      }
      const token = match[0];
      if (token.startsWith("**") && token.endsWith("**")) {
        const strong = document.createElement("strong");
        strong.textContent = token.slice(2, -2);
        container.appendChild(strong);
      } else if (token.startsWith("`") && token.endsWith("`")) {
        const code = document.createElement("code");
        code.textContent = token.slice(1, -1);
        container.appendChild(code);
      } else if (token.startsWith("*") && token.endsWith("*")) {
        const em = document.createElement("em");
        em.textContent = token.slice(1, -1);
        container.appendChild(em);
      } else if (token.startsWith("[")) {
        const linkMatch = /^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/.exec(token);
        if (linkMatch) {
          const a = document.createElement("a");
          a.textContent = linkMatch[1];
          a.href = linkMatch[2];
          a.target = "_blank";
          a.rel = "noopener noreferrer";
          container.appendChild(a);
        } else {
          container.appendChild(document.createTextNode(token));
        }
      }
      lastIndex = pattern.lastIndex;
    }
    if (lastIndex < text.length) {
      container.appendChild(document.createTextNode(text.slice(lastIndex)));
    }
  }

  function parseTableRow(line) {
    let trimmed = line.trim();
    if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
    if (trimmed.endsWith("|")) trimmed = trimmed.slice(0, -1);
    return trimmed.split("|").map((c) => c.trim());
  }

  function isTableSeparator(line) {
    const t = line.trim();
    if (!t.includes("|") || !t.includes("-")) return false;
    const cells = parseTableRow(t);
    return cells.length >= 2 && cells.every((c) => /^:?-{3,}:?$/.test(c));
  }

  function renderMarkdown(rawText) {
    const root = document.createElement("div");
    root.className = "md-body";
    const lines = String(rawText || "").replace(/\r\n/g, "\n").split("\n");
    let i = 0;

    while (i < lines.length) {
      const line = lines[i];
      const trimmed = line.trim();
      if (!trimmed) {
        i++;
        continue;
      }

      // Fenced code block
      if (trimmed.startsWith("```")) {
        i++;
        const codeLines = [];
        while (i < lines.length && !lines[i].trim().startsWith("```")) {
          codeLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
        const pre = document.createElement("pre");
        const code = document.createElement("code");
        code.textContent = codeLines.join("\n");
        pre.appendChild(code);
        root.appendChild(pre);
        continue;
      }

      // Heading
      const heading = /^(#{1,4})\s+(.*)$/.exec(trimmed);
      if (heading) {
        const level = Math.min(3, heading[1].length);
        const h = document.createElement("h" + level);
        appendInlineMarkdown(h, heading[2]);
        root.appendChild(h);
        i++;
        continue;
      }

      // Markdown table
      if (trimmed.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
        const headers = parseTableRow(lines[i]);
        i += 2;
        const rows = [];
        while (i < lines.length && lines[i].trim().includes("|") && lines[i].trim()) {
          rows.push(parseTableRow(lines[i]));
          i++;
        }
        const wrap = document.createElement("div");
        wrap.className = "md-table-wrap";
        const table = document.createElement("table");
        table.className = "md-table";
        const thead = document.createElement("thead");
        const trHead = document.createElement("tr");
        for (const hCell of headers) {
          const th = document.createElement("th");
          appendInlineMarkdown(th, hCell);
          trHead.appendChild(th);
        }
        thead.appendChild(trHead);
        table.appendChild(thead);
        const tbody = document.createElement("tbody");
        for (const row of rows) {
          const tr = document.createElement("tr");
          for (let c = 0; c < headers.length; c++) {
            const td = document.createElement("td");
            appendInlineMarkdown(td, row[c] || "");
            tr.appendChild(td);
          }
          tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        wrap.appendChild(table);
        root.appendChild(wrap);
        continue;
      }

      // Blockquote
      if (trimmed.startsWith(">")) {
        const qLines = [];
        while (i < lines.length && lines[i].trim().startsWith(">")) {
          qLines.push(lines[i].trim().replace(/^>\s?/, ""));
          i++;
        }
        const bq = document.createElement("blockquote");
        appendInlineMarkdown(bq, qLines.join("\n"));
        root.appendChild(bq);
        continue;
      }

      // Unordered list
      if (/^[-*+]\s+/.test(trimmed)) {
        const ul = document.createElement("ul");
        while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
          const li = document.createElement("li");
          appendInlineMarkdown(li, lines[i].trim().replace(/^[-*+]\s+/, ""));
          ul.appendChild(li);
          i++;
        }
        root.appendChild(ul);
        continue;
      }

      // Ordered list
      if (/^\d+[.)]\s+/.test(trimmed)) {
        const ol = document.createElement("ol");
        while (i < lines.length && /^\s*\d+[.)]\s+/.test(lines[i])) {
          const li = document.createElement("li");
          appendInlineMarkdown(li, lines[i].trim().replace(/^\d+[.)]\s+/, ""));
          ol.appendChild(li);
          i++;
        }
        root.appendChild(ol);
        continue;
      }

      // Paragraph
      const para = [];
      while (
        i < lines.length &&
        lines[i].trim() &&
        !lines[i].trim().startsWith("```") &&
        !/^#{1,4}\s+/.test(lines[i].trim()) &&
        !lines[i].trim().startsWith(">") &&
        !/^[-*+]\s+/.test(lines[i].trim()) &&
        !/^\d+[.)]\s+/.test(lines[i].trim()) &&
        !(lines[i].trim().includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
      ) {
        para.push(lines[i].trim());
        i++;
      }
      const p = document.createElement("p");
      appendInlineMarkdown(p, para.join(" "));
      root.appendChild(p);
    }
    return root;
  }

  function buildProcessCard(thinkingBlocks, tools, isRunning) {
    const details = document.createElement("details");
    details.className = "process-card";
    const summary = document.createElement("summary");
    summary.className = "process-summary";
    const toolCount = tools.length;
    const hasThinking = thinkingBlocks.length > 0;
    if (isRunning) {
      const activeTool = [...tools].reverse().find((t) => t.status === "running");
      if (activeTool) {
        summary.textContent = "⏳ " + tKey("agent.running_step") + " " + activeTool.tool_name + "…";
      } else if (hasThinking) {
        summary.textContent = "⏳ " + tKey("agent.thinking_live");
      } else {
        summary.textContent = "⏳ " + tKey("agent.working_live");
      }
    } else if (toolCount > 0 && hasThinking) {
      summary.textContent = tKey("agent.process_thinking_and_tools", { count: String(toolCount) });
    } else if (toolCount > 0) {
      summary.textContent = tKey("agent.process_tools_only", { count: String(toolCount) });
    } else {
      summary.textContent = tKey("agent.process_thinking_only");
    }
    details.appendChild(summary);

    const body = document.createElement("div");
    body.className = "process-body";
    if (hasThinking) {
      const think = document.createElement("div");
      think.className = "thinking-box";
      think.textContent = thinkingBlocks.join("\n\n");
      body.appendChild(think);
    }
    for (const tr of tools) {
      body.appendChild(buildToolCard(tr));
    }
    details.appendChild(body);
    return details;
  }

  function renderTimeline() {
    dom.timeline.innerHTML = "";
    const turns = groupConversationTurns(state.messages, state.toolRuns);
    const hasLive = Boolean(
      state.streamingText || state.streamingThinking || state.liveTools.length || state.activeRunId
    );
    if (!turns.length && !hasLive) {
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

    for (const turn of turns) {
      if (turn.userMessage) {
        const el = document.createElement("div");
        el.className = "msg-user";
        el.textContent = turn.userMessage.content;
        dom.timeline.appendChild(el);
      }
      if (turn.thinkingBlocks.length || turn.toolRuns.length) {
        dom.timeline.appendChild(buildProcessCard(turn.thinkingBlocks, turn.toolRuns, false));
      }
      for (const answer of turn.finalAnswers) {
        dom.timeline.appendChild(buildAssistantBubble(answer, false));
      }
    }

    if (state.streamingThinking || state.liveTools.length || (state.activeRunId && !state.streamingText)) {
      const liveThink = state.streamingThinking.trim() ? [state.streamingThinking.trim()] : [];
      dom.timeline.appendChild(buildProcessCard(liveThink, state.liveTools, Boolean(state.activeRunId)));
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
    const title = document.createElement("span");
    title.textContent = streaming ? "✦ Lumen AI …" : "✦ Lumen AI";
    meta.appendChild(title);
    if (!streaming) {
      const copyBtn = document.createElement("button");
      copyBtn.className = "mini-btn";
      copyBtn.textContent = tKey("agent.copy_reply");
      copyBtn.addEventListener("click", () => {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(() => {
            copyBtn.textContent = tKey("agent.copied");
            setTimeout(() => { copyBtn.textContent = tKey("agent.copy_reply"); }, 1400);
          }).catch(() => {});
        }
      });
      meta.appendChild(copyBtn);
    }
    el.appendChild(meta);
    el.appendChild(renderMarkdown(text));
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
    if (dom.btnAllowSession) {
      dom.btnAllowSession.hidden = Boolean(p.requires_terminal_handoff);
    }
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
    state.streamingThinking = "";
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
        state.streamingThinking = "";
        state.liveTools = [];
        updateRunControls();
        selectSession(ev.session_id);
        refreshSessions();
        break;
      case "text_delta":
        state.streamingText += ev.delta || "";
        renderTimeline();
        break;
      case "thinking_delta":
        state.streamingThinking += ev.delta || "";
        renderTimeline();
        break;
      case "tool_start":
        if (state.streamingText.trim()) {
          if (state.streamingThinking && !state.streamingThinking.endsWith("\n")) {
            state.streamingThinking += "\n\n";
          }
          state.streamingThinking += state.streamingText.trim();
          state.streamingText = "";
        }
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
        state.streamingThinking = "";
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
        if (msg.approval_policy && dom.approvalPolicySelect) {
          dom.approvalPolicySelect.value = msg.approval_policy;
        }
        if (msg.thinking_level && dom.thinkingLevelSelect) {
          state.thinkingLevel = msg.thinking_level;
          dom.thinkingLevelSelect.value = msg.thinking_level;
        }
        if (Array.isArray(msg.providers)) {
          state.providers = msg.providers;
        }
        state.selectedProviderId = msg.selected_provider_id || null;
        state.selectedModelOverride = msg.selected_model_override || null;
        renderProviderSelect();
        if (msg.locale && window.LumenI18n && window.LumenI18n.setLocale) {
          window.LumenI18n.setLocale(msg.locale).then(() => {
            renderProviderSelect();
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
    state.streamingThinking = "";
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
  if (dom.approvalPolicySelect) {
    dom.approvalPolicySelect.addEventListener("change", () => {
      postToHost({ type: "agent_set_approval_policy", policy: dom.approvalPolicySelect.value });
    });
  }
  if (dom.providerSelect) {
    dom.providerSelect.addEventListener("change", () => {
      state.selectedProviderId = dom.providerSelect.value || null;
      state.selectedModelOverride = null;
      postToHost({
        type: "agent_select_model",
        provider_id: state.selectedProviderId,
        model_override: null,
      });
    });
  }
  if (dom.thinkingLevelSelect) {
    dom.thinkingLevelSelect.addEventListener("change", () => {
      state.thinkingLevel = dom.thinkingLevelSelect.value || "auto";
      postToHost({
        type: "agent_set_thinking_level",
        level: state.thinkingLevel,
      });
    });
  }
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
  if (dom.btnAllowSession) {
    dom.btnAllowSession.addEventListener("click", () => {
      if (!state.pendingApproval) return;
      const p = state.pendingApproval;
      state.pendingApproval = null;
      renderApproval();
      postToHost({ type: "agent_approve", run_id: p.run_id, approval_id: p.approval_id, decision: "allow_session", note: null });
    });
  }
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
