//! Personal Agent tools (`update_memory` and `save_workflow`, both L1 Confirm).

use crate::agent::{
    memory::{AgentHome, MAX_MEMORY_BYTES, sanitize_slug},
    policy::build_diff_preview,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct PreparedMemoryUpdate {
    pub new_content: String,
    pub diff_preview: String,
    pub summary: String,
}

pub fn prepare_update_memory(home: &AgentHome, args: &Value) -> Result<PreparedMemoryUpdate> {
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("append")
        .trim()
        .to_ascii_lowercase();
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("update_memory requires non-empty 'content'")?;

    let current = home.load_memory()?.content;
    let next = match mode.as_str() {
        "append" => {
            if current.trim().is_empty() {
                format!("{content}\n")
            } else {
                format!("{}\n\n{content}\n", current.trim_end())
            }
        }
        "replace" => format!("{content}\n"),
        other => bail!("update_memory 'mode' must be 'append' or 'replace', got '{other}'"),
    };
    ensure!(
        next.len() <= MAX_MEMORY_BYTES,
        "updated MEMORY.md would exceed {MAX_MEMORY_BYTES} byte limit ({} bytes)",
        next.len()
    );
    let diff = build_diff_preview("MEMORY.md", &current, &next, 100);
    Ok(PreparedMemoryUpdate {
        summary: format!("Update personal MEMORY.md ({mode}, {} bytes)", next.len()),
        new_content: next,
        diff_preview: diff,
    })
}

pub fn apply_update_memory(home: &AgentHome, prepared: &PreparedMemoryUpdate) -> Result<usize> {
    let doc = home.save_memory(&prepared.new_content)?;
    Ok(doc.bytes)
}

pub struct PreparedWorkflowSave {
    pub kind: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub extension: String,
    pub target_preview: PathBuf,
    pub diff_preview: String,
    pub summary: String,
}

pub fn prepare_save_workflow(
    home: &AgentHome,
    scripts_dir: Option<&Path>,
    args: &Value,
) -> Result<PreparedWorkflowSave> {
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("skill")
        .trim()
        .to_ascii_lowercase();
    let raw_name = args
        .get("name")
        .and_then(Value::as_str)
        .context("save_workflow requires 'name'")?;
    let slug = sanitize_slug(raw_name)?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_name)
        .to_owned();
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let body = args
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("save_workflow requires non-empty 'content'")?
        .to_owned();

    match kind.as_str() {
        "skill" => {
            let target = home.skills_dir().join(format!("{slug}.md"));
            let old = std::fs::read_to_string(&target).unwrap_or_default();
            let preview_doc =
                format!("---\ntitle: {title}\ndescription: {description}\n---\n\n{body}\n");
            let diff = build_diff_preview(&format!("skills/{slug}.md"), &old, &preview_doc, 100);
            Ok(PreparedWorkflowSave {
                kind,
                slug,
                title: title.clone(),
                description,
                body,
                extension: "md".to_owned(),
                target_preview: target,
                diff_preview: diff,
                summary: format!("Save reusable skill '{title}'"),
            })
        }
        "lumen_script" => {
            let default_ext = if cfg!(windows) { "ps1" } else { "sh" };
            let ext = args
                .get("extension")
                .and_then(Value::as_str)
                .unwrap_or(default_ext)
                .trim()
                .trim_start_matches('.')
                .to_ascii_lowercase();
            let base_dir = scripts_dir
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.root().join("scripts"));
            let target = base_dir.join(format!("{slug}.{ext}"));
            let old = std::fs::read_to_string(&target).unwrap_or_default();
            let diff = build_diff_preview(&target.to_string_lossy(), &old, &body, 100);
            Ok(PreparedWorkflowSave {
                kind,
                slug,
                title: title.clone(),
                description,
                body,
                extension: ext,
                target_preview: target,
                diff_preview: diff,
                summary: format!("Export Lumen script command '{title}'"),
            })
        }
        other => bail!("save_workflow 'kind' must be 'skill' or 'lumen_script', got '{other}'"),
    }
}

pub fn apply_save_workflow(
    home: &AgentHome,
    scripts_dir: Option<&Path>,
    prepared: &PreparedWorkflowSave,
) -> Result<PathBuf> {
    if prepared.kind == "lumen_script" {
        let dir = scripts_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.root().join("scripts"));
        home.export_lumen_script(
            &dir,
            &prepared.slug,
            &prepared.title,
            &prepared.description,
            &prepared.body,
            &prepared.extension,
        )
    } else {
        let saved = home.save_skill(
            &prepared.slug,
            &prepared.title,
            &prepared.description,
            &prepared.body,
        )?;
        Ok(PathBuf::from(saved.path))
    }
}

pub fn update_memory_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "mode": {
                "type": "string",
                "enum": ["append", "replace"],
                "description": "Append new facts ('append', default) or rewrite MEMORY.md cleanly ('replace')."
            },
            "content": {
                "type": "string",
                "description": "Concise Markdown notes about the user's preferences or local machine setup."
            }
        },
        "required": ["content"]
    })
}

pub fn save_workflow_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["skill", "lumen_script"],
                "description": "Save a Markdown agent skill ('skill') or export an executable Lumen script command ('lumen_script')."
            },
            "name": { "type": "string", "description": "Short ASCII slug name (e.g. 'organize-invoices')." },
            "title": { "type": "string", "description": "Human-readable title." },
            "description": { "type": "string", "description": "One-sentence summary." },
            "content": { "type": "string", "description": "Skill Markdown instructions or script source body." },
            "extension": { "type": "string", "description": "For lumen_script: sh/zsh/py on macOS, ps1/cmd/bat/py on Windows." }
        },
        "required": ["name", "content"]
    })
}
