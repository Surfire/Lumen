//! Cross-platform stable serde contracts for the embedded Rust Pi-style agent.
//!
//! Shared identically across macOS (C FFI JSON), Windows (direct Rust / WebView2 JSON),
//! and CLI/integration tests.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RagCitation {
    pub index: usize,
    pub path: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_page: Option<u32>,
    pub excerpt: String,
    pub matched_by: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderApiFormat {
    #[default]
    #[serde(rename = "openai_chat", alias = "open_ai_chat")]
    OpenAiChat,
    #[serde(rename = "anthropic_messages")]
    AnthropicMessages,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProviderConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub base_url: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_format: ProviderApiFormat,
    /// Opt-in flag permitting plaintext `http://` endpoints on private LANs
    /// (RFC 1918 IPv4, IPv6 ULA `fc00::/7`, or `.local` mDNS resolving strictly to local/LAN IPs).
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_lan_http: bool,
}

impl AgentProviderConfig {
    pub const fn local_http_policy(&self) -> lumen_net::LocalHttpPolicy {
        lumen_net::LocalHttpPolicy::from_allow_lan(self.allow_lan_http)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunMode {
    /// Invoked from the floating launcher (`ai <prompt>` / `qa <prompt>`).
    /// Runs L0 read-only tools in-place without cluttering `agent.db`;
    /// automatically promotes and escalates to the AI window if an L1/L2 tool is requested.
    #[default]
    LauncherQuick,
    /// Invoked inside the dedicated persistent AI window.
    WorkspaceAgent,
    /// Invoked from headless CLI (`lumen agent run --mode readonly`).
    /// Hard-disables MCP tools, hard-allowlists only built-in read-only tools
    /// (rejecting `run_shell` and all L1/L2 tools), and never writes to `agent.db`.
    HeadlessReadonly,
    /// Invoked from headless CLI (`lumen agent run --mode approve`).
    /// Enforces `ApprovalPolicy::Ask` on every L1/L2/shell/MCP tool and runs
    /// transiently by default unless `session_id` is explicitly provided.
    HeadlessApprove,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSearchConfig {
    pub enabled: bool,
    pub provider: String, // "deepseek" | "tavily" | "exa" | "searxng" | ""
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub allow_lan_http: bool,
    pub allow_web_fetch: bool,
}

impl WebSearchConfig {
    pub fn search_enabled(&self) -> bool {
        self.enabled && !self.provider.trim().is_empty()
    }

    pub fn fetch_enabled(&self) -> bool {
        self.enabled || self.allow_web_fetch
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextAttachment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rag_citations: Vec<RagCitation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grounded_context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_skill: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Always require explicit human approval for every L1/L2 tool.
    Ask,
    /// Auto-approve L0 read-only tools, safe read-only shell inspections (`git log/status/diff`, `ls`, `rg`, etc.),
    /// and L1 workspace edits/memory writes (with automatic pre-edit backup). Still asks before mutating shell commands
    /// and always uses Terminal Handoff for `sudo`/UAC.
    #[default]
    AutoSafe,
    /// Auto-approve all non-elevated L0/L1/L2 tools while still enforcing hard security guardrails
    /// (credentials/system dirs/cloud placeholders) and Terminal Handoff for `sudo`/UAC.
    AutoAll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    /// Leave thinking/reasoning effort to the model/server default.
    #[default]
    Auto,
    /// Disable extended thinking / reasoning where supported.
    Off,
    /// Lightweight reasoning budget.
    Low,
    /// Balanced reasoning budget.
    Medium,
    /// Deep reasoning budget.
    High,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RunRequest {
    #[serde(default)]
    pub session_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub mode: AgentRunMode,
    #[serde(default)]
    pub approval_policy: ApprovalPolicy,
    #[serde(default)]
    pub thinking_level: ThinkingLevel,
    #[serde(default)]
    pub workspace_dir: Option<PathBuf>,
    pub provider: AgentProviderConfig,
    #[serde(default)]
    pub context: ContextAttachment,
    #[serde(default)]
    pub max_steps: Option<usize>,
    /// Optional language hint (e.g. "zh-Hans", "en") for UI-facing summaries.
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<WebSearchConfig>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    L0,
    L1,
    L2,
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionKind {
    AllowOnce,
    /// Allow this call and auto-approve subsequent non-elevated calls in the current run.
    AllowSession,
    Deny,
    /// User executed the reviewed command visibly in their own terminal (e.g. `sudo` / UAC)
    /// and wants the agent to verify the result and continue.
    RanInTerminal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalSubmission {
    pub run_id: String,
    pub approval_id: String,
    pub decision: ApprovalDecisionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalPrompt {
    pub approval_id: String,
    pub run_id: String,
    pub session_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub risk_level: RiskLevel,
    pub title: String,
    pub summary: String,
    pub args_json: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub requires_terminal_handoff: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallSpec {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub cache_read_input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub cache_creation_input_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThinkingBlock {
    Thinking {
        thinking: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub media_type: String,
    pub base64_data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransientTurnSnapshot {
    pub prompt: String,
    pub answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<RagCitation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_runs: Vec<StoredToolRun>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    RunStarted {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        mode: AgentRunMode,
    },
    /// Emitted when a `LauncherQuick` run invokes an L1/L2 tool and has been
    /// atomically persisted to `agent.db` so the host opens the persistent AI window.
    EscalatedToWindow {
        run_id: String,
        session_id: String,
        tool_name: String,
        risk_level: RiskLevel,
    },
    TextDelta {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        delta: String,
    },
    ThinkingDelta {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        delta: String,
    },
    Citations {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        citations: Vec<RagCitation>,
    },
    ToolStart {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        tool_call_id: String,
        tool_name: String,
        risk_level: RiskLevel,
        summary: String,
    },
    ApprovalRequired {
        prompt: ApprovalPrompt,
    },
    ToolOutputDelta {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        tool_call_id: String,
        chunk: String,
    },
    ToolDone {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        tool_run: StoredToolRun,
    },
    MemoryUpdated {
        run_id: String,
        bytes: usize,
    },
    WorkflowSaved {
        run_id: String,
        kind: String,
        name: String,
        path: String,
    },
    TurnDone {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        answer: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        citations: Vec<RagCitation>,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
        #[serde(skip_serializing_if = "Option::is_none")]
        transient: Option<TransientTurnSnapshot>,
        cancelled: bool,
    },
    Error {
        run_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        code: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retryable: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggested_action: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        technical_detail: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub pinned: bool,
    pub archived: bool,
    pub message_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: i64,
    pub session_id: String,
    pub seq: i64,
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls_json: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_json: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_json: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToolRun {
    pub id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    pub tool_name: String,
    pub risk_level: String,
    pub args_json: String,
    pub approval_state: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub output_summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    pub duration_ms: u64,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDetail {
    pub session: SessionSummary,
    pub messages: Vec<StoredMessage>,
    pub tool_runs: Vec<StoredToolRun>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    pub slug: String,
    pub title: String,
    pub description: String,
    pub path: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDocument {
    pub path: String,
    pub content: String,
    pub bytes: usize,
    pub max_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreBackupResult {
    pub target_path: String,
    pub backup_path: String,
    pub restored: bool,
}
