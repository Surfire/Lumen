//! Context window budget control and tool-output truncation.
//!
//! Keeps both local loopback models (8k-32k context) and frontier cloud models
//! fast and resilient even across multi-step file reads and package installs.

use crate::agent::types::{StoredMessage, ToolCallSpec};

pub const DEFAULT_TOOL_OUTPUT_CAP_BYTES: usize = 16 * 1024;
pub const LOCAL_CONTEXT_BUDGET_BYTES: usize = 20 * 1024;
pub const REMOTE_CONTEXT_BUDGET_BYTES: usize = 56 * 1024;

#[derive(Clone, Debug)]
pub struct ModelMessage {
    pub role: String,
    pub content: String,
    pub tool_calls: Vec<ToolCallSpec>,
    pub tool_call_id: Option<String>,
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

/// Converts persisted session history into a bounded message list for the LLM.
///
/// Strategy (prune-before-drop):
/// 1. Keep the most recent 6 messages verbatim.
/// 2. Always keep the first user goal so long multi-step sessions never drift.
/// 3. Fold older `tool` result bodies into compact 1-line summaries when over budget.
/// 4. If still over budget, drop oldest middle turns while keeping a marker.
pub fn build_model_history(stored: &[StoredMessage], max_bytes: usize) -> Vec<ModelMessage> {
    let mut msgs: Vec<ModelMessage> = stored
        .iter()
        .filter(|m| {
            matches!(
                m.role.as_str(),
                "user" | "assistant" | "tool" | "compaction"
            )
        })
        .map(|m| {
            let tool_calls = m
                .tool_calls_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Vec<ToolCallSpec>>(raw).ok())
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
            }
        })
        .collect();

    let total_bytes = |items: &[ModelMessage]| -> usize {
        items
            .iter()
            .map(|m| {
                m.content.len()
                    + m.tool_calls
                        .iter()
                        .map(|t| t.name.len() + t.arguments.len())
                        .sum::<usize>()
            })
            .sum()
    };

    if total_bytes(&msgs) <= max_bytes {
        return msgs;
    }

    // Pass 1: Compact older tool outputs (outside the last 6 messages).
    let keep_recent = 6usize;
    let prune_end = msgs.len().saturating_sub(keep_recent);
    for msg in msgs.iter_mut().take(prune_end) {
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

    if total_bytes(&msgs) <= max_bytes {
        return msgs;
    }

    // Pass 2: Keep first user turn + newest suffix fitting within budget, preserving
    // assistant(tool_calls) <-> tool(tool_call_id) adjacency invariants.
    let first_user = msgs
        .iter()
        .position(|m| m.role == "user")
        .map(|i| msgs[i].clone());
    let mut kept_tail: Vec<ModelMessage> = Vec::new();
    let mut used = first_user.as_ref().map_or(0, |m| m.content.len()) + 128;

    for msg in msgs.into_iter().rev() {
        let cost = msg.content.len()
            + msg
                .tool_calls
                .iter()
                .map(|t| t.name.len() + t.arguments.len())
                .sum::<usize>();
        if !kept_tail.is_empty() && used + cost > max_bytes {
            break;
        }
        used += cost;
        kept_tail.push(msg);
    }
    kept_tail.reverse();

    // Drop any orphaned leading `tool` messages whose matching assistant tool_call was dropped.
    while kept_tail.first().is_some_and(|m| m.role == "tool") {
        kept_tail.remove(0);
    }

    let mut final_msgs = Vec::new();
    if let Some(first) = first_user {
        let already_first = kept_tail
            .first()
            .is_some_and(|m| m.role == "user" && m.content == first.content);
        if !already_first {
            final_msgs.push(first);
            final_msgs.push(ModelMessage {
                role: "assistant".to_owned(),
                content:
                    "[Earlier intermediate turns were compacted to stay within context budget.]"
                        .to_owned(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            });
        }
    }
    final_msgs.extend(kept_tail);
    final_msgs
}
