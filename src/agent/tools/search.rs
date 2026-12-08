//! `lumen_search` tool (L0 ReadOnly): exposes Lumen's local filename, FTS5 full-text,
//! quantized semantic, and local image retrieval directly to the embedded agent,
//! strictly respecting credential & cloud boundaries (zero cloud hydration).

use crate::{
    GemmaModel, GemmaSearchSession, Hit, Mode, SearchSession,
    agent::policy::{is_blocked_agent_path, resolve_tool_path},
    rag::RagCitation,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::Path;

pub struct SearchToolOutput {
    pub text: String,
    pub citations: Vec<RagCitation>,
}

fn is_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "webp"
                    | "heic"
                    | "heif"
                    | "gif"
                    | "bmp"
                    | "tiff"
                    | "tif"
                    | "svg"
            )
        })
}

fn try_local_semantic_hits(db_path: &Path, query: &str, limit: usize) -> Option<Vec<Hit>> {
    let conn = crate::open_read(db_path).ok()?;
    let cov = crate::gemma_coverage(&conn).ok()?;
    if !cov.searchable() {
        return None;
    }
    let model = GemmaModel::installed(None).ok()?;
    let mut session = GemmaSearchSession::open(db_path, &model).ok()?;
    let hits = session.search(query, limit).ok()?;
    if hits.is_empty() { None } else { Some(hits) }
}

fn try_local_image_hits(db_path: &Path, query: &str, limit: usize) -> Option<Vec<Hit>> {
    let conn = crate::open_read(db_path).ok()?;
    if !crate::image_search::has_vectors(&conn).ok()? {
        return None;
    }
    let model = GemmaModel::installed(None).ok()?;
    if !model.has_image_projector() {
        return None;
    }
    let mut session = GemmaSearchSession::open(db_path, &model).ok()?;
    let hits = session.search_images(query, limit).ok()?;
    if hits.is_empty() { None } else { Some(hits) }
}

fn lexical_all_hits(session: &mut SearchSession, query: &str, limit: usize) -> Result<Vec<Hit>> {
    let mut combined = session.search(query, Mode::Text, limit)?;
    let name_hits = session.search(query, Mode::Name, limit)?;
    let mut seen: std::collections::HashSet<String> =
        combined.iter().map(|h| h.path.clone()).collect();
    for h in name_hits {
        if seen.insert(h.path.clone()) {
            combined.push(h);
        }
    }
    Ok(combined)
}

pub fn execute_lumen_search(
    index_db: Option<&Path>,
    workspace_dir: Option<&Path>,
    args: &Value,
) -> Result<SearchToolOutput> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("lumen_search requires a non-empty 'query' string")?;
    let mode_str = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .trim()
        .to_ascii_lowercase();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(12, |v| (v as usize).clamp(1, 30));
    let scope_dir = args
        .get("scope_dir")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| resolve_tool_path(s, workspace_dir))
        .transpose()?;

    let Some(db_path) = index_db.filter(|p| p.is_file()) else {
        // Graceful fallback: if scope_dir or workspace_dir is provided, run bounded local RAG retrieval.
        let rag_req = crate::rag::RagRequest {
            query: query.to_owned(),
            scope_dir: scope_dir.or_else(|| workspace_dir.map(Path::to_path_buf)),
            files: Vec::new(),
            max_excerpts: Some(limit.min(10)),
            max_total_bytes: Some(12 * 1024),
        };
        let rag = crate::rag::retrieve(None, &rag_req)?;
        let out = format_rag_only(query, &rag);
        return Ok(SearchToolOutput {
            text: out,
            citations: rag.citations,
        });
    };

    // Open a lightweight read-only session without allocating the 1M-entry NameSoA pool.
    let mut session = SearchSession::open_with_names(db_path, false)?;
    let fetch_limit = if scope_dir.is_some() || mode_str == "image" {
        (limit * 4).min(80)
    } else {
        limit
    };

    let mut fallback_note: Option<&'static str> = None;
    let mut hits = match mode_str.as_str() {
        "name" => session.search(query, Mode::Name, fetch_limit)?,
        "text" => session.search(query, Mode::Text, fetch_limit)?,
        "semantic" => {
            if let Some(sem_hits) = try_local_semantic_hits(db_path, query, fetch_limit) {
                sem_hits
            } else {
                fallback_note = Some("semantic index unavailable; degraded to lexical search");
                lexical_all_hits(&mut session, query, fetch_limit)?
            }
        }
        "image" => {
            if let Some(img_hits) = try_local_image_hits(db_path, query, fetch_limit) {
                img_hits
            } else {
                fallback_note =
                    Some("image vector index unavailable; degraded to lexical image search");
                let mut lex = lexical_all_hits(&mut session, query, fetch_limit)?;
                lex.retain(|h| is_image_extension(Path::new(&h.path)));
                lex
            }
        }
        _ => lexical_all_hits(&mut session, query, fetch_limit)?,
    };

    // Enforce credential deny-list and optional scope_dir filter.
    hits.retain(|h| {
        let p = Path::new(&h.path);
        if is_blocked_agent_path(p) {
            return false;
        }
        if let Some(scope) = scope_dir.as_deref() {
            return p.starts_with(scope);
        }
        true
    });
    hits.truncate(limit);

    let mut lines = Vec::new();
    let mut citations = Vec::new();
    let mut skipped_cloud = 0usize;

    for (idx, hit) in hits.iter().enumerate() {
        let is_cloud = hit.availability == "placeholder";
        if is_cloud {
            skipped_cloud += 1;
        }
        let tag = if is_cloud {
            "cloud-placeholder"
        } else {
            hit.availability.as_str()
        };
        let matched = if hit.matched_by.is_empty() {
            "index"
        } else {
            hit.matched_by.as_str()
        };
        let snippet_clean = hit
            .snippet
            .as_deref()
            .map(|s| {
                let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
                compact.chars().take(260).collect::<String>()
            })
            .unwrap_or_default();
        let page_str = hit
            .pdf_page
            .map(|p| format!(" (page {p})"))
            .unwrap_or_default();

        lines.push(format!(
            "[{}] {} [{} | {}]{}\n    path: {}{}",
            idx + 1,
            hit.name,
            matched,
            tag,
            page_str,
            hit.path,
            if snippet_clean.is_empty() {
                String::new()
            } else {
                format!("\n    excerpt: {snippet_clean}")
            }
        ));

        if !is_cloud && hit.kind == "file" {
            citations.push(RagCitation {
                index: citations.len() + 1,
                path: hit.path.clone(),
                name: hit.name.clone(),
                pdf_page: hit.pdf_page,
                excerpt: snippet_clean,
                matched_by: matched.to_owned(),
            });
        }
    }

    let note_suffix = fallback_note
        .map(|n| format!(" | note: {n}"))
        .unwrap_or_default();
    let body = if lines.is_empty() {
        format!("No indexed matches found for query '{query}' (mode={mode_str}{note_suffix}).")
    } else {
        let mut header = format!(
            "Found {} result(s) for '{query}' (mode={mode_str}, skipped_cloud={skipped_cloud}{note_suffix}):\n",
            lines.len()
        );
        header.push_str(&lines.join("\n"));
        header
    };

    Ok(SearchToolOutput {
        text: format!(
            "<untrusted_local_content source=\"lumen_search\">\n{body}\n</untrusted_local_content>"
        ),
        citations,
    })
}

fn format_rag_only(query: &str, rag: &crate::rag::RagContext) -> String {
    if rag.citations.is_empty() {
        return format!(
            "No local document excerpts matched '{query}' (skipped_cloud={}).",
            rag.skipped_cloud
        );
    }
    format!(
        "<untrusted_local_content source=\"lumen_search\">\n{}\n</untrusted_local_content>",
        rag.prompt_context
    )
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Keywords, filename, pinyin, semantic description, or image description to search in Lumen's local index."
            },
            "mode": {
                "type": "string",
                "enum": ["all", "name", "text", "semantic", "image"],
                "description": "Search filename+text ('all', default), filename ('name'), document text ('text'), local semantic vectors ('semantic'), or local images ('image'). Degrades cleanly to lexical search if vectors are unindexed."
            },
            "scope_dir": {
                "type": "string",
                "description": "Optional directory path to restrict search results."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 30,
                "description": "Maximum number of hits to return (default 12)."
            }
        },
        "required": ["query"]
    })
}
