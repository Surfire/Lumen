//! Context window budget control, rolling structured compaction checkpoints,
//! tool-output truncation, and structural tool_calls <-> tool self-healing.
//!
//! Keeps both local loopback models (8k-32k context) and frontier cloud models
//! (128k-200k context) fast, structurally valid, and resilient across long sessions.

use crate::agent::types::{ImageAttachment, StoredMessage, ThinkingBlock, ToolCallSpec};
use serde_json::Value;
use std::collections::HashSet;

pub const DEFAULT_TOOL_OUTPUT_CAP_BYTES: usize = 16 * 1024;
pub const LOCAL_CONTEXT_BUDGET_BYTES: usize = 20 * 1024;
pub const REMOTE_CONTEXT_BUDGET_BYTES: usize = 256 * 1024;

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

/// Builds a structured rolling compaction checkpoint preserving user goal,
/// touched file paths, tool outcomes, and key prior notes.
pub fn build_compaction_summary(messages: &[ModelMessage]) -> String {
    let mut user_goals: Vec<String> = Vec::new();
    let mut touched_paths: Vec<String> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut tool_outcomes: Vec<String> = Vec::new();
    let mut tool_names_by_id: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut assistant_notes: Vec<String> = Vec::new();

    for msg in messages {
        match msg.role.as_str() {
            "user" => {
                let compact = compact_one_line(&msg.content, 240);
                if !compact.is_empty() && user_goals.len() < 3 {
                    user_goals.push(compact);
                }
            }
            "assistant" => {
                for tc in &msg.tool_calls {
                    tool_names_by_id.insert(tc.id.clone(), tc.name.clone());
                    if let Ok(val) = serde_json::from_str::<Value>(&tc.arguments) {
                        for key in ["path", "scope_dir", "cwd"] {
                            if let Some(p) = val.get(key).and_then(Value::as_str) {
                                let trimmed = p.trim();
                                if !trimmed.is_empty()
                                    && touched_paths.len() < 24
                                    && seen_paths.insert(trimmed.to_owned())
                                {
                                    touched_paths.push(trimmed.to_owned());
                                }
                            }
                        }
                    }
                }
                let note = compact_one_line(&msg.content, 200);
                if !note.is_empty() && !note.starts_with("[Lumen Context Checkpoint]") {
                    if assistant_notes.len() >= 4 {
                        assistant_notes.remove(0);
                    }
                    assistant_notes.push(note);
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
                if tool_outcomes.len() < 16 {
                    tool_outcomes.push(format!("{tname}: {preview}"));
                }
            }
            _ => {}
        }
    }

    let mut out = String::from("[Lumen Context Checkpoint]\n");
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
    let mut out: Vec<ModelMessage> = Vec::with_capacity(msgs.len());
    let mut i = 0usize;
    while i < msgs.len() {
        let msg = msgs[i].clone();
        if msg.role == "tool" {
            // Orphan tool message not immediately following an assistant(tool_calls) turn.
            i += 1;
            continue;
        }
        if msg.role == "assistant" && !msg.tool_calls.is_empty() {
            let expected_ids: Vec<String> = msg.tool_calls.iter().map(|c| c.id.clone()).collect();
            let expected_set: HashSet<&str> = expected_ids.iter().map(String::as_str).collect();
            out.push(msg);
            i += 1;

            let mut matched_tools: Vec<ModelMessage> = Vec::new();
            let mut seen_ids: HashSet<String> = HashSet::new();
            while i < msgs.len() && msgs[i].role == "tool" {
                if let Some(tcid) = msgs[i].tool_call_id.as_deref()
                    && expected_set.contains(tcid)
                    && seen_ids.insert(tcid.to_owned())
                {
                    matched_tools.push(msgs[i].clone());
                }
                i += 1;
            }
            out.extend(matched_tools);
            // Synthesize missing tool results for any interrupted/unexecuted tool calls.
            for missing_id in expected_ids {
                if !seen_ids.contains(&missing_id) {
                    out.push(ModelMessage {
                        role: "tool".to_owned(),
                        content: "[Tool execution was cancelled or interrupted before completion.]"
                            .to_owned(),
                        tool_calls: Vec::new(),
                        tool_call_id: Some(missing_id),
                        images: Vec::new(),
                        thinking_blocks: Vec::new(),
                    });
                }
            }
            continue;
        }
        out.push(msg);
        i += 1;
    }
    out
}

fn stored_to_model_message(m: &StoredMessage) -> ModelMessage {
    let tool_calls = m
        .tool_calls_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<ToolCallSpec>>(raw).ok())
        .unwrap_or_default();
    let thinking_blocks = m
        .context_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| v.get("thinking_blocks").cloned())
        .and_then(|tb| serde_json::from_value::<Vec<ThinkingBlock>>(tb).ok())
        .unwrap_or_default();
    let role = if m.role == "compaction" {
        "assistant".to_owned()
    } else {
        m.role.clone()
    };
    ModelMessage {
        role,
        content: m.content.clone(),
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
/// 2. Always run `sanitize_tool_call_pairs` so corrupted/interrupted sessions never brick API calls.
/// 3. Keep the most recent 6 messages verbatim; fold older `tool` outputs & drop old images.
/// 4. If still over budget, summarize dropped prefix with `build_compaction_summary`.
pub fn build_model_history(stored: &[StoredMessage], max_bytes: usize) -> Vec<ModelMessage> {
    // Check if a persisted rolling compaction checkpoint exists.
    let latest_compaction_idx = stored.iter().rposition(|m| m.role == "compaction");
    let raw_msgs: Vec<ModelMessage> = if let Some(cidx) = latest_compaction_idx {
        let comp = &stored[cidx];
        let compacted_through_seq = comp
            .context_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|v| v.get("compacted_through_seq").and_then(Value::as_i64));
        let mut selected = Vec::new();
        // Always retain the initial user goal before the checkpoint for valid role alternation.
        if let Some(first_user) = stored.iter().find(|m| m.role == "user") {
            let include_first = compacted_through_seq.is_none_or(|seq| first_user.seq <= seq);
            if include_first {
                selected.push(stored_to_model_message(first_user));
            }
        }
        selected.push(stored_to_model_message(comp));
        for (idx, m) in stored.iter().enumerate() {
            if idx == cidx || !matches!(m.role.as_str(), "user" | "assistant" | "tool") {
                continue;
            }
            if let Some(through) = compacted_through_seq {
                if m.seq > through {
                    selected.push(stored_to_model_message(m));
                }
            } else if idx > cidx {
                selected.push(stored_to_model_message(m));
            }
        }
        selected
    } else {
        stored
            .iter()
            .filter(|m| matches!(m.role.as_str(), "user" | "assistant" | "tool"))
            .map(stored_to_model_message)
            .collect()
    };

    let mut msgs = sanitize_tool_call_pairs(raw_msgs);
    if total_history_bytes(&msgs) <= max_bytes {
        return msgs;
    }

    compact_model_messages(&mut msgs, max_bytes);
    msgs
}

/// Compacts a live in-memory `history` vector when it exceeds `max_bytes`.
/// Returns `Some(checkpoint_summary)` if turns were folded into a new structured compaction
/// checkpoint (so the caller can persist a `role = "compaction"` row into `agent.db`).
pub fn compact_live_history(history: &mut Vec<ModelMessage>, max_bytes: usize) -> Option<String> {
    if total_history_bytes(history) <= max_bytes {
        return None;
    }
    compact_model_messages(history, max_bytes)
}

fn compact_model_messages(msgs: &mut Vec<ModelMessage>, max_bytes: usize) -> Option<String> {
    // Pass 1: Compact older tool outputs and strip older image attachments outside the last 6 messages.
    let keep_recent = 6usize;
    let prune_end = msgs.len().saturating_sub(keep_recent);
    for msg in msgs.iter_mut().take(prune_end) {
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

    if total_history_bytes(msgs) <= max_bytes {
        let cleaned = sanitize_tool_call_pairs(std::mem::take(msgs));
        *msgs = cleaned;
        return None;
    }

    // Pass 2: Partition into dropped prefix + kept suffix within budget, preserving tool-call groups.
    let original = std::mem::take(msgs);
    let first_user = original.iter().find(|m| m.role == "user").cloned();
    let reserve = first_user.as_ref().map_or(0, ModelMessage::byte_cost) + 2048;
    let tail_budget = max_bytes.saturating_sub(reserve).max(max_bytes / 2);

    let mut split_idx = original.len();
    let mut used = 0usize;
    while split_idx > 0 {
        let next = split_idx - 1;
        let cost = original[next].byte_cost();
        if split_idx < original.len() && used + cost > tail_budget {
            break;
        }
        used += cost;
        split_idx = next;
    }
    // Never start kept_tail on an orphan `tool` message: advance split_idx past leading `tool`s.
    while split_idx < original.len() && original[split_idx].role == "tool" {
        split_idx += 1;
    }

    let dropped_prefix = &original[..split_idx];
    let kept_tail = &original[split_idx..];

    let checkpoint_summary = if dropped_prefix.is_empty() {
        None
    } else {
        Some(build_compaction_summary(dropped_prefix))
    };

    let mut final_msgs = Vec::new();
    if let Some(first) = first_user {
        let already_first = kept_tail
            .first()
            .is_some_and(|m| m.role == "user" && m.content == first.content);
        if !already_first {
            final_msgs.push(first);
            if let Some(summary) = &checkpoint_summary {
                final_msgs.push(ModelMessage::text("assistant", summary.clone()));
            }
        } else if let Some(summary) = &checkpoint_summary {
            final_msgs.push(ModelMessage::text("assistant", summary.clone()));
        }
    } else if let Some(summary) = &checkpoint_summary {
        final_msgs.push(ModelMessage::text("assistant", summary.clone()));
    }
    final_msgs.extend(kept_tail.iter().cloned());
    *msgs = sanitize_tool_call_pairs(final_msgs);
    checkpoint_summary
}
