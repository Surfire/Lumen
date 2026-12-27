(function () {
  "use strict";

  let standalonePendingApproval = null;
  let standaloneTerminalHandoffOpened = false;

  const state = {
    locale: "en",
    darkMode: false,
    backdropActive: false,
    sessions: [],
    activeSessionId: null,
    draftToken: 1,
    messages: [],
    toolRuns: [],
    workspaceDir: "",
    defaultWorkspaceDir: "",
    workspacePicked: false,
    activeSkill: null,
    skills: [],
    memoryContent: "",
    memoryMaxBytes: 12288,
    runsById: new Map(),
    pendingStarts: [],
    nextStartId: 1,
    thinkingLevel: "auto",
    providers: [],
    selectedProviderId: null,
    selectedModelOverride: null,
    discoveredModelsByProvider: Object.create(null),
    loadingModelsByProvider: Object.create(null),
    attemptedModelsByProvider: Object.create(null),
    manualRefreshProviders: Object.create(null),
    attachedFiles: [],
    mentionSuggestions: [],
    mentionQuery: "",
    mentionSelectedIndex: 0,
    mentionRequestId: 0,
    mentionDebounceTimer: null,
    renamingSessionId: null,
    renameDraft: "",
    dragDepth: 0,
    nextRpcId: 1,
    pendingRpcs: new Map(),
    get pendingApproval() {
      const visibleRun = getVisibleRun();
      return (visibleRun && visibleRun.pendingApproval) || standalonePendingApproval;
    },
    set pendingApproval(val) {
      if (val) {
        const targetRun =
          (val.run_id && state.runsById.get(val.run_id)) || getVisibleRun();
        if (targetRun) {
          targetRun.pendingApproval = val;
        } else {
          standalonePendingApproval = val;
        }
      } else {
        standalonePendingApproval = null;
        standaloneTerminalHandoffOpened = false;
        const visibleRun = getVisibleRun();
        if (visibleRun) {
          visibleRun.pendingApproval = null;
          visibleRun.terminalHandoffOpened = false;
        }
      }
    },
  };

  let lastAppliedLocale = "";
  let selectSessionSeq = 0;
  const sessionDrafts = new Map();
  let composerId = 1;
  let composingInput = null;

  function watchComposition(input) {
    input.addEventListener("compositionstart", () => {
      composingInput = input;
      if (input === dom.composerInput) dismissMentionPopover();
    });
    input.addEventListener("compositionend", () => {
      if (composingInput !== input) return;
      composingInput = null;
      if (input === dom.composerInput) scheduleMentionLookup();
    });
    input.addEventListener("blur", () => {
      if (composingInput === input) composingInput = null;
    });
  }

  function isImeComposingEvent(e) {
    return (
      composingInput === e.currentTarget ||
      Boolean(e && (e.isComposing || e.key === "Process" || e.keyCode === 229 || e.which === 229))
    );
  }
  let liveRenderRafId = null;
  let renderedLiveRunId = null;
  let timelineFrozenLayer = null;
  let timelineLiveLayer = null;
  let liveProcessDetails = null;
  let liveProcessSummary = null;
  let liveProcessBody = null;
  let liveAssistantBubble = null;
  let liveAssistantContent = null;
  let liveMarkdownCache = null;

  function createIconSvg(kind, extraClass) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", "ui-icon" + (extraClass ? " " + extraClass : ""));
    const add = (tag, attrs) => {
      const node = document.createElementNS(ns, tag);
      for (const [k, v] of Object.entries(attrs)) {
        node.setAttribute(k, v);
      }
      svg.appendChild(node);
    };
    if (kind === "pin") {
      add("path", {
        d: "M9.8 2.2l4 4-1.2 1.2-.9-.3-2.5 2.5.4 1.6-1.1 1.1-2.2-2.2-3.4 3.4-.9-.9 3.4-3.4-2.2-2.2 1.1-1.1 1.6.4 2.5-2.5-.3-.9 1.7-1.7Z",
        fill: "currentColor",
      });
    } else if (kind === "star-filled") {
      add("path", {
        d: "M8 1.6l1.9 3.85 4.25.62-3.08 3 .73 4.23L8 11.3l-3.8 2 .73-4.23-3.08-3 4.25-.62L8 1.6Z",
        fill: "currentColor",
      });
    } else if (kind === "star-outline") {
      add("path", {
        d: "M8 2.1l1.75 3.55 3.92.57-2.84 2.77.67 3.9L8 11.05l-3.5 1.84.67-3.9-2.84-2.77 3.92-.57L8 2.1Z",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linejoin": "round",
      });
    } else if (kind === "close") {
      add("path", {
        d: "M4.2 4.2l7.6 7.6m0-7.6l-7.6 7.6",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.45",
        "stroke-linecap": "round",
      });
    } else if (kind === "spinner") {
      add("circle", {
        cx: "8",
        cy: "8",
        r: "5.5",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.6",
        opacity: "0.25",
      });
      add("path", {
        d: "M8 2.5A5.5 5.5 0 0 1 13.5 8",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.6",
        "stroke-linecap": "round",
      });
    } else if (kind === "sparkle") {
      add("path", {
        d: "M8 1.5l1.4 4.1 4.1 1.4-4.1 1.4L8 12.5l-1.4-4.1L2.5 7l4.1-1.4L8 1.5Z",
        fill: "currentColor",
      });
    } else if (kind === "alert") {
      add("circle", {
        cx: "8",
        cy: "8",
        r: "6",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.45",
      });
      add("path", {
        d: "M8 4.8v3.7",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.55",
        "stroke-linecap": "round",
      });
      add("circle", {
        cx: "8",
        cy: "11.1",
        r: "0.9",
        fill: "currentColor",
      });
    } else if (kind === "pencil") {
      add("path", {
        d: "M11.3 2.3a1.4 1.4 0 0 1 2 2L5.6 12l-2.9.8.8-2.9 7.8-7.6Z",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linejoin": "round",
      });
    } else if (kind === "paperclip") {
      add("path", {
        d: "M11.4 5.2 6.6 10a1.5 1.5 0 0 0 2.1 2.1l5.1-5.1a3 3 0 0 0-4.2-4.2L4.2 8.2a4.3 4.3 0 0 0 6.1 6.1l4.4-4.4",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linecap": "round",
        "stroke-linejoin": "round",
      });
    } else if (kind === "file") {
      add("path", {
        d: "M4 2.25h5.2l2.8 2.8v8.7H4V2.25Z",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linejoin": "round",
      });
      add("path", {
        d: "M9 2.4v2.9h2.9",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linejoin": "round",
      });
    } else if (kind === "folder") {
      add("path", {
        d: "M1.75 3.5A1.25 1.25 0 0 1 3 2.25h3.1l1.15 1.15H13A1.25 1.25 0 0 1 14.25 4.65v7.6A1.25 1.25 0 0 1 13 13.5H3a1.25 1.25 0 0 1-1.25-1.25v-8.75Z",
        fill: "none",
        stroke: "currentColor",
        "stroke-width": "1.25",
        "stroke-linejoin": "round",
      });
    }
    return svg;
  }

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
    errorHint: document.getElementById("error-hint"),
    btnErrorRetry: document.getElementById("btn-error-retry"),
    btnErrorSettings: document.getElementById("btn-error-settings"),
    btnErrorDetails: document.getElementById("btn-error-details"),
    btnErrorDismiss: document.getElementById("btn-error-dismiss"),
    errorDetailsPanel: document.getElementById("error-details-panel"),
    errorDetailsText: document.getElementById("error-details-text"),
    btnErrorCopy: document.getElementById("btn-error-copy"),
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
    btnJumpBottom: document.getElementById("btn-jump-bottom"),
    mentionPopover: document.getElementById("mention-popover"),
    mentionList: document.getElementById("mention-list"),
    btnDismissMention: document.getElementById("btn-dismiss-mention"),
    composer: document.getElementById("composer"),
    attachmentStrip: document.getElementById("attachment-strip"),
    composerInput: document.getElementById("composer-input"),
    providerSelect: document.getElementById("provider-select"),
    modelSelect: document.getElementById("agent-model-select"),
    btnRefreshModels: document.getElementById("btn-refresh-models"),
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
    if (window.LumenI18n && typeof window.LumenI18n.tKey === "function") {
      return window.LumenI18n.tKey(key, vars);
    }
    return key;
  }

  function isZhLocale() {
    const loc =
      (window.LumenI18n && typeof window.LumenI18n.getLocale === "function"
        ? window.LumenI18n.getLocale()
        : "") ||
      (document.documentElement && document.documentElement.lang) ||
      state.locale ||
      "en";
    return /^zh/i.test(loc);
  }

  function tKeyFallback(key, vars, zhFallback, enFallback) {
    if (window.LumenI18n && typeof window.LumenI18n.tKey === "function") {
      const val = window.LumenI18n.tKey(key, vars);
      if (val && val !== key) return val;
    }
    let text = isZhLocale() ? zhFallback : enFallback;
    if (vars && typeof vars === "object") {
      for (const [k, v] of Object.entries(vars)) {
        text = text.split(`{${k}}`).join(String(v));
      }
    }
    return text;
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

  function classifyErrorCodeFromMessage(raw) {
    const lower = String(raw || "").toLowerCase();
    if (
      lower.includes("http 401") ||
      lower.includes("http 403") ||
      lower.includes("unauthorized") ||
      lower.includes("invalid api key") ||
      lower.includes("invalid_api_key") ||
      lower.includes("authentication failed")
    ) {
      return "auth";
    }
    if (
      lower.includes("http 429") ||
      lower.includes("rate limit") ||
      lower.includes("rate_limit") ||
      lower.includes("too many requests") ||
      lower.includes("quota exceeded") ||
      lower.includes("throttl")
    ) {
      return "rate_limited";
    }
    if (
      lower.includes("http 500") ||
      lower.includes("http 502") ||
      lower.includes("http 503") ||
      lower.includes("http 504") ||
      lower.includes("http 529") ||
      lower.includes("internal server error") ||
      lower.includes("bad gateway") ||
      lower.includes("service unavailable") ||
      lower.includes("gateway timeout") ||
      lower.includes("overloaded")
    ) {
      return "server_error";
    }
    if (lower.includes("already has an active run")) {
      return "active_run";
    }
    if (
      lower.includes("requires native host transport") ||
      lower.includes("unsupported provider url scheme")
    ) {
      return "unsupported_transport";
    }
    if (
      lower.includes("provider model must not be empty") ||
      lower.includes("configure an ai provider") ||
      lower.includes("no provider") ||
      lower.includes("api key is required") ||
      lower.includes("missing api key")
    ) {
      return "provider_unconfigured";
    }
    if (
      lower.includes("http 400") ||
      lower.includes("http 404") ||
      lower.includes("http 413") ||
      lower.includes("http 422") ||
      lower.includes("prompt must not be empty") ||
      lower.includes("invalid request") ||
      lower.includes("invalid_request") ||
      lower.includes("context length") ||
      lower.includes("too many tokens") ||
      lower.includes("model not found")
    ) {
      return "invalid_request";
    }
    if (lower.includes("timed out") || lower.includes("timeout") || lower.includes("deadline")) {
      return "timeout";
    }
    if (lower.includes("redirect")) {
      return "redirected";
    }
    if (
      lower.includes("connect") ||
      lower.includes("transport") ||
      lower.includes("dns") ||
      lower.includes("tls") ||
      lower.includes("ssl") ||
      lower.includes("network")
    ) {
      return "transport";
    }
    return "agent_error";
  }

  function buildErrorBannerModel(input, options) {
    const opts = options || {};
    const hasRetryTurn = Boolean(opts.hasRetryTurn);
    const isObj = input && typeof input === "object";
    const rawCode = isObj && input.code ? String(input.code).trim() : "";
    const rawMessage = isObj ? String(input.message || "") : String(input || "");
    const rawDetail = isObj && input.technical_detail ? String(input.technical_detail) : rawMessage;

    let code = rawCode || classifyErrorCodeFromMessage(rawMessage);
    if (code === "no_provider") {
      code = "provider_unconfigured";
    } else if (code === "start_failed" || code === "agent_panic") {
      code = classifyErrorCodeFromMessage(rawMessage);
    }

    const COPY_MAP = {
      rate_limited: {
        titleKey: "agent.err_rate_limited_title",
        hintKey: "agent.err_rate_limited_hint",
        defaultAction: "retry",
      },
      server_error: {
        titleKey: "agent.err_server_error_title",
        hintKey: "agent.err_server_error_hint",
        defaultAction: "retry",
      },
      timeout: {
        titleKey: "agent.err_timeout_title",
        hintKey: "agent.err_timeout_hint",
        defaultAction: "retry",
      },
      transport: {
        titleKey: "agent.err_transport_title",
        hintKey: "agent.err_transport_hint",
        defaultAction: "retry",
      },
      redirected: {
        titleKey: "agent.err_redirected_title",
        hintKey: "agent.err_redirected_hint",
        defaultAction: "retry",
      },
      auth: {
        titleKey: "agent.err_auth_title",
        hintKey: "agent.err_auth_hint",
        defaultAction: "open_settings",
      },
      provider_unconfigured: {
        titleKey: "agent.err_provider_unconfigured_title",
        hintKey: "agent.err_provider_unconfigured_hint",
        defaultAction: "open_settings",
      },
      unsupported_transport: {
        titleKey: "agent.err_unsupported_transport_title",
        hintKey: "agent.err_unsupported_transport_hint",
        defaultAction: "open_settings",
      },
      active_run: {
        titleKey: "agent.err_active_run_title",
        hintKey: "agent.err_active_run_hint",
        defaultAction: "retry",
      },
      invalid_request: {
        titleKey: "agent.err_invalid_request_title",
        hintKey: "agent.err_invalid_request_hint",
        defaultAction: "none",
      },
      agent_error: {
        titleKey: "agent.err_agent_error_title",
        hintKey: "agent.err_agent_error_hint",
        defaultAction: "retry",
      },
    };

    const meta = COPY_MAP[code] || COPY_MAP.agent_error;
    const retryAfterSecs =
      isObj && typeof input.retry_after_secs === "number" && input.retry_after_secs > 0
        ? Math.round(input.retry_after_secs)
        : null;

    const title = tKey(meta.titleKey);
    const hint =
      code === "rate_limited" && retryAfterSecs !== null
        ? tKey("agent.err_rate_limited_hint_secs", { seconds: String(retryAfterSecs) })
        : tKey(meta.hintKey);

    const suggestedAction = isObj && input.suggested_action ? String(input.suggested_action) : "";
    const retryable = isObj && typeof input.retryable === "boolean" ? input.retryable : null;
    const isSettingsCode =
      code === "auth" || code === "provider_unconfigured" || code === "unsupported_transport";

    let primaryAction = "none";
    if (isSettingsCode || suggestedAction === "open_settings") {
      primaryAction = "open_settings";
    } else if (suggestedAction === "dismiss" || retryable === false) {
      primaryAction = "none";
    } else if (meta.defaultAction === "retry" && hasRetryTurn) {
      primaryAction = "retry";
    }

    const detail = rawDetail.trim();
    return {
      code,
      title,
      hint,
      primaryAction,
      technicalDetail: detail || null,
    };
  }

  function showError(input, options) {
    if (!input) {
      state.errorBanner = null;
      dom.errorText.textContent = "";
      if (dom.errorHint) {
        dom.errorHint.textContent = "";
        dom.errorHint.hidden = true;
      }
      if (dom.btnErrorRetry) dom.btnErrorRetry.hidden = true;
      if (dom.btnErrorSettings) dom.btnErrorSettings.hidden = true;
      if (dom.btnErrorDetails) {
        dom.btnErrorDetails.hidden = true;
        dom.btnErrorDetails.setAttribute("aria-expanded", "false");
      }
      if (dom.errorDetailsPanel) dom.errorDetailsPanel.hidden = true;
      if (dom.errorDetailsText) dom.errorDetailsText.textContent = "";
      dom.errorBanner.hidden = true;
      return;
    }

    const model = buildErrorBannerModel(input, options);
    state.errorBanner = model;
    dom.errorText.textContent = model.title;
    if (dom.errorHint) {
      dom.errorHint.textContent = model.hint || "";
      dom.errorHint.hidden = !model.hint;
    }
    if (dom.btnErrorRetry) {
      dom.btnErrorRetry.hidden = model.primaryAction !== "retry";
    }
    if (dom.btnErrorSettings) {
      dom.btnErrorSettings.hidden = model.primaryAction !== "open_settings";
    }
    if (dom.btnErrorDetails) {
      dom.btnErrorDetails.hidden = !model.technicalDetail;
      dom.btnErrorDetails.setAttribute("aria-expanded", "false");
    }
    if (dom.errorDetailsPanel) {
      dom.errorDetailsPanel.hidden = true;
    }
    if (dom.errorDetailsText) {
      dom.errorDetailsText.textContent = model.technicalDetail || "";
    }
    dom.errorBanner.hidden = false;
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

  function createLiveRunState(runId, sessionId, draftToken, turnRequest) {
    return {
      runId,
      sessionId: sessionId || null,
      draftToken: draftToken !== undefined ? draftToken : null,
      turnRequest: turnRequest || null,
      streamingText: "",
      streamingThinking: "",
      liveTools: [],
      pendingApproval: null,
      terminalHandoffOpened: false,
    };
  }

  function getRunForSession(sessionId) {
    if (!sessionId) return null;
    let match = null;
    for (const run of state.runsById.values()) {
      if (run.sessionId === sessionId) {
        if (run.pendingApproval) return run;
        if (!match) match = run;
      }
    }
    return match;
  }

  function getVisibleRun() {
    if (state.activeSessionId !== null) {
      return getRunForSession(state.activeSessionId);
    }
    for (const run of state.runsById.values()) {
      if (run.sessionId === null && run.draftToken === state.draftToken) {
        return run;
      }
    }
    return null;
  }

  function isRunVisible(run) {
    if (!run) return false;
    if (state.activeSessionId !== null) {
      return run.sessionId === state.activeSessionId;
    }
    return run.sessionId === null && run.draftToken === state.draftToken;
  }

  function findPendingStartIndexForCurrentView() {
    if (state.activeSessionId !== null) {
      return state.pendingStarts.findIndex((p) => p.sessionId === state.activeSessionId);
    }
    return state.pendingStarts.findIndex(
      (p) => p.sessionId === null && p.draftToken === state.draftToken
    );
  }

  function isCurrentViewStarting() {
    return findPendingStartIndexForCurrentView() >= 0;
  }

  function isCurrentViewBusy() {
    return Boolean(getVisibleRun()) || isCurrentViewStarting();
  }

  // Session IDs are only assigned once the worker starts. Concurrent starts
  // may arrive in any order, including unrelated launcher-initiated runs.
  function consumePendingStart(requestId) {
    const idx = state.pendingStarts.findIndex((p) => p.requestId === requestId);
    return idx < 0 ? null : state.pendingStarts.splice(idx, 1)[0];
  }

  async function refreshSessions() {
    try {
      const q = dom.sessionSearch.value.trim();
      const res = await callRpc(
        q ? { op: "search_sessions", query: q, limit: 50 } : { op: "list_sessions", limit: 80 }
      );
      state.sessions = (res && res.sessions) || [];
      renderSessions();
    } catch (_) {}
  }

  // A background approval can switch conversations while a file drop is in flight.
  // Keep unsent drafts only in memory, scoped to their own conversation.
  function switchComposer(id, remember = true) {
    const previous = state.activeSessionId;
    const hasDraft =
      dom.composerInput.value || state.attachedFiles.length || state.activeSkill || state.workspacePicked;
    if (remember && previous && hasDraft) {
      sessionDrafts.set(previous, {
        prompt: dom.composerInput.value,
        attachedFiles: state.attachedFiles,
        workspaceDir: state.workspacePicked ? state.workspaceDir : null,
        activeSkill: state.activeSkill,
      });
    }
    const draft = sessionDrafts.get(id);
    sessionDrafts.delete(id);
    composerId++;
    composingInput = null;
    dismissMentionPopover();
    state.activeSessionId = id;
    dom.composerInput.value = draft?.prompt || "";
    state.attachedFiles = draft?.attachedFiles || [];
    state.workspaceDir =
      id === null
        ? draft?.workspaceDir || state.defaultWorkspaceDir || ""
        : draft?.workspaceDir || "";
    state.workspacePicked = Boolean(draft?.workspaceDir);
    state.activeSkill = draft?.activeSkill || null;
    updateWorkspaceLabel();
    updateSkillPill();
    renderSkills();
    renderAttachmentStrip();
    state.lastFailedTurn = null;
    showError("");
    showStatus(draft?.status);
  }

  async function selectSession(id) {
    const reqSeq = ++selectSessionSeq;
    let res = null;
    try {
      res = await callRpc({ op: "get_session", session_id: id });
    } catch (_) {
      return;
    }
    if (reqSeq !== selectSessionSeq) return;
    if (!res || !res.detail) return;
    if (state.activeSessionId !== res.detail.session.id) switchComposer(res.detail.session.id);
    state.messages = res.detail.messages || [];
    state.toolRuns = res.detail.tool_runs || [];
    if (!state.workspacePicked) {
      state.workspaceDir = res.detail.session.workspace_dir || "";
      updateWorkspaceLabel();
    }
    renderSessions();
    renderTimeline();
    updateRunControls();
    renderApproval();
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

  function startSessionRename(session) {
    if (!session || !session.id) return;
    state.renamingSessionId = session.id;
    state.renameDraft = session.title || "";
    renderSessions();
    const input = dom.sessionList.querySelector(".session-rename-input");
    if (input) {
      input.focus();
      if (typeof input.select === "function") input.select();
    }
  }

  function cancelSessionRename() {
    if (!state.renamingSessionId) return;
    state.renamingSessionId = null;
    state.renameDraft = "";
    renderSessions();
  }

  async function commitSessionRename(sessionId) {
    if (!sessionId || state.renamingSessionId !== sessionId) return;
    const nextTitle = String(state.renameDraft || "").trim();
    if (!nextTitle) {
      cancelSessionRename();
      return;
    }
    state.renamingSessionId = null;
    state.renameDraft = "";
    const target = state.sessions.find((x) => x.id === sessionId);
    const prevTitle = target ? target.title : null;
    if (target) target.title = nextTitle;
    renderSessions();
    try {
      await callRpc({ op: "rename_session", session_id: sessionId, title: nextTitle });
      await refreshSessions();
    } catch (err) {
      if (target && prevTitle !== null) target.title = prevTitle;
      renderSessions();
      showError(String(err));
    }
  }

  function renderSessions() {
    if (state.renamingSessionId && composingInput?.classList.contains("session-rename-input")) return;
    dom.sessionList.textContent = "";
    if (!state.sessions.length) {
      const empty = document.createElement("p");
      empty.className = "pane-hint";
      empty.textContent = tKey("agent.no_sessions");
      dom.sessionList.appendChild(empty);
      return;
    }
    for (const s of state.sessions) {
      if (state.renamingSessionId === s.id) {
        const renameRow = document.createElement("div");
        renameRow.className = "session-rename-row";
        renameRow.dataset.sessionId = s.id;
        renameRow.addEventListener("click", (e) => e.stopPropagation());

        const input = document.createElement("input");
        input.type = "text";
        input.className = "session-rename-input";
        input.value = state.renameDraft;
        input.setAttribute("aria-label", tKey("agent.rename"));
        input.addEventListener("input", () => {
          state.renameDraft = input.value;
        });
        watchComposition(input);
        input.addEventListener("keydown", (e) => {
          if (isImeComposingEvent(e)) return;
          if (e.key === "Enter") {
            e.preventDefault();
            e.stopPropagation();
            if (!e.repeat) commitSessionRename(s.id);
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            cancelSessionRename();
          }
        });

        const okBtn = document.createElement("button");
        okBtn.type = "button";
        okBtn.className = "session-rename-ok";
        okBtn.textContent = tKey("agent.rename_confirm");
        okBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          commitSessionRename(s.id);
        });

        renameRow.appendChild(input);
        renameRow.appendChild(okBtn);
        dom.sessionList.appendChild(renameRow);
        continue;
      }

      const sessionRun = getRunForSession(s.id);
      const hasApproval = Boolean(sessionRun && sessionRun.pendingApproval);
      const item = document.createElement("div");
      item.className =
        "session-item" +
        (s.id === state.activeSessionId ? " active" : "") +
        (sessionRun ? " is-running" : "") +
        (hasApproval ? " has-approval" : "");
      item.dataset.sessionId = s.id;

      const top = document.createElement("div");
      top.className = "session-item-top";
      const name = document.createElement("span");
      name.className = "session-name";
      if (s.pinned) {
        name.appendChild(createIconSvg("pin", "ui-icon--sm ui-icon--accent"));
      }
      const titleText = document.createElement("span");
      titleText.textContent = s.title;
      name.appendChild(titleText);
      name.addEventListener("dblclick", (e) => {
        e.stopPropagation();
        startSessionRename(s);
      });
      top.appendChild(name);

      if (sessionRun) {
        const badge = document.createElement("span");
        if (hasApproval) {
          badge.className = "session-status-badge session-status-badge--approval";
          const tip =
            sessionRun.pendingApproval.title ||
            sessionRun.pendingApproval.tool_name ||
            tKey("agent.policy_ask");
          badge.title = tip;
          badge.setAttribute("aria-label", tip);
          badge.appendChild(createIconSvg("alert", "ui-icon--sm"));
        } else {
          badge.className = "session-status-badge session-status-badge--running";
          const tip = tKey("agent.working_live");
          badge.title = tip;
          badge.setAttribute("aria-label", tip);
          badge.appendChild(createIconSvg("spinner", "ui-icon--sm ui-icon--spin"));
        }
        top.appendChild(badge);
      }

      const actions = document.createElement("div");
      actions.className = "session-item-actions";

      const renameBtn = document.createElement("button");
      renameBtn.className = "mini-btn session-rename-btn";
      renameBtn.type = "button";
      renameBtn.appendChild(createIconSvg("pencil", "ui-icon--sm"));
      renameBtn.title = tKey("agent.rename");
      renameBtn.setAttribute("aria-label", renameBtn.title);
      renameBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        startSessionRename(s);
      });

      const pinBtn = document.createElement("button");
      pinBtn.className = "mini-btn";
      pinBtn.type = "button";
      pinBtn.appendChild(createIconSvg(s.pinned ? "star-filled" : "star-outline", "ui-icon--sm"));
      pinBtn.title = tKey(s.pinned ? "agent.unpin" : "agent.pin");
      pinBtn.setAttribute("aria-label", pinBtn.title);
      pinBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        await callRpc({ op: "set_pinned", session_id: s.id, pinned: !s.pinned });
        refreshSessions();
      });

      const delBtn = document.createElement("button");
      delBtn.className = "mini-btn";
      delBtn.type = "button";
      delBtn.appendChild(createIconSvg("close", "ui-icon--sm"));
      delBtn.title = tKey("agent.delete");
      delBtn.setAttribute("aria-label", delBtn.title);
      delBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        for (const [runId, run] of Array.from(state.runsById.entries())) {
          if (run.sessionId === s.id) {
            postToHost({ type: "agent_cancel", run_id: runId });
            state.runsById.delete(runId);
          }
        }
        state.pendingStarts = state.pendingStarts.filter((p) => p.sessionId !== s.id);
        await callRpc({ op: "delete_session", session_id: s.id });
        sessionDrafts.delete(s.id);
        if (state.activeSessionId === s.id) {
          startNewSession(false);
        } else {
          renderSessions();
        }
        refreshSessions();
      });

      actions.appendChild(renameBtn);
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
    dom.skillsList.textContent = "";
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

  function currentActiveProvider() {
    if (!Array.isArray(state.providers) || !state.providers.length) return null;
    if (state.selectedProviderId) {
      const found = state.providers.find((p) => p && p.id === state.selectedProviderId);
      if (found) return found;
    }
    return state.providers.find((p) => p && p.active) || state.providers[0] || null;
  }

  function renderModelSelect() {
    const refreshLabel = tKeyFallback(
      "agent.refresh_models",
      null,
      "刷新模型",
      "Refresh Models"
    );
    const cur = currentActiveProvider();
    const isLoading = Boolean(cur && state.loadingModelsByProvider[cur.id]);
    if (dom.btnRefreshModels) {
      dom.btnRefreshModels.title = refreshLabel;
      dom.btnRefreshModels.setAttribute("aria-label", refreshLabel);
      dom.btnRefreshModels.disabled = !cur || isLoading;
      const icon = dom.btnRefreshModels.querySelector(".ui-icon");
      if (icon && icon.classList) {
        icon.classList.toggle("ui-icon--spin", isLoading);
      }
    }
    if (!dom.modelSelect) return;
    dom.modelSelect.textContent = "";
    if (!cur) {
      dom.modelSelect.disabled = true;
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = tKey("agent.select_model");
      dom.modelSelect.appendChild(opt);
      dom.modelSelect.value = "";
      return;
    }

    dom.modelSelect.disabled = false;
    const discovered = Array.isArray(state.discoveredModelsByProvider[cur.id])
      ? state.discoveredModelsByProvider[cur.id]
      : [];
    const activeModel =
      (state.selectedModelOverride && String(state.selectedModelOverride).trim()) ||
      (cur.model && String(cur.model).trim()) ||
      "";
    const configuredDefault = (cur.model && String(cur.model).trim()) || "";

    const seen = new Set();
    const allModels = [];
    const pushModel = (m) => {
      const trimmed = String(m || "").trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      allModels.push(trimmed);
    };

    // Pin active model (even before discovery completes or if custom-typed) + provider default,
    // then include every discovered model with zero 20-model truncation.
    if (activeModel) pushModel(activeModel);
    if (configuredDefault) pushModel(configuredDefault);
    for (const m of discovered) {
      pushModel(m);
    }

    if (!allModels.length) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = isLoading
        ? tKeyFallback("agent.models_loading", null, "正在拉取模型…", "Loading models…")
        : tKey("agent.select_model");
      opt.selected = true;
      dom.modelSelect.appendChild(opt);
      dom.modelSelect.value = "";
    } else {
      const selectedTarget = activeModel || allModels[0];
      for (const m of allModels) {
        const opt = document.createElement("option");
        opt.value = m;
        opt.textContent = m;
        if (m === selectedTarget) {
          opt.selected = true;
        }
        dom.modelSelect.appendChild(opt);
      }
      dom.modelSelect.value = selectedTarget;
    }

    if (isLoading) {
      dom.modelSelect.title = tKeyFallback(
        "agent.models_loading",
        null,
        "正在拉取模型…",
        "Loading models…"
      );
    } else if (discovered.length > 0) {
      dom.modelSelect.title = tKeyFallback(
        "agent.models_count",
        { count: String(allModels.length) },
        "{count} 个可用模型",
        "{count} models available"
      );
    } else {
      dom.modelSelect.title = tKey("agent.select_model");
    }
  }

  function requestProviderModels(providerId, options) {
    const pid = String(providerId || "").trim();
    if (!pid) return;
    const force = Boolean(options && options.force);
    const manual = Boolean(options && options.manual);
    if (state.loadingModelsByProvider[pid]) return;
    if (!force && state.attemptedModelsByProvider[pid]) return;
    state.loadingModelsByProvider[pid] = true;
    state.attemptedModelsByProvider[pid] = true;
    if (manual) {
      state.manualRefreshProviders[pid] = true;
    }
    renderModelSelect();
    postToHost({
      type: "fetch_provider_models",
      provider_id: pid,
    });
  }

  function renderProviderSelect() {
    if (!dom.providerSelect) return;
    dom.providerSelect.textContent = "";
    if (!state.providers.length) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = tKey("agent.select_model");
      dom.providerSelect.appendChild(opt);
      dom.providerSelect.value = "";
      renderModelSelect();
      return;
    }
    const cur = currentActiveProvider();
    const currentId = cur ? cur.id : "";
    for (const p of state.providers) {
      const opt = document.createElement("option");
      opt.value = p.id;
      if (dom.modelSelect) {
        opt.textContent = p.name;
      } else {
        const modelLabel =
          p.id === currentId && state.selectedModelOverride
            ? state.selectedModelOverride
            : p.model || p.name;
        opt.textContent = p.name + " · " + modelLabel;
      }
      if (p.id === currentId) opt.selected = true;
      dom.providerSelect.appendChild(opt);
    }
    dom.providerSelect.value = currentId;
    renderModelSelect();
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

  const CODE_KEYWORDS = new Set([
    "async", "await", "break", "case", "catch", "class", "const", "continue", "crate",
    "def", "default", "defer", "del", "do", "elif", "else", "enum", "export", "extends",
    "extern", "false", "finally", "fn", "for", "from", "func", "function", "go", "if",
    "impl", "import", "in", "interface", "is", "lambda", "let", "loop", "match", "mod",
    "move", "mut", "new", "nil", "none", "not", "null", "or", "package", "pass", "pub",
    "raise", "ref", "return", "select", "self", "static", "struct", "super", "switch",
    "then", "this", "throw", "trait", "true", "try", "type", "typeof", "undefined",
    "unsafe", "use", "var", "void", "where", "while", "with", "yield",
    "SELECT", "FROM", "WHERE", "INSERT", "INTO", "UPDATE", "DELETE", "JOIN", "ORDER", "GROUP", "BY", "LIMIT",
  ]);

  function appendHighlightedCode(codeEl, rawCode, lang) {
    const text = String(rawCode || "");
    const lowerLang = String(lang || "").trim().toLowerCase();
    const supportsHashComment =
      lowerLang === "py" ||
      lowerLang === "python" ||
      lowerLang === "sh" ||
      lowerLang === "bash" ||
      lowerLang === "zsh" ||
      lowerLang === "ps1" ||
      lowerLang === "powershell" ||
      lowerLang === "yaml" ||
      lowerLang === "yml" ||
      lowerLang === "toml";
    const tokenRe = supportsHashComment
      ? /(#[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|\b\d+(?:\.\d+)?(?:e[+-]?\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b)/g
      : /(\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|\b\d+(?:\.\d+)?(?:e[+-]?\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b)/g;

    let last = 0;
    let m;
    const frag = document.createDocumentFragment();
    while ((m = tokenRe.exec(text)) !== null) {
      if (m.index > last) {
        frag.appendChild(document.createTextNode(text.slice(last, m.index)));
      }
      const tok = m[0];
      let cls = "";
      if (tok.startsWith("//") || tok.startsWith("/*") || (supportsHashComment && tok.startsWith("#"))) {
        cls = "tok-com";
      } else if (tok.startsWith("\"") || tok.startsWith("'") || tok.startsWith("`")) {
        cls = "tok-str";
      } else if (/^\d/.test(tok)) {
        cls = "tok-num";
      } else if (CODE_KEYWORDS.has(tok)) {
        cls = "tok-kw";
      } else if (/^[A-Z][A-Za-z0-9_]*$/.test(tok)) {
        cls = "tok-type";
      } else if (text[tokenRe.lastIndex] === "(") {
        cls = "tok-fn";
      }

      if (cls) {
        const span = document.createElement("span");
        span.className = cls;
        span.textContent = tok;
        frag.appendChild(span);
      } else {
        frag.appendChild(document.createTextNode(tok));
      }
      last = tokenRe.lastIndex;
    }
    if (last < text.length) {
      frag.appendChild(document.createTextNode(text.slice(last)));
    }
    codeEl.appendChild(frag);
  }

  function appendMarkdownBlocks(target, rawText) {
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
        const lang = trimmed.slice(3).trim().split(/\s+/)[0] || "";
        i++;
        const codeLines = [];
        while (i < lines.length && !lines[i].trim().startsWith("```")) {
          codeLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
        const rawCode = codeLines.join("\n");
        const wrap = document.createElement("div");
        wrap.className = "code-block-wrap";
        if (lang) {
          const header = document.createElement("div");
          header.className = "code-block-header";
          const langLabel = document.createElement("span");
          langLabel.className = "code-block-lang";
          langLabel.textContent = lang;
          header.appendChild(langLabel);
          const copyBtn = document.createElement("button");
          copyBtn.type = "button";
          copyBtn.className = "mini-btn";
          copyBtn.textContent = tKey("agent.copy_reply");
          copyBtn.addEventListener("click", () => {
            if (navigator.clipboard && navigator.clipboard.writeText) {
              navigator.clipboard.writeText(rawCode).then(() => {
                copyBtn.textContent = tKey("agent.copied");
                setTimeout(() => { copyBtn.textContent = tKey("agent.copy_reply"); }, 1400);
              }).catch(() => {});
            }
          });
          header.appendChild(copyBtn);
          wrap.appendChild(header);
        }
        const pre = document.createElement("pre");
        const code = document.createElement("code");
        appendHighlightedCode(code, rawCode, lang);
        pre.appendChild(code);
        wrap.appendChild(pre);
        target.appendChild(wrap);
        continue;
      }

      // Heading
      const heading = /^(#{1,4})\s+(.*)$/.exec(trimmed);
      if (heading) {
        const level = Math.min(3, heading[1].length);
        const h = document.createElement("h" + level);
        appendInlineMarkdown(h, heading[2]);
        target.appendChild(h);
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
        target.appendChild(wrap);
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
        target.appendChild(bq);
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
        target.appendChild(ul);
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
        target.appendChild(ol);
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
      target.appendChild(p);
    }
  }

  function renderMarkdown(rawText) {
    const root = document.createElement("div");
    root.className = "md-body";
    appendMarkdownBlocks(root, rawText);
    return root;
  }

  function splitClosedMarkdownPrefix(tailText) {
    const infos = [];
    let pos = 0;
    while (pos <= tailText.length) {
      const nl = tailText.indexOf("\n", pos);
      if (nl === -1) {
        if (pos < tailText.length) {
          infos.push({ text: tailText.slice(pos), start: pos, end: tailText.length, hasNl: false });
        }
        break;
      }
      infos.push({ text: tailText.slice(pos, nl), start: pos, end: nl + 1, hasNl: true });
      pos = nl + 1;
      if (pos === tailText.length) break;
    }

    let consumedLen = 0;
    let i = 0;
    while (i < infos.length) {
      const info = infos[i];
      const trimmed = info.text.trim();
      if (!trimmed) {
        if (info.hasNl) {
          consumedLen = info.end;
          i++;
          continue;
        }
        break;
      }

      // Fenced code block: closed only when matching closing fence line ends with newline.
      if (trimmed.startsWith("```")) {
        let j = i + 1;
        let closedAt = -1;
        while (j < infos.length) {
          if (infos[j].text.trim().startsWith("```")) {
            if (infos[j].hasNl) {
              closedAt = j;
            }
            break;
          }
          j++;
        }
        if (closedAt >= 0) {
          consumedLen = infos[closedAt].end;
          i = closedAt + 1;
          continue;
        }
        break;
      }

      // Heading: closed once terminated by newline.
      if (/^#{1,4}\s+/.test(trimmed)) {
        if (info.hasNl) {
          consumedLen = info.end;
          i++;
          continue;
        }
        break;
      }

      // Table: closed once followed by a complete (newline-terminated) blank or non-table line.
      if (trimmed.includes("|") && i + 1 < infos.length && isTableSeparator(infos[i + 1].text)) {
        let j = i + 2;
        while (j < infos.length && infos[j].text.trim() && infos[j].text.trim().includes("|")) {
          j++;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      // Blockquote: closed once followed by a complete (newline-terminated) blank or non-blockquote line.
      if (trimmed.startsWith(">")) {
        let j = i + 1;
        while (j < infos.length && infos[j].text.trim().startsWith(">")) {
          j++;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      // Unordered list: closed once followed by a complete (newline-terminated) blank or non-list line.
      if (/^[-*+]\s+/.test(trimmed)) {
        let j = i + 1;
        while (j < infos.length && /^\s*[-*+]\s+/.test(infos[j].text)) {
          j++;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      // Ordered list: closed once followed by a complete (newline-terminated) blank or non-list line.
      if (/^\d+[.)]\s+/.test(trimmed)) {
        let j = i + 1;
        while (j < infos.length && /^\s*\d+[.)]\s+/.test(infos[j].text)) {
          j++;
        }
        if (j < infos.length && infos[j].hasNl) {
          consumedLen = infos[j - 1].end;
          i = j;
          continue;
        }
        break;
      }

      // Paragraph: closed once terminated by a complete (newline-terminated) blank line or new block line.
      let j = i + 1;
      while (j < infos.length) {
        const nt = infos[j].text.trim();
        if (
          !nt ||
          nt.startsWith("```") ||
          /^#{1,4}\s+/.test(nt) ||
          nt.startsWith(">") ||
          /^[-*+]\s+/.test(nt) ||
          /^\d+[.)]\s+/.test(nt) ||
          (nt.includes("|") && j + 1 < infos.length && isTableSeparator(infos[j + 1].text))
        ) {
          break;
        }
        j++;
      }
      if (j < infos.length && infos[j].hasNl) {
        consumedLen = infos[j - 1].end;
        i = j;
        continue;
      }
      break;
    }

    return {
      closedText: consumedLen > 0 ? tailText.slice(0, consumedLen) : "",
      consumedLen,
      activeTail: tailText.slice(consumedLen),
    };
  }

  function createStreamingMarkdownCache() {
    return { frozenOffset: 0, frozenPrefix: "", frozenCount: 0, lastText: "" };
  }

  function patchStreamingMarkdown(container, rawText, cache) {
    const normalized = String(rawText || "").replace(/\r\n/g, "\n");
    if (cache.lastText === normalized && container.childNodes.length >= cache.frozenCount) {
      return;
    }
    if (
      cache.frozenOffset > normalized.length ||
      normalized.slice(0, cache.frozenOffset) !== cache.frozenPrefix
    ) {
      cache.frozenOffset = 0;
      cache.frozenPrefix = "";
      cache.frozenCount = 0;
      container.textContent = "";
    }

    // Remove only the trailing unclosed active block node(s); all frozen prefix nodes stay intact.
    while (container.childNodes.length > cache.frozenCount) {
      container.lastChild.remove();
    }

    const tail = normalized.slice(cache.frozenOffset);
    const { closedText, consumedLen, activeTail } = splitClosedMarkdownPrefix(tail);
    if (consumedLen > 0) {
      const frozenFrag = document.createDocumentFragment();
      appendMarkdownBlocks(frozenFrag, closedText);
      container.appendChild(frozenFrag);
      cache.frozenCount = container.childNodes.length;
      cache.frozenOffset += consumedLen;
      cache.frozenPrefix = normalized.slice(0, cache.frozenOffset);
    }
    if (activeTail) {
      const tailFrag = document.createDocumentFragment();
      appendMarkdownBlocks(tailFrag, activeTail);
      container.appendChild(tailFrag);
    }
    cache.lastText = normalized;
  }

  function fillProcessSummary(summary, thinkingBlocks, tools, isRunning) {
    summary.textContent = "";
    const toolCount = tools.length;
    const hasThinking = thinkingBlocks.length > 0;
    let label = "";
    if (isRunning) {
      summary.appendChild(createIconSvg("spinner", "ui-icon--sm ui-icon--accent ui-icon--spin"));
      const activeTool = [...tools].reverse().find((t) => t.status === "running");
      if (activeTool) {
        label = tKey("agent.running_step") + " " + activeTool.tool_name + "…";
      } else if (hasThinking) {
        label = tKey("agent.thinking_live");
      } else {
        label = tKey("agent.working_live");
      }
    } else if (toolCount > 0 && hasThinking) {
      label = tKey("agent.process_thinking_and_tools", { count: String(toolCount) });
    } else if (toolCount > 0) {
      label = tKey("agent.process_tools_only", { count: String(toolCount) });
    } else {
      label = tKey("agent.process_thinking_only");
    }
    const span = document.createElement("span");
    span.textContent = label;
    summary.appendChild(span);
  }

  function buildProcessCard(thinkingBlocks, tools, isRunning) {
    const details = document.createElement("details");
    details.className = "process-card";
    const summary = document.createElement("summary");
    summary.className = "process-summary";
    fillProcessSummary(summary, thinkingBlocks, tools, isRunning);
    details.appendChild(summary);

    const body = document.createElement("div");
    body.className = "process-body";
    if (thinkingBlocks.length > 0) {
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

  function ensureTimelineLayers() {
    if (!timelineFrozenLayer || !timelineLiveLayer || timelineFrozenLayer.parentElement !== dom.timeline) {
      dom.timeline.textContent = "";
      timelineFrozenLayer = document.createElement("div");
      timelineFrozenLayer.className = "timeline-frozen";
      timelineLiveLayer = document.createElement("div");
      timelineLiveLayer.className = "timeline-live";
      dom.timeline.appendChild(timelineFrozenLayer);
      dom.timeline.appendChild(timelineLiveLayer);
      resetLiveNodes();
    }
  }

  function resetLiveNodes() {
    if (timelineLiveLayer) {
      timelineLiveLayer.textContent = "";
    }
    renderedLiveRunId = null;
    liveProcessDetails = null;
    liveProcessSummary = null;
    liveProcessBody = null;
    liveAssistantBubble = null;
    liveAssistantContent = null;
    liveMarkdownCache = null;
  }

  function isLiveVisibleForCurrentSession() {
    const run = getVisibleRun();
    if (!run) return false;
    return Boolean(
      run.streamingText || run.streamingThinking || run.liveTools.length || run.runId
    );
  }

  function isNearTimelineBottom() {
    return dom.timeline.scrollHeight - dom.timeline.scrollTop - dom.timeline.clientHeight < 96;
  }

  function updateJumpToBottomButton() {
    if (!dom.btnJumpBottom) return;
    const hasContent = state.messages.length > 0 || Boolean(getVisibleRun());
    const show = hasContent && !isNearTimelineBottom();
    dom.btnJumpBottom.hidden = !show;
  }

  function jumpToTimelineBottom() {
    if (typeof dom.timeline.scrollTo === "function") {
      dom.timeline.scrollTo({ top: dom.timeline.scrollHeight, behavior: "smooth" });
    } else {
      dom.timeline.scrollTop = dom.timeline.scrollHeight;
    }
    if (dom.btnJumpBottom) {
      dom.btnJumpBottom.hidden = true;
    }
  }

  function basenameOfPath(rawPath) {
    const cleaned = String(rawPath || "").replace(/[\\/]+$/, "");
    const parts = cleaned.split(/[\\/]/);
    return parts[parts.length - 1] || cleaned;
  }

  function attachFiles(paths) {
    const keys = new Set(state.attachedFiles.map((p) => p.toLowerCase()));
    const additions = [];
    for (const raw of paths) {
      const trimmed = raw.trim();
      const key = trimmed.toLowerCase();
      if (!trimmed || keys.has(key)) continue;
      if (keys.size >= 32) {
        showStatus(tKey("agent.attachment_limit"));
        return false;
      }
      keys.add(key);
      additions.push(trimmed);
    }
    if (additions.length) {
      state.attachedFiles.push(...additions);
      renderAttachmentStrip();
    }
    return true;
  }

  function removeAttachedFile(path) {
    const before = state.attachedFiles.length;
    state.attachedFiles = state.attachedFiles.filter((p) => p !== path);
    if (state.attachedFiles.length !== before) {
      renderAttachmentStrip();
    }
  }

  function clearAttachedFiles() {
    if (!state.attachedFiles.length) return;
    state.attachedFiles = [];
    renderAttachmentStrip();
  }

  function renderAttachmentStrip() {
    if (!dom.attachmentStrip) return;
    dom.attachmentStrip.textContent = "";
    if (!state.attachedFiles.length) {
      dom.attachmentStrip.hidden = true;
      return;
    }
    for (const filePath of state.attachedFiles) {
      const name = basenameOfPath(filePath);
      const chip = document.createElement("div");
      chip.className = "attachment-chip";
      chip.dataset.path = filePath;
      chip.title = filePath;

      chip.appendChild(createIconSvg("paperclip", "ui-icon--sm attachment-chip-icon"));

      const label = document.createElement("span");
      label.className = "attachment-chip-name";
      label.textContent = name;
      chip.appendChild(label);

      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "attachment-chip-remove";
      const removeLabel = tKey("agent.remove_attachment", { name });
      removeBtn.title = removeLabel;
      removeBtn.setAttribute("aria-label", removeLabel);
      removeBtn.appendChild(createIconSvg("close", "ui-icon--sm"));
      removeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        removeAttachedFile(filePath);
      });
      chip.appendChild(removeBtn);

      dom.attachmentStrip.appendChild(chip);
    }
    dom.attachmentStrip.hidden = false;
  }

  function extractActiveMention(text, cursorPos) {
    const str = String(text || "");
    const pos =
      typeof cursorPos === "number" && cursorPos >= 0 && cursorPos <= str.length
        ? cursorPos
        : str.length;
    const prefix = str.slice(0, pos);
    if (!prefix || /\s$/.test(prefix)) return null;
    let tokenStart = 0;
    for (let i = prefix.length - 1; i >= 0; i--) {
      if (/\s/.test(prefix[i])) {
        tokenStart = i + 1;
        break;
      }
    }
    if (prefix[tokenStart] !== "@") return null;
    const query = prefix.slice(tokenStart + 1);
    if (!query || query.length > 64) return null;
    return { start: tokenStart, end: pos, query };
  }

  function dismissMentionPopover() {
    state.mentionRequestId++;
    state.mentionQuery = "";
    if (state.mentionDebounceTimer !== null) {
      clearTimeout(state.mentionDebounceTimer);
      state.mentionDebounceTimer = null;
    }
    state.mentionSuggestions = [];
    state.mentionSelectedIndex = 0;
    if (dom.mentionList) dom.mentionList.textContent = "";
    if (dom.mentionPopover) dom.mentionPopover.hidden = true;
  }

  function renderMentionPopover() {
    if (!dom.mentionPopover || !dom.mentionList) return;
    dom.mentionList.textContent = "";
    if (!state.mentionSuggestions.length) {
      dom.mentionPopover.hidden = true;
      return;
    }
    if (state.mentionSelectedIndex >= state.mentionSuggestions.length) {
      state.mentionSelectedIndex = 0;
    }
    state.mentionSuggestions.forEach((hit, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      const isDir = hit.kind === "directory";
      btn.className =
        "mention-item" +
        (idx === state.mentionSelectedIndex ? " active" : "") +
        (isDir ? " is-dir" : "");
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", idx === state.mentionSelectedIndex ? "true" : "false");
      btn.dataset.path = hit.path;

      btn.appendChild(createIconSvg(isDir ? "folder" : "file", "mention-icon"));

      const meta = document.createElement("span");
      meta.className = "mention-meta";

      const nameEl = document.createElement("span");
      nameEl.className = "mention-name";
      nameEl.textContent = hit.name || basenameOfPath(hit.path);
      meta.appendChild(nameEl);

      if (hit.parent) {
        const parentEl = document.createElement("span");
        parentEl.className = "mention-parent";
        parentEl.textContent = hit.parent;
        parentEl.title = hit.path;
        meta.appendChild(parentEl);
      }

      btn.appendChild(meta);
      btn.addEventListener("mousedown", (e) => {
        e.preventDefault();
      });
      btn.addEventListener("click", () => {
        applyMentionSelection(hit);
      });
      dom.mentionList.appendChild(btn);
    });
    dom.mentionPopover.hidden = false;
    dom.mentionList.children[state.mentionSelectedIndex]?.scrollIntoView?.({ block: "nearest" });
  }

  function scheduleMentionLookup() {
    dismissMentionPopover();
    const token = extractActiveMention(dom.composerInput.value, dom.composerInput.selectionStart);
    if (!token) return;
    const query = token.query;
    state.mentionDebounceTimer = setTimeout(() => {
      state.mentionDebounceTimer = null;
      const reqId = state.mentionRequestId;
      postToHost({
        type: "agent_search_files",
        request_id: reqId,
        query,
        limit: 6,
      });
    }, 80);
  }

  function applyMentionSelection(hit) {
    if (!hit || !hit.path) return;
    const val = dom.composerInput.value;
    const token = extractActiveMention(val, dom.composerInput.selectionStart);
    if (!token || token.query !== state.mentionQuery || !state.mentionSuggestions.includes(hit)) {
      dismissMentionPopover();
      return;
    }
    if (!attachFiles([hit.path])) {
      dismissMentionPopover();
      return;
    }
    const displayName = hit.name || basenameOfPath(hit.path);
    const replacement = "@" + displayName + " ";
    dom.composerInput.value = val.slice(0, token.start) + replacement + val.slice(token.end);
    const nextCursor = token.start + replacement.length;
    if (typeof dom.composerInput.setSelectionRange === "function") {
      dom.composerInput.setSelectionRange(nextCursor, nextCursor);
    }
    dismissMentionPopover();
    dom.composerInput.focus();
  }

  function hasFileTransfer(e) {
    const dt = e && e.dataTransfer;
    if (!dt) return false;
    if (dt.files && dt.files.length > 0) return true;
    const types = dt.types;
    if (!types) return false;
    if (typeof types.includes === "function") return types.includes("Files");
    if (typeof types.contains === "function") return types.contains("Files");
    return Array.from(types).includes("Files");
  }

  function setDropTargetActive(active) {
    if (dom.composer) {
      dom.composer.classList.toggle("drop-targeted", Boolean(active));
    }
  }

  function handleDroppedFilesEvent(e) {
    const files = e.dataTransfer.files;
    if (!files || !files.length) return;
    if (files.length > 32) {
      showStatus(tKey("agent.attachment_limit"));
      return;
    }
    try {
      // Paths come only from native ICoreWebView2File objects. No JS path fallback.
      window.chrome.webview.postMessageWithAdditionalObjects(
        { type: "agent_drop_files", draft_id: composerId },
        Array.from(files)
      );
    } catch {
      showStatus(tKey("agent.drop_invalid_rejected", { count: String(files.length) }));
    }
  }

  function cancelPendingLiveRender() {
    if (liveRenderRafId !== null) {
      cancelAnimationFrame(liveRenderRafId);
      liveRenderRafId = null;
    }
  }

  function scheduleLiveRender() {
    if (liveRenderRafId !== null) return;
    liveRenderRafId = requestAnimationFrame(() => {
      liveRenderRafId = null;
      patchLiveLayer();
    });
  }

  function patchLiveLayer() {
    ensureTimelineLayers();
    const shouldStick = isNearTimelineBottom();
    const run = getVisibleRun();
    const nextRunId = run ? run.runId : null;

    if (nextRunId !== renderedLiveRunId) {
      resetLiveNodes();
      renderedLiveRunId = nextRunId;
    }

    if (!run) {
      resetLiveNodes();
      if (!timelineFrozenLayer.childNodes.length) {
        renderFrozenTimeline();
      }
      return;
    }

    // Remove welcome box if streaming starts on an empty chat without wiping frozen turns
    const welcome = timelineFrozenLayer.querySelector(".welcome-box");
    if (welcome) {
      welcome.remove();
    }

    const needProcess = Boolean(
      run.streamingThinking || run.liveTools.length || (run.runId && !run.streamingText)
    );
    if (needProcess) {
      const liveThink = run.streamingThinking.trim() ? [run.streamingThinking.trim()] : [];
      if (!liveProcessDetails) {
        liveProcessDetails = document.createElement("details");
        liveProcessDetails.className = "process-card";
        liveProcessSummary = document.createElement("summary");
        liveProcessSummary.className = "process-summary";
        liveProcessBody = document.createElement("div");
        liveProcessBody.className = "process-body";
        liveProcessDetails.appendChild(liveProcessSummary);
        liveProcessDetails.appendChild(liveProcessBody);
        timelineLiveLayer.insertBefore(liveProcessDetails, timelineLiveLayer.firstChild);
      }
      fillProcessSummary(liveProcessSummary, liveThink, run.liveTools, Boolean(run.runId));

      // Incrementally patch thinking text & tool cards inside liveProcessBody (preserving <details open>)
      let thinkBox = liveProcessBody.querySelector(".thinking-box");
      if (liveThink.length > 0) {
        if (!thinkBox) {
          thinkBox = document.createElement("div");
          thinkBox.className = "thinking-box";
          liveProcessBody.insertBefore(thinkBox, liveProcessBody.firstChild);
        }
        thinkBox.textContent = liveThink.join("\n\n");
      } else if (thinkBox) {
        thinkBox.remove();
      }

      const existingToolCards = Array.from(liveProcessBody.querySelectorAll(".tool-card"));
      for (let i = 0; i < run.liveTools.length; i++) {
        const nextCard = buildToolCard(run.liveTools[i]);
        if (i < existingToolCards.length) {
          liveProcessBody.replaceChild(nextCard, existingToolCards[i]);
        } else {
          liveProcessBody.appendChild(nextCard);
        }
      }
      for (let i = run.liveTools.length; i < existingToolCards.length; i++) {
        existingToolCards[i].remove();
      }
    } else if (liveProcessDetails) {
      liveProcessDetails.remove();
      liveProcessDetails = null;
      liveProcessSummary = null;
      liveProcessBody = null;
    }

    if (run.streamingText) {
      if (!liveAssistantBubble) {
        liveAssistantBubble = buildAssistantBubble("", true);
        liveAssistantContent = liveAssistantBubble.querySelector(".md-body");
        if (!liveAssistantContent) {
          liveAssistantContent = document.createElement("div");
          liveAssistantContent.className = "md-body";
          liveAssistantBubble.appendChild(liveAssistantContent);
        }
        liveMarkdownCache = createStreamingMarkdownCache();
        timelineLiveLayer.appendChild(liveAssistantBubble);
      }
      if (!liveMarkdownCache) {
        liveMarkdownCache = createStreamingMarkdownCache();
      }
      patchStreamingMarkdown(liveAssistantContent, run.streamingText, liveMarkdownCache);
    } else if (liveAssistantBubble) {
      liveAssistantBubble.remove();
      liveAssistantBubble = null;
      liveAssistantContent = null;
      liveMarkdownCache = null;
    }

    if (shouldStick) {
      dom.timeline.scrollTop = dom.timeline.scrollHeight;
    }
    updateJumpToBottomButton();
  }

  function renderFrozenTimeline() {
    ensureTimelineLayers();
    timelineFrozenLayer.textContent = "";
    const turns = groupConversationTurns(state.messages, state.toolRuns);
    const hasLive = isLiveVisibleForCurrentSession();
    if (!turns.length && !hasLive) {
      const box = document.createElement("div");
      box.className = "welcome-box";
      const head = document.createElement("div");
      head.className = "welcome-head";
      const logo = document.createElement("img");
      logo.className = "welcome-logo";
      logo.src = "/lumen-icon.png";
      logo.alt = "";
      logo.width = 32;
      logo.height = 32;
      const h2 = document.createElement("h2");
      h2.textContent = tKey("agent.welcome_title");
      head.appendChild(logo);
      head.appendChild(h2);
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
      box.appendChild(head);
      box.appendChild(p);
      box.appendChild(chips);
      timelineFrozenLayer.appendChild(box);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const turn of turns) {
      if (turn.userMessage) {
        const el = document.createElement("div");
        el.className = "msg-user";
        el.textContent = turn.userMessage.content;
        frag.appendChild(el);
      }
      if (turn.thinkingBlocks.length || turn.toolRuns.length) {
        frag.appendChild(buildProcessCard(turn.thinkingBlocks, turn.toolRuns, false));
      }
      for (const answer of turn.finalAnswers) {
        frag.appendChild(buildAssistantBubble(answer, false));
      }
    }
    timelineFrozenLayer.appendChild(frag);
  }

  function renderTimeline() {
    cancelPendingLiveRender();
    renderFrozenTimeline();
    patchLiveLayer();
    dom.timeline.scrollTop = dom.timeline.scrollHeight;
    updateJumpToBottomButton();
  }

  function buildAssistantBubble(text, streaming) {
    const el = document.createElement("div");
    el.className = "msg-assistant";
    const meta = document.createElement("div");
    meta.className = "msg-meta";
    const title = document.createElement("span");
    title.className = "session-name";
    title.appendChild(createIconSvg("sparkle", "ui-icon--sm ui-icon--accent"));
    const label = document.createElement("span");
    label.textContent = streaming ? "Lumen AI …" : "Lumen AI";
    title.appendChild(label);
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
    const visibleRun = getVisibleRun();
    const p = (visibleRun && visibleRun.pendingApproval) || standalonePendingApproval;
    const handoffOpened =
      visibleRun && visibleRun.pendingApproval
        ? Boolean(visibleRun.terminalHandoffOpened)
        : standaloneTerminalHandoffOpened;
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
    dom.btnRanTerminal.hidden = !(isShell && (p.requires_terminal_handoff || handoffOpened));
    if (dom.btnAllowSession) {
      dom.btnAllowSession.hidden = Boolean(p.requires_terminal_handoff);
    }
  }

  function updateRunControls() {
    const running = Boolean(getVisibleRun());
    const starting = !running && isCurrentViewStarting();
    dom.btnSend.hidden = running;
    dom.btnSend.disabled = starting;
    dom.btnStop.hidden = !running;
  }

  function sendPrompt(overrideText, opts) {
    const options = opts || {};
    const text = (overrideText !== undefined ? overrideText : dom.composerInput.value).trim();
    if (!text || isCurrentViewBusy()) return;
    if (overrideText === undefined) {
      dom.composerInput.value = "";
      composerId++;
    }
    dismissMentionPopover();
    const targetAttachedFiles =
      options.attachedFiles !== undefined
        ? options.attachedFiles.slice()
        : state.attachedFiles.slice();
    if (options.attachedFiles === undefined) {
      clearAttachedFiles();
    }
    showError("");
    showStatus("");
    const targetSessionId =
      options.sessionId !== undefined ? options.sessionId : state.activeSessionId;
    const targetWorkspaceDir =
      options.workspaceDir !== undefined ? options.workspaceDir : state.workspaceDir || null;
    const targetActiveSkill =
      options.activeSkill !== undefined ? options.activeSkill : state.activeSkill;
    const turnRequest = {
      prompt: text,
      sessionId: targetSessionId,
      workspaceDir: targetWorkspaceDir,
      activeSkill: targetActiveSkill,
      attachedFiles: targetAttachedFiles,
    };
    state.lastFailedTurn = null;
    const requestId = state.nextStartId++;
    state.pendingStarts.push({
      requestId,
      sessionId: targetSessionId,
      draftToken: targetSessionId === null ? state.draftToken : null,
      turnRequest,
    });
    const lastMsg = state.messages.length > 0 ? state.messages[state.messages.length - 1] : null;
    const alreadyHasTrailingUserPrompt = Boolean(
      options.isRetry && lastMsg && lastMsg.role === "user" && lastMsg.content === text
    );
    if (!alreadyHasTrailingUserPrompt) {
      state.messages.push({
        id: -Date.now(),
        role: "user",
        content: text,
      });
    }
    renderTimeline();
    updateRunControls();
    renderApproval();
    postToHost({
      type: "agent_start_run",
      request_id: requestId,
      session_id: targetSessionId,
      prompt: text,
      workspace_dir: targetWorkspaceDir,
      active_skill: targetActiveSkill,
      attached_files: targetAttachedFiles,
    });
  }

  function retryLastFailedTurn() {
    const failed = state.lastFailedTurn;
    if (!failed || isCurrentViewBusy()) return;
    if (failed.sessionId && state.activeSessionId !== failed.sessionId) {
      switchComposer(failed.sessionId);
    }
    sendPrompt(failed.prompt, {
      isRetry: true,
      sessionId: failed.sessionId,
      workspaceDir: failed.workspaceDir,
      activeSkill: failed.activeSkill,
      attachedFiles: failed.attachedFiles || [],
    });
  }

  function submitApprovalDecision(decision) {
    const visibleRun = getVisibleRun();
    const p = (visibleRun && visibleRun.pendingApproval) || standalonePendingApproval;
    if (!p) return;
    if (p.run_id && state.runsById.has(p.run_id)) {
      const targetRun = state.runsById.get(p.run_id);
      targetRun.pendingApproval = null;
      targetRun.terminalHandoffOpened = false;
    }
    if (visibleRun && visibleRun.pendingApproval === p) {
      visibleRun.pendingApproval = null;
      visibleRun.terminalHandoffOpened = false;
    }
    if (standalonePendingApproval === p) {
      standalonePendingApproval = null;
      standaloneTerminalHandoffOpened = false;
    }
    renderApproval();
    renderSessions();
    postToHost({
      type: "agent_approve",
      run_id: p.run_id,
      approval_id: p.approval_id,
      decision,
      note: null,
    });
  }

  function handleAgentEvent(ev, requestId) {
    if (!ev || !ev.type) return;
    switch (ev.type) {
      case "run_started": {
        if (!ev.run_id) return;
        const matchedPending = consumePendingStart(requestId);
        const sessionId = ev.session_id || (matchedPending ? matchedPending.sessionId : null);
        const draftToken = matchedPending
          ? matchedPending.draftToken
          : state.activeSessionId === null && !sessionId
            ? state.draftToken
            : null;
        const existing = state.runsById.get(ev.run_id);
        const run =
          existing ||
          createLiveRunState(
            ev.run_id,
            sessionId,
            draftToken,
            matchedPending ? matchedPending.turnRequest : null
          );
        if (sessionId) run.sessionId = sessionId;
        if (draftToken !== null && run.draftToken === null) run.draftToken = draftToken;
        if (matchedPending && matchedPending.turnRequest && !run.turnRequest) {
          run.turnRequest = matchedPending.turnRequest;
        }
        state.runsById.set(ev.run_id, run);

        if (sessionId) {
          if (matchedPending) {
            if (
              matchedPending.sessionId === null &&
              state.activeSessionId === null &&
              state.draftToken === matchedPending.draftToken
            ) {
              state.activeSessionId = sessionId;
            }
          } else if (
            state.activeSessionId === null &&
            state.messages.length === 0 &&
            !dom.composerInput.value && !state.attachedFiles.length &&
            !isCurrentViewStarting()
          ) {
            state.activeSessionId = sessionId;
          }
        }

        if (isRunVisible(run)) {
          updateRunControls();
          renderApproval();
          scheduleLiveRender();
        }
        renderSessions();
        refreshSessions();
        break;
      }
      case "escalated_to_window": {
        if (!ev.run_id) return;
        const existing = state.runsById.get(ev.run_id);
        const run = existing || createLiveRunState(ev.run_id, ev.session_id || null, null);
        if (ev.session_id) run.sessionId = ev.session_id;
        state.runsById.set(ev.run_id, run);
        if (ev.session_id && ev.session_id !== state.activeSessionId) switchComposer(ev.session_id);
        cancelPendingLiveRender();
        resetLiveNodes();
        updateRunControls();
        renderApproval();
        renderSessions();
        if (ev.session_id) {
          selectSession(ev.session_id);
        }
        refreshSessions();
        break;
      }
      case "text_delta": {
        const run = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!run) return;
        if (ev.session_id && !run.sessionId) {
          run.sessionId = ev.session_id;
          if (
            state.activeSessionId === null &&
            run.draftToken !== null &&
            run.draftToken === state.draftToken
          ) {
            state.activeSessionId = ev.session_id;
          }
        }
        run.streamingText += ev.delta || "";
        if (isRunVisible(run)) {
          scheduleLiveRender();
        }
        break;
      }
      case "thinking_delta": {
        const run = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!run) return;
        run.streamingThinking += ev.delta || "";
        if (isRunVisible(run)) {
          scheduleLiveRender();
        }
        break;
      }
      case "tool_start": {
        const run = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!run) return;
        if (run.streamingText.trim()) {
          if (run.streamingThinking && !run.streamingThinking.endsWith("\n")) {
            run.streamingThinking += "\n\n";
          }
          run.streamingThinking += run.streamingText.trim();
          run.streamingText = "";
        }
        run.liveTools.push({
          id: ev.tool_call_id,
          tool_call_id: ev.tool_call_id,
          tool_name: ev.tool_name,
          risk_level: ev.risk_level,
          status: "running",
          output_summary: ev.summary || "",
        });
        if (isRunVisible(run)) {
          scheduleLiveRender();
        }
        break;
      }
      case "tool_output_delta": {
        const run = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!run) return;
        const t = run.liveTools.find(
          (x) => x.id === ev.tool_call_id || x.tool_call_id === ev.tool_call_id
        );
        if (t) {
          t.output_summary = (t.output_summary ? t.output_summary + "\n" : "") + (ev.chunk || "");
          if (isRunVisible(run)) {
            scheduleLiveRender();
          }
        }
        break;
      }
      case "approval_required": {
        const prompt = ev.prompt;
        if (!prompt) return;
        const runId = prompt.run_id ? String(prompt.run_id).trim() : "";
        let run = runId ? state.runsById.get(runId) : null;
        if (!run && runId) {
          run = createLiveRunState(runId, prompt.session_id || null, null);
          state.runsById.set(runId, run);
        }
        if (run) {
          if (prompt.session_id && !run.sessionId) {
            run.sessionId = prompt.session_id;
          }
          run.pendingApproval = prompt;
          run.terminalHandoffOpened = false;
        } else {
          standalonePendingApproval = prompt;
          standaloneTerminalHandoffOpened = false;
        }
        if (!run || isRunVisible(run)) {
          renderApproval();
          renderSessions();
        } else if (prompt.session_id) {
          renderSessions();
          selectSession(prompt.session_id);
        } else {
          renderSessions();
        }
        break;
      }
      case "tool_done": {
        const run = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!run || !ev.tool_run) return;
        let idx = -1;
        if (ev.tool_call_id) {
          idx = run.liveTools.findIndex(
            (x) => x.id === ev.tool_call_id || x.tool_call_id === ev.tool_call_id
          );
        }
        if (idx < 0 && ev.tool_run.id) {
          idx = run.liveTools.findIndex((x) => x.id && x.id === ev.tool_run.id);
        }
        if (idx < 0) {
          for (let i = run.liveTools.length - 1; i >= 0; i--) {
            if (
              run.liveTools[i].tool_name === ev.tool_run.tool_name &&
              run.liveTools[i].status === "running"
            ) {
              idx = i;
              break;
            }
          }
        }
        if (idx >= 0) {
          const prev = run.liveTools[idx];
          const merged = Object.assign({}, ev.tool_run);
          if (!merged.output_summary && prev.output_summary) {
            merged.output_summary = prev.output_summary;
          }
          if (ev.tool_call_id || prev.tool_call_id) {
            merged.tool_call_id = ev.tool_call_id || prev.tool_call_id;
          }
          run.liveTools[idx] = merged;
        }
        if (isRunVisible(run)) {
          scheduleLiveRender();
        }
        break;
      }
      case "memory_updated":
        refreshMemory();
        break;
      case "workflow_saved":
        refreshSkills();
        showStatus(tKey("agent.workflow_saved", { name: ev.name || "" }));
        break;
      case "turn_done": {
        const finished = ev.run_id ? state.runsById.get(ev.run_id) : null;
        if (!finished) return;
        const wasVisible = isRunVisible(finished);
        const targetSessionId = ev.session_id || finished.sessionId;
        state.runsById.delete(ev.run_id);
        if (wasVisible || (targetSessionId && targetSessionId === state.activeSessionId)) {
          cancelPendingLiveRender();
          resetLiveNodes();
          updateRunControls();
          renderApproval();
          if (targetSessionId) {
            selectSession(targetSessionId);
          }
        }
        renderSessions();
        refreshSessions();
        break;
      }
      case "error": {
        const runId = ev.run_id ? String(ev.run_id).trim() : "";
        const failed = state.runsById.get(runId);
        if (!failed) {
          const pending = consumePendingStart(requestId);
          if (pending) {
            updateRunControls();
            renderSessions();
            if (!isRunVisible(pending)) {
              if (pending.sessionId && ev.code === "attachment_unavailable") {
                const draft = sessionDrafts.get(pending.sessionId);
                if (!draft?.prompt && !draft?.attachedFiles.length) {
                  sessionDrafts.set(pending.sessionId, {
                    ...draft,
                    prompt: pending.turnRequest.prompt,
                    attachedFiles: pending.turnRequest.attachedFiles,
                    status: ev.message,
                  });
                }
              }
              break;
            }
          } else if (requestId != null || (runId && ev.session_id !== state.activeSessionId)) {
            break;
          }
          const turn = pending?.turnRequest;
          if (turn && ev.code === "attachment_unavailable") {
            const last = state.messages[state.messages.length - 1];
            if (last && last.id < 0 && last.role === "user" && last.content === turn.prompt) {
              state.messages.pop();
              renderTimeline();
            }
            if (!dom.composerInput.value && !state.attachedFiles.length) {
              dom.composerInput.value = turn.prompt;
              attachFiles(turn.attachedFiles);
            }
            showStatus(ev.message);
            break;
          }
          state.lastFailedTurn = turn
            ? { ...turn, sessionId: ev.session_id || turn.sessionId }
            : null;
          showError(ev, { hasRetryTurn: Boolean(turn) });
          break;
        }
        const wasVisible = isRunVisible(failed);
        const targetSessionId = ev.session_id || failed.sessionId;
        const retryTurn = failed.turnRequest
          ? {
              ...failed.turnRequest,
              sessionId: targetSessionId || failed.turnRequest.sessionId,
            }
          : null;
        state.runsById.delete(runId);
        if (wasVisible || (targetSessionId && targetSessionId === state.activeSessionId)) {
          cancelPendingLiveRender();
          resetLiveNodes();
          updateRunControls();
          renderApproval();
          state.lastFailedTurn = retryTurn;
          showError(ev, { hasRetryTurn: Boolean(retryTurn) });
          if (targetSessionId) {
            selectSession(targetSessionId);
          }
        }
        renderSessions();
        refreshSessions();
        break;
      }
      default:
        break;
    }
  }

  function handleHostMessage(msg) {
    if (!msg || !msg.type) return;
    switch (msg.type) {
      case "agent_init_state": {
        state.darkMode = Boolean(msg.dark_mode);
        state.backdropActive = Boolean(msg.backdrop_active);
        document.documentElement.classList.toggle("dark", state.darkMode);
        document.documentElement.classList.toggle("theme-light", !state.darkMode);
        document.documentElement.classList.toggle("backdrop-active", state.backdropActive);
        document.body.classList.toggle("dark", state.darkMode);
        // Ask AI always opens a separate draft. A warm WebView may already
        // contain an unrelated conversation, workspace and pending drop.
        if (msg.workspace_dir !== undefined) {
          state.defaultWorkspaceDir = msg.workspace_dir || "";
        }
        const files = Array.isArray(msg.attached_files) ? msg.attached_files : [];
        const handoff = Boolean(msg.draft_prompt || files.length);
        if (handoff) startNewSession();
        if (
          handoff ||
          (!state.activeSessionId && !state.workspacePicked && msg.workspace_dir !== undefined)
        ) {
          state.workspaceDir = state.defaultWorkspaceDir;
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
          const prevById = new Map(
            (Array.isArray(state.providers) ? state.providers : []).map((p) => [p.id, p])
          );
          for (const next of msg.providers) {
            const prev = next && prevById.get(next.id);
            if (
              prev &&
              (prev.base_url !== next.base_url || Boolean(prev.has_api_key) !== Boolean(next.has_api_key))
            ) {
              delete state.discoveredModelsByProvider[next.id];
              delete state.attemptedModelsByProvider[next.id];
              delete state.loadingModelsByProvider[next.id];
            }
          }
          state.providers = msg.providers;
        }
        state.locale = msg.locale || state.locale;
        state.selectedProviderId = msg.selected_provider_id || null;
        state.selectedModelOverride = msg.selected_model_override || null;
        renderProviderSelect();
        const activeProv = currentActiveProvider();
        if (activeProv) {
          requestProviderModels(activeProv.id, { force: false, manual: false });
        }
        if (msg.locale && window.LumenI18n && window.LumenI18n.setLocale) {
          const resolved = window.LumenI18n.resolveLocale
            ? window.LumenI18n.resolveLocale(msg.locale)
            : msg.locale;
          if (lastAppliedLocale !== resolved) {
            lastAppliedLocale = resolved;
            document.documentElement.lang = resolved;
            window.LumenI18n.setLocale(msg.locale, () => {
              window.LumenI18n.applyToDocument(document);
              renderProviderSelect();
              renderSessions();
              renderSkills();
              renderTimeline();
            });
          } else {
            renderTimeline();
          }
        } else {
          renderTimeline();
        }
        refreshSessions();
        refreshMemory();
        refreshSkills();
        if (files.length) attachFiles(files);
        if (!handoff && msg.select_session_id) selectSession(msg.select_session_id);
        if (msg.draft_prompt) {
          dom.composerInput.value = msg.draft_prompt;
          dom.composerInput.focus();
          if (typeof dom.composerInput.setSelectionRange === "function") {
            const len = dom.composerInput.value.length;
            dom.composerInput.setSelectionRange(len, len);
          }
        }
        break;
      }
      case "agent_search_files_result": {
        if (msg.request_id !== state.mentionRequestId) break;
        const active = extractActiveMention(
          dom.composerInput.value,
          dom.composerInput.selectionStart
        );
        if (!active || active.query !== msg.query) {
          dismissMentionPopover();
          break;
        }
        state.mentionQuery = msg.query;
        state.mentionSuggestions = Array.isArray(msg.hits) ? msg.hits.slice(0, 6) : [];
        state.mentionSelectedIndex = 0;
        renderMentionPopover();
        break;
      }
      case "agent_dropped_files": {
        if (msg.draft_id !== composerId) break;
        const accepted = Array.isArray(msg.accepted) ? msg.accepted : [];
        const rejected = Array.isArray(msg.rejected) ? msg.rejected : [];
        const before = state.attachedFiles.length;
        if (!attachFiles(accepted)) break;
        const added = state.attachedFiles.length - before;
        if (!accepted.length && !rejected.length) {
          showStatus(tKey("agent.drop_unavailable"));
        } else if (rejected.length) {
          const hasCloud = rejected.some((r) => r && r.reason === "cloud_placeholder");
          let notice = "";
          if (added > 0) {
            notice = tKey("agent.drop_mixed_rejected", {
              accepted: String(added),
              rejected: String(rejected.length),
            });
          } else if (hasCloud) {
            notice = tKey("agent.drop_cloud_rejected", {
              count: String(rejected.length),
            });
          } else {
            notice = tKey("agent.drop_invalid_rejected", {
              count: String(rejected.length),
            });
          }
          showStatus(notice);
        } else {
          showStatus("");
        }
        break;
      }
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
          handleAgentEvent(JSON.parse(msg.event_json), msg.request_id);
        } catch (_) {}
        break;
      case "picked_folder":
        if (msg.target === "agent_workspace" && msg.path) {
          state.workspaceDir = msg.path;
          state.workspacePicked = true;
          updateWorkspaceLabel();
        }
        break;
      case "provider_models_result": {
        const pid = String(msg.provider_id || "").trim();
        if (!pid) break;
        state.loadingModelsByProvider[pid] = false;
        const wasManual = Boolean(state.manualRefreshProviders[pid]);
        state.manualRefreshProviders[pid] = false;
        if (msg.error) {
          renderModelSelect();
          if (wasManual) {
            showStatus(String(msg.error));
          }
          break;
        }
        const models = Array.isArray(msg.models)
          ? msg.models.map((m) => String(m || "").trim()).filter(Boolean)
          : [];
        state.discoveredModelsByProvider[pid] = models;
        const cur = currentActiveProvider();
        if (
          cur &&
          cur.id === pid &&
          !state.selectedModelOverride &&
          !(cur.model && String(cur.model).trim()) &&
          models.length > 0
        ) {
          state.selectedModelOverride = models[0];
          postToHost({
            type: "agent_select_model",
            provider_id: pid,
            model_override: models[0],
          });
        }
        renderModelSelect();
        if (wasManual) {
          showStatus(
            tKeyFallback(
              "agent.models_count",
              { count: String(models.length) },
              "{count} 个可用模型",
              "{count} models available"
            )
          );
        }
        break;
      }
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
  function startNewSession(remember = true) {
    selectSessionSeq++;
    switchComposer(null, remember);
    state.draftToken++;
    state.messages = [];
    state.toolRuns = [];
    cancelPendingLiveRender();
    resetLiveNodes();
    renderSessions();
    renderTimeline();
    updateRunControls();
    renderApproval();
  }
  dom.btnNewSession.addEventListener("click", () => startNewSession());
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
      renderProviderSelect();
      postToHost({
        type: "agent_select_model",
        provider_id: state.selectedProviderId,
        model_override: null,
      });
      if (state.selectedProviderId) {
        requestProviderModels(state.selectedProviderId, { force: false, manual: false });
      }
    });
  }
  if (dom.modelSelect) {
    dom.modelSelect.addEventListener("change", () => {
      const cur = currentActiveProvider();
      const pid = cur ? cur.id : state.selectedProviderId;
      const chosen = (dom.modelSelect.value && String(dom.modelSelect.value).trim()) || null;
      state.selectedModelOverride = chosen;
      renderModelSelect();
      postToHost({
        type: "agent_select_model",
        provider_id: pid || null,
        model_override: state.selectedModelOverride,
      });
    });
  }
  if (dom.btnRefreshModels) {
    dom.btnRefreshModels.addEventListener("click", () => {
      const cur = currentActiveProvider();
      if (cur) {
        requestProviderModels(cur.id, { force: true, manual: true });
      }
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
  if (dom.btnErrorRetry) {
    dom.btnErrorRetry.addEventListener("click", () => retryLastFailedTurn());
  }
  if (dom.btnErrorDetails && dom.errorDetailsPanel) {
    dom.btnErrorDetails.addEventListener("click", () => {
      const nextExpanded = Boolean(dom.errorDetailsPanel.hidden);
      dom.errorDetailsPanel.hidden = !nextExpanded;
      dom.btnErrorDetails.setAttribute("aria-expanded", nextExpanded ? "true" : "false");
    });
  }
  if (dom.btnErrorDismiss) {
    dom.btnErrorDismiss.addEventListener("click", () => showError(""));
  }
  if (dom.btnErrorCopy && dom.errorDetailsText) {
    dom.btnErrorCopy.addEventListener("click", () => {
      const detail = dom.errorDetailsText.textContent || "";
      if (!detail) return;
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        navigator.clipboard.writeText(detail).catch(() => {});
      }
      dom.btnErrorCopy.textContent = tKey("agent.copied");
      setTimeout(() => {
        dom.btnErrorCopy.textContent = tKey("agent.error_copy_details");
      }, 1800);
    });
  }
  dom.btnSend.addEventListener("click", () => sendPrompt());
  dom.btnStop.addEventListener("click", () => {
    const visibleRun = getVisibleRun();
    if (visibleRun) {
      postToHost({ type: "agent_cancel", run_id: visibleRun.runId });
    }
  });
  watchComposition(dom.composerInput);
  dom.composerInput.addEventListener("input", (e) => {
    if (!isImeComposingEvent(e)) scheduleMentionLookup();
  });
  dom.composerInput.addEventListener("keydown", (e) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === "Enter" && e.repeat && !e.shiftKey) {
      e.preventDefault();
      return;
    }
    if (dom.mentionPopover && !dom.mentionPopover.hidden && state.mentionSuggestions.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        state.mentionSelectedIndex =
          (state.mentionSelectedIndex + 1) % state.mentionSuggestions.length;
        renderMentionPopover();
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        state.mentionSelectedIndex =
          (state.mentionSelectedIndex - 1 + state.mentionSuggestions.length) %
          state.mentionSuggestions.length;
        renderMentionPopover();
        return;
      }
      if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
        e.preventDefault();
        const picked =
          state.mentionSuggestions[state.mentionSelectedIndex] || state.mentionSuggestions[0];
        applyMentionSelection(picked);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        dismissMentionPopover();
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      sendPrompt();
    }
  });

  if (dom.btnDismissMention) {
    dom.btnDismissMention.addEventListener("click", () => {
      dismissMentionPopover();
      dom.composerInput.focus();
    });
  }
  if (dom.timeline) {
    dom.timeline.addEventListener("scroll", () => {
      updateJumpToBottomButton();
    });
  }
  if (dom.btnJumpBottom) {
    dom.btnJumpBottom.addEventListener("click", () => {
      jumpToTimelineBottom();
    });
  }

  document.body.addEventListener("dragenter", (e) => {
    if (!hasFileTransfer(e)) return;
    e.preventDefault();
    state.dragDepth++;
    setDropTargetActive(true);
  });
  document.body.addEventListener("dragover", (e) => {
    if (!hasFileTransfer(e)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
    setDropTargetActive(true);
  });
  document.body.addEventListener("dragleave", (e) => {
    if (!hasFileTransfer(e)) return;
    state.dragDepth = Math.max(0, state.dragDepth - 1);
    if (state.dragDepth === 0) {
      setDropTargetActive(false);
    }
  });
  document.body.addEventListener("drop", (e) => {
    state.dragDepth = 0;
    setDropTargetActive(false);
    if (!hasFileTransfer(e)) return;
    e.preventDefault();
    handleDroppedFilesEvent(e);
  });

  dom.btnAllow.addEventListener("click", () => submitApprovalDecision("allow_once"));
  if (dom.btnAllowSession) {
    dom.btnAllowSession.addEventListener("click", () => submitApprovalDecision("allow_session"));
  }
  dom.btnDeny.addEventListener("click", () => submitApprovalDecision("deny"));
  dom.btnOpenTerminal.addEventListener("click", () => {
    const visibleRun = getVisibleRun();
    const p = (visibleRun && visibleRun.pendingApproval) || standalonePendingApproval;
    if (!p) return;
    if (p.run_id && state.runsById.has(p.run_id)) {
      state.runsById.get(p.run_id).terminalHandoffOpened = true;
    } else if (visibleRun) {
      visibleRun.terminalHandoffOpened = true;
    } else {
      standaloneTerminalHandoffOpened = true;
    }
    renderApproval();
    postToHost({
      type: "agent_open_terminal",
      command: p.command_preview || "",
      cwd: p.cwd || null,
    });
  });
  dom.btnRanTerminal.addEventListener("click", () => submitApprovalDecision("ran_in_terminal"));

  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", (event) => handleHostMessage(event.data));
  }
  if (window.__LUMEN_TEST__) {
    window.__LUMEN_TEST__.agent = {
      splitClosedMarkdownPrefix,
      createStreamingMarkdownCache,
      patchStreamingMarkdown,
      handleHostMessage,
      handleAgentEvent,
      selectSession,
      sendPrompt,
      getVisibleRun,
      getRunForSession,
      extractActiveMention,
      attachFiles,
      removeAttachedFile,
      clearAttachedFiles,
      updateJumpToBottomButton,
      jumpToTimelineBottom,
      startSessionRename,
      commitSessionRename,
      cancelSessionRename,
      applyMentionSelection,
      dismissMentionPopover,
      renderProviderSelect,
      renderModelSelect,
      requestProviderModels,
      runsById: state.runsById,
      state,
      dom,
    };
  }
  postToHost({ type: "agent_window_ready" });
})();
