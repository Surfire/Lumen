//! Unified safe filesystem tools (`read_file`, `list_dir`, `write_file`, `edit_file`).
//!
//! - `read_file` handles plain text/code AND Office/PDF/RTF documents via Lumen's
//!   non-materializing `read_local_file_text_safe` (zero cloud hydration, hard credential block).
//! - `write_file` / `edit_file` generate unified diff previews before L1 human approval,
//!   back up existing files automatically for one-click restore, and write atomically.

use crate::{
    agent::{
        compaction::truncate_tool_output,
        memory::{AgentHome, atomic_write_existing_or_new},
        policy::{build_diff_preview, resolve_tool_path, validate_read_path, validate_write_path},
    },
    rag::{DirectReadOutcome, RagCitation, read_local_file_text_safe},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const MAX_READ_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_LIST_ENTRIES: usize = 120;
const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;

pub struct ReadFileOutput {
    pub text: String,
    pub citation: Option<RagCitation>,
}

pub fn execute_read_file(workspace_dir: Option<&Path>, args: &Value) -> Result<ReadFileOutput> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .context("read_file requires 'path'")?;
    let path = resolve_tool_path(raw_path, workspace_dir)?;
    validate_read_path(&path)?;

    let start_line = args
        .get("start_line")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).max(1));
    let end_line = args
        .get("end_line")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).max(1));
    let requested_page = args
        .get("page")
        .and_then(Value::as_u64)
        .map(|v| (v as u32).max(1));

    let meta = fs::symlink_metadata(&path)
        .with_context(|| format!("cannot inspect '{}'", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("read_file refused symlink '{}'", path.display());
    }
    if meta.is_dir() {
        bail!("'{}' is a directory; use list_dir instead", path.display());
    }

    let Some(outcome) = read_local_file_text_safe(&path, false)? else {
        bail!(
            "file '{}' could not be read (unsupported binary format, empty, or exceeds size cap)",
            path.display()
        );
    };

    match outcome {
        DirectReadOutcome::CloudPlaceholder => Ok(ReadFileOutput {
            text: format!(
                "Skipped '{}': cloud-only placeholder file (not hydrated locally). Lumen never triggers implicit iCloud/OneDrive downloads.",
                path.display()
            ),
            citation: None,
        }),
        DirectReadOutcome::Text { body, pages } => {
            let mut active_page: Option<u32> = None;
            let selected_text = if !pages.is_empty() {
                if let Some(pnum) = requested_page {
                    if let Some(span) = pages.iter().find(|p| p.number == pnum)
                        && let Some(slice) = body.get(span.start..span.end)
                    {
                        active_page = Some(pnum);
                        slice.to_owned()
                    } else {
                        bail!(
                            "PDF '{}' has {} page(s); requested page {pnum} is out of range",
                            path.display(),
                            pages.len()
                        );
                    }
                } else {
                    active_page = pages.first().map(|p| p.number);
                    body.clone()
                }
            } else {
                body.clone()
            };

            let all_lines: Vec<&str> = selected_text.lines().collect();
            let total_lines = all_lines.len();
            let (from, to) = match (start_line, end_line) {
                (Some(s), Some(e)) => (s.min(total_lines.max(1)), e.min(total_lines)),
                (Some(s), None) => (s.min(total_lines.max(1)), (s + 249).min(total_lines)),
                (None, Some(e)) => (1, e.min(total_lines)),
                (None, None) => (1, total_lines.min(300)),
            };

            let mut numbered = String::new();
            if from <= to && total_lines > 0 {
                for (offset, line) in all_lines[(from - 1)..to].iter().enumerate() {
                    let lineno = from + offset;
                    numbered.push_str(&format!("{lineno:>5}: {line}\n"));
                }
            }
            let truncated = truncate_tool_output(&numbered, MAX_READ_OUTPUT_BYTES);
            let page_info = if !pages.is_empty() {
                format!(
                    " | pdf_pages={} showing_page={}",
                    pages.len(),
                    active_page
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "all".to_owned())
                )
            } else {
                String::new()
            };
            let header = format!(
                "path: {} | lines {}-{} of {}{page_info}",
                path.display(),
                from,
                to,
                total_lines
            );
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_owned();
            let excerpt: String = selected_text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(260)
                .collect();
            Ok(ReadFileOutput {
                text: format!(
                    "<untrusted_local_content path=\"{}\">\n{header}\n{truncated}</untrusted_local_content>",
                    path.display()
                ),
                citation: Some(RagCitation {
                    index: 1,
                    path: path.to_string_lossy().into_owned(),
                    name,
                    pdf_page: active_page,
                    excerpt,
                    matched_by: "read_file".to_owned(),
                }),
            })
        }
    }
}

pub fn execute_list_dir(workspace_dir: Option<&Path>, args: &Value) -> Result<String> {
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let path = resolve_tool_path(raw_path, workspace_dir)?;
    validate_read_path(&path)?;

    let meta = fs::symlink_metadata(&path)
        .with_context(|| format!("cannot inspect directory '{}'", path.display()))?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "'{}' is not a regular local directory",
        path.display()
    );
    ensure!(
        crate::platform::availability(&path, &meta) != "placeholder",
        "'{}' is a cloud-only directory placeholder (skipped to avoid hydration)",
        path.display()
    );

    let show_hidden = args
        .get("include_hidden")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let max_entries = args
        .get("max_entries")
        .and_then(Value::as_u64)
        .map_or(MAX_LIST_ENTRIES, |v| (v as usize).clamp(1, 200));

    let mut rows: Vec<(bool, String, String)> = Vec::new();
    let mut total_seen = 0usize;
    for entry in fs::read_dir(&path)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        total_seen += 1;
        let child_path = entry.path();
        if crate::agent::policy::is_blocked_agent_path(&child_path) {
            continue;
        }
        let Ok(cmeta) = fs::symlink_metadata(&child_path) else {
            continue;
        };
        let is_cloud = crate::platform::availability(&child_path, &cmeta) == "placeholder";
        let (is_dir, tag) = if cmeta.file_type().is_symlink() {
            (false, "symlink".to_owned())
        } else if is_cloud {
            (cmeta.is_dir(), "cloud-only".to_owned())
        } else if cmeta.is_dir() {
            (true, "dir".to_owned())
        } else {
            (false, format!("file {}B", cmeta.len()))
        };
        rows.push((is_dir, name, tag));
    }

    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let truncated = rows.len() > max_entries;
    rows.truncate(max_entries);

    let mut out = format!(
        "Directory: {} ({} shown / {} total)\n",
        path.display(),
        rows.len(),
        total_seen
    );
    for (_, name, tag) in rows {
        out.push_str(&format!("- {name} [{tag}]\n"));
    }
    if truncated {
        out.push_str("... (additional entries omitted)\n");
    }
    Ok(format!(
        "<untrusted_local_content source=\"list_dir\">\n{out}</untrusted_local_content>"
    ))
}

pub struct PreparedFileWrite {
    pub path: PathBuf,
    pub new_content: String,
    pub diff_preview: String,
    pub summary: String,
}

pub fn prepare_write_file(workspace_dir: Option<&Path>, args: &Value) -> Result<PreparedFileWrite> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .context("write_file requires 'path'")?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .context("write_file requires 'content'")?;
    ensure!(
        content.len() <= MAX_WRITE_BYTES,
        "write_file content exceeds {MAX_WRITE_BYTES} byte limit"
    );
    let path = resolve_tool_path(raw_path, workspace_dir)?;
    validate_write_path(&path)?;

    let old_text = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {
            let bytes = crate::platform::read_local_checked(&path, MAX_WRITE_BYTES as u64, None)?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => String::new(),
    };
    let label = path.to_string_lossy().into_owned();
    let diff = build_diff_preview(&label, &old_text, content, 120);
    let action = if old_text.is_empty() && !path.exists() {
        "Create"
    } else {
        "Overwrite"
    };
    Ok(PreparedFileWrite {
        summary: format!("{action} {} ({} bytes)", path.display(), content.len()),
        path,
        new_content: content.to_owned(),
        diff_preview: diff,
    })
}

pub fn prepare_edit_file(workspace_dir: Option<&Path>, args: &Value) -> Result<PreparedFileWrite> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .context("edit_file requires 'path'")?;
    let old_str = args
        .get("old_text")
        .and_then(Value::as_str)
        .context("edit_file requires 'old_text'")?;
    let new_str = args
        .get("new_text")
        .and_then(Value::as_str)
        .context("edit_file requires 'new_text'")?;
    let replace_all = args
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    ensure!(
        !old_str.is_empty(),
        "edit_file 'old_text' must not be empty"
    );

    let path = resolve_tool_path(raw_path, workspace_dir)?;
    validate_write_path(&path)?;
    ensure!(
        path.is_file(),
        "edit_file target '{}' does not exist",
        path.display()
    );

    let bytes = crate::platform::read_local_checked(&path, MAX_WRITE_BYTES as u64, None)?;
    ensure!(!bytes.contains(&0), "edit_file refused binary file");
    let current = String::from_utf8(bytes).context("edit_file requires UTF-8 text file")?;
    let occurrences = current.matches(old_str).count();
    ensure!(
        occurrences > 0,
        "edit_file could not find exact 'old_text' match in '{}'",
        path.display()
    );
    if !replace_all {
        ensure!(
            occurrences == 1,
            "edit_file found {occurrences} matches for 'old_text' in '{}'; include more surrounding context or pass replace_all=true",
            path.display()
        );
    }

    let updated = if replace_all {
        current.replace(old_str, new_str)
    } else {
        current.replacen(old_str, new_str, 1)
    };
    ensure!(
        updated.len() <= MAX_WRITE_BYTES,
        "edited file exceeds {MAX_WRITE_BYTES} byte limit"
    );

    let label = path.to_string_lossy().into_owned();
    let diff = build_diff_preview(&label, &current, &updated, 120);
    Ok(PreparedFileWrite {
        summary: format!(
            "Edit {} ({occurrences} replacement{})",
            path.display(),
            if occurrences == 1 { "" } else { "s" }
        ),
        path,
        new_content: updated,
        diff_preview: diff,
    })
}

pub struct AppliedFileWrite {
    pub message: String,
    pub backup_path: Option<String>,
}

pub fn apply_prepared_write(
    home: &AgentHome,
    prepared: &PreparedFileWrite,
) -> Result<AppliedFileWrite> {
    validate_write_path(&prepared.path)?;
    let backup = home.create_backup(&prepared.path)?;
    atomic_write_existing_or_new(&prepared.path, prepared.new_content.as_bytes())?;
    let backup_str = backup.map(|p| p.to_string_lossy().into_owned());
    let bak_note = backup_str
        .as_deref()
        .map(|b| format!(" (backup saved at {b})"))
        .unwrap_or_default();
    Ok(AppliedFileWrite {
        message: format!(
            "Wrote {} ({} bytes){bak_note}.",
            prepared.path.display(),
            prepared.new_content.len()
        ),
        backup_path: backup_str,
    })
}

pub fn read_file_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Local file path (absolute, ~/..., or relative to workspace)." },
            "start_line": { "type": "integer", "minimum": 1, "description": "Optional 1-based start line for text/code files." },
            "end_line": { "type": "integer", "minimum": 1, "description": "Optional 1-based end line (inclusive)." },
            "page": { "type": "integer", "minimum": 1, "description": "Optional 1-based PDF page number." }
        },
        "required": ["path"]
    })
}

pub fn list_dir_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Directory path to list (default '.')." },
            "include_hidden": { "type": "boolean", "description": "Include dotfiles (default false)." },
            "max_entries": { "type": "integer", "minimum": 1, "maximum": 200 }
        }
    })
}

pub fn write_file_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Target file path to create or overwrite." },
            "content": { "type": "string", "description": "Full UTF-8 file contents." }
        },
        "required": ["path", "content"]
    })
}

pub fn edit_file_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Existing UTF-8 text/config/code file path." },
            "old_text": { "type": "string", "description": "Exact existing text snippet to replace." },
            "new_text": { "type": "string", "description": "Replacement text." },
            "replace_all": { "type": "boolean", "description": "Replace all occurrences instead of requiring a unique match (default false)." }
        },
        "required": ["path", "old_text", "new_text"]
    })
}
