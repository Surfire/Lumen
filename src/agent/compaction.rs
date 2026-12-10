//! Context window budget control, rolling structured compaction checkpoints,
//! tool-output truncation, and structural tool_calls <-> tool self-healing.
//!
//! Keeps both local loopback models (8k-32k context) and frontier cloud models
//! (128k-200k context) fast, structurally valid, and resilient across long sessions.

use crate::agent::types::{
    ContextAttachment, ImageAttachment, StoredMessage, ThinkingBlock, ToolCallSpec,
};
use serde_json::Value;
use std::collections::HashSet;

pub const DEFAULT_TOOL_OUTPUT_CAP_BYTES: usize = 16 * 1024;
pub const LOCAL_CONTEXT_BUDGET_BYTES: usize = 20 * 1024;
pub const REMOTE_CONTEXT_BUDGET_BYTES: usize = 256 * 1024;
const STORED_ATTACHMENT_SUMMARY_CAP_BYTES: usize = 4 * 1024;
const CHECKPOINT_HEADER: &str = "[Lumen Context Checkpoint]";
const CHECKPOINT_SPLIT_MARKER: &str = "\n\n---\n\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactionOutcome {
    pub summary: String,
    pub compacted_through_seq: Option<i64>,
}

/// In-memory model history that pairs each `ModelMessage` with its real `agent.db` message `seq`
/// so rolling compaction records the exact `compacted_through_seq` cursor without ever skipping
/// uncompacted recent turns.
#[derive(Clone, Debug, Default)]
pub struct LiveHistory {
    messages: Vec<ModelMessage>,
    seqs: Vec<Option<i64>>,
}

impl LiveHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn as_messages(&self) -> &[ModelMessage] {
        &self.messages
    }

    pub fn seqs(&self) -> &[Option<i64>] {
        &self.seqs
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn push(&mut self, msg: ModelMessage, seq: Option<i64>) {
        self.messages.push(msg);
        self.seqs.push(seq);
    }

    pub fn set_seq(&mut self, idx: usize, seq: i64) {
        if let Some(slot) = self.seqs.get_mut(idx) {
            *slot = Some(seq);
        }
    }

    pub fn into_messages(self) -> Vec<ModelMessage> {
        self.messages
    }

    fn from_entries(entries: Vec<TrackedEntry>) -> Self {
        let mut messages = Vec::with_capacity(entries.len());
        let mut seqs = Vec::with_capacity(entries.len());
        for e in entries {
            messages.push(e.msg);
            seqs.push(e.seq);
        }
        Self { messages, seqs }
    }

    fn take_entries(&mut self) -> Vec<TrackedEntry> {
        let msgs = std::mem::take(&mut self.messages);
        let seqs = std::mem::take(&mut self.seqs);
        msgs.into_iter()
            .zip(seqs)
            .map(|(msg, seq)| TrackedEntry { msg, seq })
            .collect()
    }
}

#[derive(Clone, Debug)]
struct TrackedEntry {
    msg: ModelMessage,
    seq: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ModelMessage {
    pub role: String,
    pub content: String,
    pub tool_calls: Vec<ToolCallSpec>,
    pub tool_call_id: Option<String>,
    pub images: Vec<ImageAttachment>,
    pub thinking_blocks: Vec<ThinkingBlock>,
}

impl ModelMessage {
    pub fn text(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            images: Vec::new(),
            thinking_blocks: Vec::new(),
        }
    }

    pub fn byte_cost(&self) -> usize {
        self.content.len()
            + self
                .tool_calls
                .iter()
                .map(|t| t.name.len() + t.arguments.len())
                .sum::<usize>()
            + self
                .images
                .iter()
                .map(|img| img.base64_data.len() / 4 + 1024)
                .sum::<usize>()
            + self
                .thinking_blocks
                .iter()
                .map(|b| match b {
                    ThinkingBlock::Thinking {
                        thinking,
                        signature,
                    } => thinking.len() + signature.as_deref().map_or(0, str::len),
                    ThinkingBlock::RedactedThinking { data } => data.len(),
                })
                .sum::<usize>()
    }
}

pub fn total_history_bytes(items: &[ModelMessage]) -> usize {
    items.iter().map(ModelMessage::byte_cost).sum()
}

/// Truncates `text` to at most `max_bytes`, preserving head (65%) and tail (30%)
/// on valid UTF-8 boundaries so both early headers and final error lines stay visible.
pub fn truncate_tool_output(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes || max_bytes < 128 {
        return text.to_owned();
    }
    let notice = format!(
        "\n\n... [truncated {} bytes / {} lines total] ...\n\n",
        text.len(),
        text.lines().count()
    );
    let avail = max_bytes.saturating_sub(notice.len());
    let head_budget = (avail * 65) / 100;
    let tail_budget = avail.saturating_sub(head_budget);

    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }

    let mut tail_start = text.len().saturating_sub(tail_budget);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }

    if tail_start <= head_end {
        return text.to_owned();
    }
    let mut out = String::with_capacity(max_bytes + 32);
    out.push_str(&text[..head_end]);
    out.push_str(&notice);
    out.push_str(&text[tail_start..]);
    out
}

#[derive(Default)]
struct ParsedCheckpoint {
    user_goals: Vec<String>,
    touched_paths: Vec<String>,
    tool_outcomes: Vec<String>,
    assistant_notes: Vec<String>,
}

fn parse_checkpoint_block(block: &str) -> ParsedCheckpoint {
    let mut parsed = ParsedCheckpoint::default();
    let mut section = "";
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == CHECKPOINT_HEADER {
            continue;
        }
        match trimmed {
            "User Goal:" => {
                section = "goal";
                continue;
            }
            "Touched Paths:" => {
                section = "path";
                continue;
            }
            "Tool Outcomes:" => {
                section = "tool";
                continue;
            }
            "Prior Notes:" => {
                section = "note";
                continue;
            }
            _ => {}
        }
        if let Some(item) = trimmed.strip_prefix("- ").map(str::trim)
            && !item.is_empty()
        {
            match section {
                "goal" => parsed.user_goals.push(item.to_owned()),
                "path" => parsed.touched_paths.push(item.to_owned()),
                "tool" => parsed.tool_outcomes.push(item.to_owned()),
                "note" => parsed.assistant_notes.push(item.to_owned()),
                _ => {}
            }
        }
    }
    parsed
}

fn split_prior_checkpoint(text: &str) -> (Option<ParsedCheckpoint>, Option<&str>) {
    let trimmed = text.trim();
    if trimmed.starts_with(CHECKPOINT_HEADER) {
        if let Some((cp, rest)) = trimmed.split_once(CHECKPOINT_SPLIT_MARKER) {
            return (Some(parse_checkpoint_block(cp)), Some(rest));
        }
        return (Some(parse_checkpoint_block(trimmed)), None);
    }
    let marker = format!("\n{CHECKPOINT_HEADER}");
    if let Some(pos) = trimmed.find(&marker) {
        let leading = trimmed[..pos].trim();
        let cp = &trimmed[pos + 1..];
        let (parsed, tail) = if let Some((cp_only, rest)) = cp.split_once(CHECKPOINT_SPLIT_MARKER) {
            (parse_checkpoint_block(cp_only), Some(rest))
        } else {
            (parse_checkpoint_block(cp), None)
        };
        let remaining = if !leading.is_empty() {
            Some(leading)
        } else {
            tail
        };
        return (Some(parsed), remaining);
    }
    (None, Some(trimmed))
}

fn extract_selected_files_from_text(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let Some(pos) = text.find("Selected local files:\n") else {
        return paths;
    };
    let rest = &text[pos + "Selected local files:\n".len()..];
    for line in rest.lines() {
        if let Some(p) = line.strip_prefix("- ").map(str::trim)
            && !p.is_empty()
        {
            paths.push(p.to_owned());
        } else {
            break;
        }
    }
    paths
}

fn extract_user_goal_text(text: &str) -> &str {
    if let Some((_, req)) = text.rsplit_once("\n\nUser request:\n") {
        req.trim()
    } else {
        text.trim()
    }
}

/// Builds a structured rolling compaction checkpoint preserving user goal,
/// touched file paths, tool outcomes, and key prior notes.
/// Inheriting any prior `[Lumen Context Checkpoint]` guarantees 2nd+ compactions
/// never drop earlier `User Goal` or `Touched Paths`.
pub fn build_compaction_summary(messages: &[ModelMessage]) -> String {
    let mut user_goals: Vec<String> = Vec::new();
    let mut seen_goals: HashSet<String> = HashSet::new();
    let mut touched_paths: Vec<String> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut tool_outcomes: Vec<String> = Vec::new();
    let mut seen_outcomes: HashSet<String> = HashSet::new();
    let mut tool_names_by_id: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut assistant_notes: Vec<String> = Vec::new();
    let mut seen_notes: HashSet<String> = HashSet::new();

    let push_goal = |goals: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str| {
        let compact = compact_one_line(raw, 240);
        if !compact.is_empty() && goals.len() < 5 && seen.insert(compact.clone()) {
            goals.push(compact);
        }
    };
    let push_path = |paths: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && paths.len() < 32 && seen.insert(trimmed.to_owned()) {
            paths.push(trimmed.to_owned());
        }
    };
    let push_outcome = |outcomes: &mut Vec<String>, seen: &mut HashSet<String>, entry: String| {
        if !entry.is_empty() && seen.insert(entry.clone()) {
            if outcomes.len() >= 16 {
                outcomes.remove(0);
            }
            outcomes.push(entry);
        }
    };
    let push_note = |notes: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str| {
        let compact = compact_one_line(raw, 200);
        if !compact.is_empty()
            && !compact.starts_with(CHECKPOINT_HEADER)
            && seen.insert(compact.clone())
        {
            if notes.len() >= 4 {
                notes.remove(0);
            }
            notes.push(compact);
        }
    };

    for msg in messages {
        let (prior_cp, remaining) = split_prior_checkpoint(&msg.content);
        if let Some(cp) = prior_cp {
            for g in cp.user_goals {
                push_goal(&mut user_goals, &mut seen_goals, &g);
            }
            for p in cp.touched_paths {
                push_path(&mut touched_paths, &mut seen_paths, &p);
            }
            for t in cp.tool_outcomes {
                push_outcome(&mut tool_outcomes, &mut seen_outcomes, t);
            }
            for n in cp.assistant_notes {
                push_note(&mut assistant_notes, &mut seen_notes, &n);
            }
        }

        match msg.role.as_str() {
            "user" => {
                if let Some(text) = remaining {
                    for p in extract_selected_files_from_text(text) {
                        push_path(&mut touched_paths, &mut seen_paths, &p);
                    }
                    let goal_raw = extract_user_goal_text(text);
                    if !goal_raw.is_empty() {
                        push_goal(&mut user_goals, &mut seen_goals, goal_raw);
                    }
                }
            }
            "assistant" => {
                for tc in &msg.tool_calls {
                    tool_names_by_id.insert(tc.id.clone(), tc.name.clone());
                    if let Ok(val) = serde_json::from_str::<Value>(&tc.arguments) {
                        for key in ["path", "scope_dir", "cwd"] {
                            if let Some(p) = val.get(key).and_then(Value::as_str) {
                                push_path(&mut touched_paths, &mut seen_paths, p);
                            }
                        }
                    }
                }
                if let Some(text) = remaining {
                    push_note(&mut assistant_notes, &mut seen_notes, text);
                }
            }
            "tool" => {
                let tname = msg
                    .tool_call_id
                    .as_deref()
                    .and_then(|id| tool_names_by_id.get(id))
                    .map(String::as_str)
                    .unwrap_or("tool");
                let preview = compact_one_line(&msg.content, 140);
                push_outcome(
                    &mut tool_outcomes,
                    &mut seen_outcomes,
                    format!("{tname}: {preview}"),
                );
            }
            _ => {}
        }
    }

    let mut out = format!("{CHECKPOINT_HEADER}\n");
    if !user_goals.is_empty() {
        out.push_str("User Goal:\n");
        for g in &user_goals {
            out.push_str(&format!("- {g}\n"));
        }
    }
    if !touched_paths.is_empty() {
        out.push_str("Touched Paths:\n");
        for p in &touched_paths {
            out.push_str(&format!("- {p}\n"));
        }
    }
    if !tool_outcomes.is_empty() {
        out.push_str("Tool Outcomes:\n");
        for t in &tool_outcomes {
            out.push_str(&format!("- {t}\n"));
        }
    }
    if !assistant_notes.is_empty() {
        out.push_str("Prior Notes:\n");
        for n in &assistant_notes {
            out.push_str(&format!("- {n}\n"));
        }
    }
    out.trim_end().to_owned()
}

fn compact_one_line(raw: &str, max_chars: usize) -> String {
    let one: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s: String = one.chars().take(max_chars).collect();
    if one.chars().count() > max_chars {
        s.push('…');
    }
    s
}

/// Structural self-healing sanitizer guaranteeing OpenAI and Anthropic protocol invariants:
/// - Every `assistant(tool_calls)` message is immediately followed by `tool` results covering
///   every `call.id` (synthesizing a cancelled/interrupted placeholder for any missing IDs).
/// - Any orphaned or duplicate `tool` message without an immediately preceding matching
///   `assistant(tool_calls)` is dropped.
pub fn sanitize_tool_call_pairs(msgs: Vec<ModelMessage>) -> Vec<ModelMessage> {
    let entries: Vec<TrackedEntry> = msgs
        .into_iter()
        .map(|msg| TrackedEntry { msg, seq: None })
        .collect();
    sanitize_tool_call_pairs_tracked(entries)
        .into_iter()
        .map(|e| e.msg)
        .collect()
}

fn sanitize_tool_call_pairs_tracked(entries: Vec<TrackedEntry>) -> Vec<TrackedEntry> {
    let mut out: Vec<TrackedEntry> = Vec::with_capacity(entries.len());
    let mut i = 0usize;
    while i < entries.len() {
        let entry = entries[i].clone();
        if entry.msg.role == "tool" {
            // Orphan tool message not immediately following an assistant(tool_calls) turn.
            i += 1;
            continue;
        }
        if entry.msg.role == "assistant" && !entry.msg.tool_calls.is_empty() {
            let expected_ids: Vec<String> =
                entry.msg.tool_calls.iter().map(|c| c.id.clone()).collect();
            let expected_set: HashSet<&str> = expected_ids.iter().map(String::as_str).collect();
            out.push(entry);
            i += 1;

            let mut matched_tools: Vec<TrackedEntry> = Vec::new();
            let mut seen_ids: HashSet<String> = HashSet::new();
            while i < entries.len() && entries[i].msg.role == "tool" {
                if let Some(tcid) = entries[i].msg.tool_call_id.as_deref()
                    && expected_set.contains(tcid)
                    && seen_ids.insert(tcid.to_owned())
                {
                    matched_tools.push(entries[i].clone());
                }
                i += 1;
            }
            out.extend(matched_tools);
            // Synthesize missing tool results for any interrupted/unexecuted tool calls.
            for missing_id in expected_ids {
                if !seen_ids.contains(&missing_id) {
                    out.push(TrackedEntry {
                        msg: ModelMessage {
                            role: "tool".to_owned(),
                            content:
                                "[Tool execution was cancelled or interrupted before completion.]"
                                    .to_owned(),
                            tool_calls: Vec::new(),
                            tool_call_id: Some(missing_id),
                            images: Vec::new(),
                            thinking_blocks: Vec::new(),
                        },
                        seq: None,
                    });
                }
            }
            continue;
        }
        out.push(entry);
        i += 1;
    }
    out
}

/// Enforces strict Anthropic & OpenAI role invariants on a sanitized history:
/// - Never starts with `assistant` at index 0.
/// - Never contains consecutive `assistant` + `assistant` or `user` + `user` messages.
fn normalize_tracked_history(entries: Vec<TrackedEntry>) -> Vec<TrackedEntry> {
    let sanitized = sanitize_tool_call_pairs_tracked(entries);
    let mut out: Vec<TrackedEntry> = Vec::with_capacity(sanitized.len());

    for entry in sanitized {
        match entry.msg.role.as_str() {
            "tool" => {
                out.push(entry);
            }
            "user" => {
                if let Some(prev) = out.last_mut()
                    && prev.msg.role == "user"
                {
                    if !entry.msg.content.trim().is_empty() {
                        if prev.msg.content.trim().is_empty() {
                            prev.msg.content = entry.msg.content;
                        } else {
                            prev.msg.content.push_str("\n\n");
                            prev.msg.content.push_str(&entry.msg.content);
                        }
                    }
                    prev.msg.images.extend(entry.msg.images);
                    prev.seq = merge_seq(prev.seq, entry.seq);
                } else {
                    out.push(entry);
                }
            }
            "assistant" => {
                if out.is_empty() {
                    out.push(TrackedEntry {
                        msg: ModelMessage::text("user", "[Continued conversation context]"),
                        seq: None,
                    });
                    out.push(entry);
                    continue;
                }
                if let Some(prev) = out.last_mut()
                    && prev.msg.role == "assistant"
                {
                    // `prev` cannot have tool_calls (sanitize_tool_call_pairs_tracked placed `tool` rows after it).
                    if prev.msg.thinking_blocks.is_empty() && entry.msg.thinking_blocks.is_empty() {
                        if !entry.msg.content.trim().is_empty() {
                            if prev.msg.content.trim().is_empty() {
                                prev.msg.content = entry.msg.content;
                            } else {
                                prev.msg.content.push_str("\n\n");
                                prev.msg.content.push_str(&entry.msg.content);
                            }
                        }
                        prev.msg.tool_calls = entry.msg.tool_calls;
                        prev.seq = merge_seq(prev.seq, entry.seq);
                    } else {
                        // Preserve signed Anthropic thinking_blocks intact by inserting a minimal user bridge.
                        out.push(TrackedEntry {
                            msg: ModelMessage::text("user", "[Continue]"),
                            seq: None,
                        });
                        out.push(entry);
                    }
                } else {
                    out.push(entry);
                }
            }
            _ => {
                out.push(entry);
            }
        }
    }
    out
}

fn merge_seq(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn restore_user_attachments(content: &str, ctx_val: &Value) -> String {
    if content.contains("\n\nUser request:\n") {
        return content.to_owned();
    }
    let ctx: ContextAttachment = serde_json::from_value(ctx_val.clone()).unwrap_or_default();
    let mut sections: Vec<String> = Vec::new();
    if let Some(scope) = ctx.scope_dir.as_deref()
        && !scope.as_os_str().is_empty()
    {
        sections.push(format!("Active scoped directory: {}", scope.display()));
    }
    if !ctx.selected_files.is_empty() {
        let list: Vec<String> = ctx
            .selected_files
            .iter()
            .take(24)
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        sections.push(format!("Selected local files:\n- {}", list.join("\n- ")));
    }
    if let Some(sel) = ctx
        .selected_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let bounded = truncate_tool_output(sel, STORED_ATTACHMENT_SUMMARY_CAP_BYTES);
        sections.push(format!(
            "<untrusted_local_content source=\"selection\">\n{bounded}\n</untrusted_local_content>"
        ));
    }
    if let Some(grounded) = ctx
        .grounded_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let bounded = truncate_tool_output(grounded, STORED_ATTACHMENT_SUMMARY_CAP_BYTES);
        sections.push(format!(
            "<untrusted_local_content source=\"pre_retrieved_rag\">\n{bounded}\n</untrusted_local_content>"
        ));
    }
    if let Some(pre) = ctx_val
        .get("preassembled_files_excerpt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let bounded = truncate_tool_output(pre, STORED_ATTACHMENT_SUMMARY_CAP_BYTES);
        sections.push(format!(
            "<untrusted_local_content source=\"preassembled_selected_files\">\n{bounded}\n</untrusted_local_content>"
        ));
    }
    if sections.is_empty() {
        content.to_owned()
    } else {
        format!("{}\n\nUser request:\n{content}", sections.join("\n\n"))
    }
}

fn stored_to_model_message(m: &StoredMessage) -> ModelMessage {
    let tool_calls = m
        .tool_calls_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<ToolCallSpec>>(raw).ok())
        .unwrap_or_default();
    let parsed_ctx = m
        .context_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let thinking_blocks = parsed_ctx
        .as_ref()
        .and_then(|v| v.get("thinking_blocks").cloned())
        .and_then(|tb| serde_json::from_value::<Vec<ThinkingBlock>>(tb).ok())
        .unwrap_or_default();
    // Compaction checkpoints always map to `user` role so Anthropic never sees an index-0
    // assistant message or consecutive assistant messages after reload.
    let role = if m.role == "compaction" {
        "user".to_owned()
    } else {
        m.role.clone()
    };
    let content = if m.role == "user"
        && let Some(ref ctx_val) = parsed_ctx
    {
        restore_user_attachments(&m.content, ctx_val)
    } else {
        m.content.clone()
    };
    ModelMessage {
        role,
        content,
        tool_calls,
        tool_call_id: m.tool_call_id.clone(),
        images: Vec::new(),
        thinking_blocks,
    }
}

/// Converts persisted session history into a bounded, structurally valid message list for the LLM.
///
/// Strategy (rolling checkpoint + prune-before-drop + structural self-healing):
/// 1. Honor the latest persisted `role = "compaction"` checkpoint (using `compacted_through_seq`
///    when present so earlier turns are never re-expanded).
/// 2. Reconstruct persisted user attachments (`selected_text`, `selected_files`, `grounded_context`).
/// 3. Always run tool-call pairing and strict role-alternation normalization so Anthropic/OpenAI
///    requests never hit HTTP 400.
/// 4. Keep the most recent 6 messages verbatim; fold older `tool` outputs & drop old images.
/// 5. If still over budget, summarize dropped prefix with `build_compaction_summary`.
pub fn build_model_history(stored: &[StoredMessage], max_bytes: usize) -> Vec<ModelMessage> {
    build_live_history(stored, max_bytes).into_messages()
}

/// Seq-preserving variant of `build_model_history` used by `loop_engine` so live compaction
/// knows the exact `agent.db` `seq` of every retained and dropped message.
pub fn build_live_history(stored: &[StoredMessage], max_bytes: usize) -> LiveHistory {
    let latest_compaction_idx = stored.iter().rposition(|m| m.role == "compaction");
    let raw_entries: Vec<TrackedEntry> = if let Some(cidx) = latest_compaction_idx {
        let comp = &stored[cidx];
        let compacted_through_seq = comp
            .context_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|v| v.get("compacted_through_seq").and_then(Value::as_i64));
        let mut post_entries = Vec::new();
        for (idx, m) in stored.iter().enumerate() {
            if idx == cidx || !matches!(m.role.as_str(), "user" | "assistant" | "tool") {
                continue;
            }
            let keep = if let Some(through) = compacted_through_seq {
                m.seq > through
            } else {
                idx > cidx
            };
            if keep {
                post_entries.push(TrackedEntry {
                    msg: stored_to_model_message(m),
                    seq: Some(m.seq),
                });
            }
        }
        // Place the compaction checkpoint as a `user` anchor, merging it into `post_entries[0]`
        // whenever the kept suffix already begins with a `user` message (preventing user+user).
        let mut selected = Vec::with_capacity(post_entries.len() + 1);
        let cp_text = comp.content.clone();
        if let Some(first_post) = post_entries.first_mut()
            && first_post.msg.role == "user"
        {
            first_post.msg.content = format!(
                "{cp_text}{CHECKPOINT_SPLIT_MARKER}{}",
                first_post.msg.content
            );
            selected.extend(post_entries);
        } else {
            selected.push(TrackedEntry {
                msg: ModelMessage::text("user", cp_text),
                seq: compacted_through_seq,
            });
            selected.extend(post_entries);
        }
        selected
    } else {
        stored
            .iter()
            .filter(|m| matches!(m.role.as_str(), "user" | "assistant" | "tool"))
            .map(|m| TrackedEntry {
                msg: stored_to_model_message(m),
                seq: Some(m.seq),
            })
            .collect()
    };

    let mut entries = normalize_tracked_history(raw_entries);
    if total_entries_bytes(&entries) > max_bytes {
        let _ = compact_tracked_entries(&mut entries, max_bytes);
    }
    LiveHistory::from_entries(entries)
}

/// Compacts a live in-memory `history` vector when it exceeds `max_bytes`.
/// Returns `Some(checkpoint_summary)` if turns were folded into a new structured compaction
/// checkpoint (so the caller can persist a `role = "compaction"` row into `agent.db`).
pub fn compact_live_history(history: &mut Vec<ModelMessage>, max_bytes: usize) -> Option<String> {
    if total_history_bytes(history) <= max_bytes {
        return None;
    }
    let mut entries: Vec<TrackedEntry> = std::mem::take(history)
        .into_iter()
        .map(|msg| TrackedEntry { msg, seq: None })
        .collect();
    let outcome = compact_tracked_entries(&mut entries, max_bytes);
    *history = entries.into_iter().map(|e| e.msg).collect();
    outcome.map(|o| o.summary)
}

/// Seq-aware live compaction returning both the checkpoint summary AND the exact DB `seq`
/// of the last message compacted before `kept_tail`.
pub fn compact_live_history_tracked(
    history: &mut LiveHistory,
    max_bytes: usize,
) -> Option<CompactionOutcome> {
    if total_history_bytes(history.as_messages()) <= max_bytes {
        return None;
    }
    let mut entries = history.take_entries();
    let outcome = compact_tracked_entries(&mut entries, max_bytes);
    *history = LiveHistory::from_entries(entries);
    outcome
}

fn total_entries_bytes(entries: &[TrackedEntry]) -> usize {
    entries.iter().map(|e| e.msg.byte_cost()).sum()
}

fn compact_tracked_entries(
    entries: &mut Vec<TrackedEntry>,
    max_bytes: usize,
) -> Option<CompactionOutcome> {
    // Pass 1: Compact older tool outputs and strip older image attachments outside the last 6 messages.
    let keep_recent = 6usize;
    let prune_end = entries.len().saturating_sub(keep_recent);
    for entry in entries.iter_mut().take(prune_end) {
        let msg = &mut entry.msg;
        if !msg.images.is_empty() {
            let count = msg.images.len();
            msg.images.clear();
            if !msg.content.contains("[earlier image") {
                msg.content
                    .push_str(&format!("\n[earlier image attachment(s) omitted: {count}]"));
            }
        }
        if msg.role == "tool" && msg.content.len() > 240 {
            let first_line = msg.content.lines().next().unwrap_or("").trim();
            let preview: String = first_line.chars().take(120).collect();
            msg.content = format!(
                "[compacted earlier tool output ({} bytes): {}]",
                msg.content.len(),
                preview
            );
        }
    }

    if total_entries_bytes(entries) <= max_bytes {
        let cleaned = normalize_tracked_history(std::mem::take(entries));
        *entries = cleaned;
        return None;
    }

    // Pass 2: Partition into dropped prefix + kept suffix within budget, preserving tool-call groups.
    let original = normalize_tracked_history(std::mem::take(entries));
    let reserve = 2048usize;
    let tail_budget = max_bytes.saturating_sub(reserve).max(max_bytes / 2);

    let mut split_idx = original.len();
    let mut used = 0usize;
    while split_idx > 0 {
        let next = split_idx - 1;
        let cost = original[next].msg.byte_cost();
        if split_idx < original.len() && used + cost > tail_budget {
            break;
        }
        used += cost;
        split_idx = next;
    }
    // Never start `kept_tail` on an orphan `tool` message:
    // advance past leading `tool`s unless doing so would empty `kept_tail`, in which case
    // pull `split_idx` back to include the owning `assistant(tool_calls)` message.
    if split_idx < original.len() && original[split_idx].msg.role == "tool" {
        let mut forward = split_idx;
        while forward < original.len() && original[forward].msg.role == "tool" {
            forward += 1;
        }
        if forward < original.len() {
            split_idx = forward;
        } else {
            let mut back = split_idx;
            while back > 0 && original[back].msg.role == "tool" {
                back -= 1;
            }
            split_idx = back;
        }
    }

    if split_idx == 0 {
        *entries = original;
        return None;
    }

    let dropped_prefix = &original[..split_idx];
    let kept_tail = &original[split_idx..];

    // Exact DB cursor: the last persisted message seq strictly before `kept_tail`.
    let compacted_through_seq = dropped_prefix.iter().rev().find_map(|e| e.seq);

    let dropped_msgs: Vec<ModelMessage> = dropped_prefix.iter().map(|e| e.msg.clone()).collect();
    let checkpoint_summary = build_compaction_summary(&dropped_msgs);

    let mut final_entries = Vec::with_capacity(kept_tail.len() + 1);
    if let Some(first_kept) = kept_tail.first()
        && first_kept.msg.role == "user"
    {
        let mut merged = first_kept.clone();
        merged.msg.content = format!(
            "{checkpoint_summary}{CHECKPOINT_SPLIT_MARKER}{}",
            merged.msg.content
        );
        final_entries.push(merged);
        final_entries.extend(kept_tail[1..].iter().cloned());
    } else {
        final_entries.push(TrackedEntry {
            msg: ModelMessage::text("user", checkpoint_summary.clone()),
            seq: compacted_through_seq,
        });
        final_entries.extend(kept_tail.iter().cloned());
    }

    *entries = normalize_tracked_history(final_entries);
    Some(CompactionOutcome {
        summary: checkpoint_summary,
        compacted_through_seq,
    })
}
