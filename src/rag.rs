//! Local-first, zero-cloud-hydration Retrieval-Augmented Context builder for `qa`.
//!
//! Operates strictly on local indexed documents (SQLite `document` / `content_fts`)
//! or explicitly selected local resident files (`open_local_checked`), honoring
//! `SF_DATALESS` / OneDrive placeholder boundaries and low-RAM byte caps.

use crate::{Result, content, docx, index::DocumentKind, legacy_office, norm, pdf_text, platform};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const DEFAULT_MAX_EXCERPTS: usize = 6;
const MAX_EXCERPTS_PER_FILE: usize = 2;
const MAX_EXCERPT_CHARS: usize = 1400;
const LOW_RAM_CONTEXT_BYTES: usize = 8 * 1024;
const STANDARD_CONTEXT_BYTES: usize = 12 * 1024;
const MAX_SELECTED_FILES: usize = 8;
const MAX_DIRECT_READ_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DIRECT_OFFICE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DIRECT_PDF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SCOPE_LOCAL_FILES: usize = 16;
const MAX_SCOPE_WALK_DEPTH: usize = 2;
const MAX_SCOPE_WALK_VISITED: usize = 160;
const MAX_INVENTORY_ROWS: usize = 200;
const MAX_INVENTORY_LISTED: usize = 40;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RagRequest {
    pub query: String,
    pub scope_dir: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub max_excerpts: Option<usize>,
    pub max_total_bytes: Option<usize>,
}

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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RagContext {
    pub citations: Vec<RagCitation>,
    pub prompt_context: String,
    pub skipped_cloud: usize,
    pub truncated: bool,
}

pub const GROUNDED_QA_SYSTEM_PROMPT: &str = "Answer the user's question in the same language as the question using ONLY the numbered local document excerpts or directory inventory provided below. Cite every factual claim inline with [1], [2], etc. matching the excerpt numbers. If only a directory inventory is provided (no extractable document text), summarize the folder structure, file names, counts, and file types while clearly noting that document body text was unavailable—never invent file contents.";

fn is_overview_query(query: &str) -> bool {
    let q = norm(query);
    const PATTERNS: &[&str] = &[
        "总结",
        "概括",
        "概述",
        "梳理",
        "介绍一下",
        "目录内容",
        "文件夹内容",
        "有什么",
        "有哪些",
        "包含什么",
        "都有啥",
        "summarize",
        "summary",
        "overview",
        "what is in",
        "what's in",
        "list files",
        "folder contents",
        "directory contents",
    ];
    PATTERNS.iter().any(|p| q.contains(p))
}

fn format_human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", (b / KB).max(1.0))
    } else {
        format!("{bytes} B")
    }
}

struct InventoryEntry {
    rel_path: String,
    is_dir: bool,
    availability: String,
    ext: String,
    size: Option<u64>,
    mtime: i64,
}

fn normalize_scope_prefix(scope_dir: &Path) -> String {
    let raw = scope_dir.to_string_lossy();
    let scope_norm = if cfg!(windows) {
        norm(&raw.replace('/', "\\"))
    } else {
        norm(&raw)
    };
    if scope_norm.ends_with('/') || scope_norm.ends_with('\\') {
        scope_norm
    } else if cfg!(windows) {
        format!("{scope_norm}\\")
    } else {
        format!("{scope_norm}/")
    }
}

fn trim_trailing_sep(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s == "/" || s == "\\" {
        return s.into_owned();
    }
    let trimmed = s.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        s.into_owned()
    } else if cfg!(windows) && trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_string()
    }
}

fn relative_display_path(scope_dir: &Path, full_path: &Path) -> String {
    if let Ok(rel) = full_path.strip_prefix(scope_dir) {
        let s = rel.to_string_lossy().replace('\\', "/");
        if !s.is_empty() {
            return s;
        }
    }
    let base = trim_trailing_sep(scope_dir);
    let full = full_path.to_string_lossy();
    if let Some(rest) = full.strip_prefix(&base) {
        let trimmed = rest.trim_start_matches(['/', '\\']).replace('\\', "/");
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    full_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&full)
        .to_string()
}

fn is_hidden_or_noise_rel(rel: &str) -> bool {
    rel.split('/').any(|seg| {
        !seg.is_empty()
            && (seg.starts_with('.')
                || seg.eq_ignore_ascii_case("thumbs.db")
                || seg.eq_ignore_ascii_case("desktop.ini"))
    })
}

/// Bounded, non-materializing directory metadata inventory used when no extractable document text
/// exists in `scope_dir` (e.g. scanned PDFs, photo folders, media/archives, or cloud placeholders).
fn build_scope_inventory_candidate(
    conn: Option<&Connection>,
    scope_dir: &Path,
    scope_prefix: &str,
    skipped_cloud: &mut usize,
) -> Option<CandidateExcerpt> {
    let mut entries: Vec<InventoryEntry> = Vec::new();
    let mut total_dirs = 0usize;
    let mut total_files = 0usize;
    let mut pdf_no_text = 0usize;
    let mut image_files = 0usize;
    let mut cloud_only_files = 0usize;
    let mut other_ext_counts: HashMap<String, usize> = HashMap::new();
    let mut truncated_scan = false;

    if let Some(conn) = conn
        && let Ok(mut stmt) = conn.prepare_cached(
            "SELECT i.path, i.kind, i.availability, coalesce(i.mtime, 0)
             FROM item i
             WHERE instr(i.searchable_path, ?1)=1
             ORDER BY i.kind ASC, i.mtime DESC, i.path ASC
             LIMIT ?2",
        )
        && let Ok(mapped) = stmt.query_map(
            params![scope_prefix, (MAX_INVENTORY_ROWS + 1) as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
    {
        for (idx, row) in mapped.flatten().enumerate() {
            if idx >= MAX_INVENTORY_ROWS {
                truncated_scan = true;
                break;
            }
            let (raw_path, kind, availability, mtime) = row;
            let path = PathBuf::from(&raw_path);
            if is_blocked_direct_path(&path) {
                continue;
            }
            let rel_path = relative_display_path(scope_dir, &path);
            if rel_path.is_empty() || is_hidden_or_noise_rel(&rel_path) {
                continue;
            }
            let is_dir = kind == "directory";
            let ext = if is_dir {
                String::new()
            } else {
                path.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            let size = if !is_dir
                && availability != "placeholder"
                && entries.len() < MAX_INVENTORY_LISTED
            {
                std::fs::symlink_metadata(&path)
                    .ok()
                    .filter(|m| m.is_file() && platform::availability(&path, m) != "placeholder")
                    .map(|m| m.len())
            } else {
                None
            };
            entries.push(InventoryEntry {
                rel_path,
                is_dir,
                availability,
                ext,
                size,
                mtime,
            });
        }
    }

    if entries.is_empty() {
        let mut visited = 0usize;
        let mut stack: Vec<(PathBuf, usize)> = vec![(scope_dir.to_path_buf(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(read_entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in read_entries.flatten() {
                visited += 1;
                if visited > MAX_SCOPE_WALK_VISITED {
                    truncated_scan = true;
                    break;
                }
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || is_blocked_direct_path(&path) {
                    continue;
                }
                let rel_path = relative_display_path(scope_dir, &path);
                if rel_path.is_empty() || is_hidden_or_noise_rel(&rel_path) {
                    continue;
                }
                let avail = platform::availability(&path, &meta).to_string();
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                if meta.is_dir() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str())
                        && is_skipped_scope_dir_name(name)
                    {
                        continue;
                    }
                    entries.push(InventoryEntry {
                        rel_path,
                        is_dir: true,
                        availability: avail.clone(),
                        ext: String::new(),
                        size: None,
                        mtime,
                    });
                    if avail != "placeholder" && depth < MAX_SCOPE_WALK_DEPTH {
                        stack.push((path, depth + 1));
                    }
                } else if meta.is_file() {
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_ascii_lowercase())
                        .unwrap_or_default();
                    let size = (avail != "placeholder").then_some(meta.len());
                    entries.push(InventoryEntry {
                        rel_path,
                        is_dir: false,
                        availability: avail,
                        ext,
                        size,
                        mtime,
                    });
                }
            }
            if visited > MAX_SCOPE_WALK_VISITED {
                break;
            }
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| b.mtime.cmp(&a.mtime))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    }

    if entries.is_empty() {
        return None;
    }

    for entry in &entries {
        if entry.is_dir {
            total_dirs += 1;
            continue;
        }
        total_files += 1;
        if entry.availability == "placeholder" {
            cloud_only_files += 1;
        } else if entry.ext == "pdf" {
            pdf_no_text += 1;
        } else if DocumentKind::for_path(Path::new(&entry.rel_path)) == Some(DocumentKind::Image) {
            image_files += 1;
        } else if !entry.ext.is_empty() {
            *other_ext_counts.entry(entry.ext.clone()).or_insert(0) += 1;
        }
    }
    *skipped_cloud = (*skipped_cloud).max(cloud_only_files);

    let mut type_parts: Vec<String> = Vec::new();
    if pdf_no_text > 0 {
        type_parts.push(format!(
            "{pdf_no_text} PDF (no extractable text / possibly scanned)"
        ));
    }
    if image_files > 0 {
        type_parts.push(format!("{image_files} image(s)"));
    }
    if cloud_only_files > 0 {
        type_parts.push(format!("{cloud_only_files} cloud-only placeholder(s)"));
    }
    let mut other_sorted: Vec<(String, usize)> = other_ext_counts.into_iter().collect();
    other_sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (ext, count) in other_sorted.into_iter().take(4) {
        type_parts.push(format!("{count} .{ext}"));
    }

    let clean_dir = trim_trailing_sep(scope_dir);
    let folder_name = Path::new(&clean_dir)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(&clean_dir)
        .to_string();

    let mut excerpt = String::new();
    excerpt.push_str(
        "Directory Inventory (no extractable document text found; metadata only, zero cloud downloads):\n",
    );
    excerpt.push_str(&format!("Directory: {clean_dir}\n"));
    let suffix = if truncated_scan { "+" } else { "" };
    if type_parts.is_empty() {
        excerpt.push_str(&format!(
            "Summary: {total_dirs}{suffix} subfolder(s), {total_files}{suffix} file(s)\n"
        ));
    } else {
        excerpt.push_str(&format!(
            "Summary: {total_dirs}{suffix} subfolder(s), {total_files}{suffix} file(s) — {}\n",
            type_parts.join(", ")
        ));
    }
    excerpt.push_str("Entries:\n");
    for entry in entries.iter().take(MAX_INVENTORY_LISTED) {
        if entry.is_dir {
            excerpt.push_str(&format!("- [dir] {}/\n", entry.rel_path));
        } else {
            let mut tags: Vec<String> = Vec::new();
            if let Some(sz) = entry.size {
                tags.push(format_human_bytes(sz));
            }
            if entry.availability == "placeholder" {
                tags.push("cloud-only, not downloaded".to_string());
            } else if entry.ext == "pdf" {
                tags.push("PDF, no text layer extracted".to_string());
            } else if DocumentKind::for_path(Path::new(&entry.rel_path))
                == Some(DocumentKind::Image)
            {
                tags.push("image".to_string());
            } else if !entry.ext.is_empty() {
                tags.push(format!(".{}", entry.ext));
            }
            if tags.is_empty() {
                excerpt.push_str(&format!("- [file] {}\n", entry.rel_path));
            } else {
                excerpt.push_str(&format!(
                    "- [file] {} ({})\n",
                    entry.rel_path,
                    tags.join(", ")
                ));
            }
        }
    }
    if entries.len() > MAX_INVENTORY_LISTED || truncated_scan {
        excerpt.push_str(&format!(
            "... ({}{} entries total)\n",
            entries.len(),
            if truncated_scan { "+" } else { "" }
        ));
    }

    Some(CandidateExcerpt {
        path: clean_dir,
        name: folder_name,
        pdf_page: None,
        excerpt: excerpt.trim().to_string(),
        matched_by: "scope_inventory",
        score: 1,
        mtime: entries.iter().map(|e| e.mtime).max().unwrap_or(0),
    })
}

fn default_context_budget_bytes() -> usize {
    match platform::memory_tier() {
        platform::MemoryTier::Low => LOW_RAM_CONTEXT_BYTES,
        platform::MemoryTier::Balanced | platform::MemoryTier::High => STANDARD_CONTEXT_BYTES,
    }
}

/// Extracts meaningful query terms for local lexical ranking (supports English & CJK).
fn extract_query_terms(query: &str) -> Vec<String> {
    let normalized = norm(query);
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |tok: String| {
        if !tok.is_empty() && seen.insert(tok.clone()) {
            terms.push(tok);
        }
    };

    for raw in normalized.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | '.'
                    | '?'
                    | '!'
                    | ';'
                    | ':'
                    | '"'
                    | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '，'
                    | '。'
                    | '？'
                    | '！'
                    | '、'
                    | '；'
                    | '：'
                    | '（'
                    | '）'
                    | '「'
                    | '」'
            )
    }) {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        let has_cjk = tok.chars().any(is_cjk);
        if has_cjk {
            let chars: Vec<char> = tok.chars().collect();
            if chars.len() <= 4 {
                push(tok.to_string());
            } else {
                // Sliding bigrams give high recall on Chinese sentences without a heavy tokenizer.
                for w in chars.windows(2).take(12) {
                    let s: String = w.iter().collect();
                    push(s);
                }
            }
        } else if tok.len() >= 2 && !is_en_stopword(tok) {
            push(tok.to_string());
        }
    }
    terms.truncate(12);
    terms
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF)
}

fn is_en_stopword(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "and"
            | "for"
            | "are"
            | "was"
            | "were"
            | "what"
            | "how"
            | "why"
            | "when"
            | "where"
            | "which"
            | "who"
            | "this"
            | "that"
            | "with"
            | "from"
            | "into"
            | "about"
            | "does"
            | "can"
            | "could"
            | "would"
            | "should"
            | "please"
            | "tell"
            | "show"
            | "me"
            | "in"
            | "of"
            | "to"
            | "is"
            | "on"
            | "at"
            | "by"
            | "an"
            | "as"
            | "be"
            | "it"
    )
}

/// Scores and extracts the highest-density excerpt window from `body` for `terms`.
fn best_excerpt_window(body: &str, terms: &[String], max_chars: usize) -> (String, usize) {
    let body_trimmed = body.trim();
    if body_trimmed.is_empty() {
        return (String::new(), 0);
    }
    let lowered = norm(body_trimmed);
    let mut best_pos = 0usize;
    let mut best_hits = 0usize;

    let mut positions: Vec<usize> = Vec::new();
    for term in terms {
        let mut offset = 0usize;
        let mut found_for_term = 0usize;
        while let Some(rel) = lowered[offset..].find(term.as_str()) {
            let abs = offset + rel;
            positions.push(abs);
            offset = abs + term.len().max(1);
            found_for_term += 1;
            if found_for_term >= 8 {
                break;
            }
        }
    }
    positions.sort_unstable();

    // Pick the anchor position maximizing distinct/total term hits within a ~max_chars window.
    for (idx, &start_pos) in positions.iter().enumerate() {
        let window_end = start_pos.saturating_add(max_chars);
        let mut count = 1usize;
        for &next_pos in &positions[idx + 1..] {
            if next_pos <= window_end {
                count += 1;
            } else {
                break;
            }
        }
        if count > best_hits {
            best_hits = count;
            best_pos = start_pos;
        }
    }

    // Center window around best_pos on safe UTF-8 char boundaries in `body_trimmed`.
    let approx_ratio = if lowered.is_empty() {
        0.0
    } else {
        (best_pos as f64) / (lowered.len() as f64)
    };
    let anchor_byte = ((body_trimmed.len() as f64) * approx_ratio) as usize;
    let mut start = anchor_byte.saturating_sub(max_chars / 3);
    while start > 0 && !body_trimmed.is_char_boundary(start) {
        start -= 1;
    }
    if start > 0 {
        // Snap forward to next whitespace/newline if close, for cleaner readability.
        if let Some(rel) = body_trimmed[start..].find(|c: char| c.is_whitespace())
            && rel < 48
        {
            start += rel + 1;
            while start < body_trimmed.len() && !body_trimmed.is_char_boundary(start) {
                start += 1;
            }
        }
    }
    let slice: String = body_trimmed[start..].chars().take(max_chars).collect();
    (slice.trim().to_string(), best_hits)
}

/// Picks the highest-density PDF page for natural-language query terms (supports partial multi-term matches).
fn best_pdf_page<'a>(
    conn: &Connection,
    doc_id: i64,
    body: &'a str,
    terms: &[String],
) -> Option<(u32, &'a str)> {
    let spans = content::pages(conn, doc_id).ok()?;
    best_pdf_page_from_spans(&spans, body, terms)
}

fn best_pdf_page_from_spans<'a>(
    spans: &[content::PageSpan],
    body: &'a str,
    terms: &[String],
) -> Option<(u32, &'a str)> {
    if spans.is_empty() {
        return None;
    }
    if !terms.is_empty() {
        let mut best: Option<(usize, usize, u32, &'a str)> = None;
        for span in spans {
            let Some(page) = body.get(span.start..span.end) else {
                continue;
            };
            let lowered = norm(page);
            let mut distinct = 0usize;
            let mut total = 0usize;
            for term in terms {
                let count = lowered.matches(term.as_str()).count();
                if count > 0 {
                    distinct += 1;
                    total = total.saturating_add(count.min(6));
                }
            }
            if distinct == 0 {
                continue;
            }
            let better = match best {
                None => true,
                Some((bd, bt, _, _)) => (distinct, total) > (bd, bt),
            };
            if better {
                best = Some((distinct, total, span.number, page));
            }
        }
        if let Some((_, _, num, page)) = best {
            return Some((num, page));
        }
    }
    let first = spans.first()?;
    body.get(first.start..first.end)
        .map(|page| (first.number, page))
}

pub(crate) enum DirectReadOutcome {
    CloudPlaceholder,
    Text {
        body: String,
        pages: Vec<content::PageSpan>,
    },
}

pub(crate) fn is_blocked_direct_path(path: &Path) -> bool {
    if crate::is_sensitive_credential_file(path) {
        return true;
    }
    for comp in path.components() {
        let Some(seg) = comp.as_os_str().to_str() else {
            continue;
        };
        let lower = seg.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            ".ssh" | ".aws" | ".gnupg" | "keychains" | "db_storage"
        ) {
            return true;
        }
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".env"
            | "auth.json"
            | "auth.json.lock"
            | "auth.lock"
            | "oauth_creds.json"
            | "google_accounts.json"
            | "credentials.json"
            | "credentials.yaml"
            | "credentials.yml"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
    ) || lower.starts_with(".env.")
        || lower.starts_with("mcp-oauth-tokens")
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "pem" | "key" | "p12" | "pfx" | "kdbx"
                )
            })
}

pub(crate) fn read_local_file_text_safe(
    path: &Path,
    require_doc_kind: bool,
) -> Result<Option<DirectReadOutcome>> {
    if is_blocked_direct_path(path) {
        return Ok(None);
    }
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    if !meta.is_file() {
        return Ok(None);
    }
    if platform::availability(path, &meta) == "placeholder" {
        return Ok(Some(DirectReadOutcome::CloudPlaceholder));
    }

    let doc_kind = DocumentKind::for_path(path);
    if require_doc_kind && !matches!(doc_kind, Some(k) if k != DocumentKind::Image) {
        return Ok(None);
    }

    match doc_kind {
        Some(DocumentKind::Docx | DocumentKind::Xlsx | DocumentKind::Pptx) => {
            if meta.len() > MAX_DIRECT_OFFICE_BYTES {
                return Ok(None);
            }
            let mut checked =
                match platform::open_local_checked(path, MAX_DIRECT_OFFICE_BYTES, None) {
                    Ok(f) => f,
                    Err(_) => return Ok(None),
                };
            let extracted = match doc_kind {
                Some(DocumentKind::Docx) => docx::text_from_reader(&mut checked),
                Some(DocumentKind::Xlsx) => docx::xlsx_text_from_reader(&mut checked),
                Some(DocumentKind::Pptx) => docx::pptx_text_from_reader(&mut checked),
                _ => unreachable!(),
            };
            if checked.verify_unchanged().is_err() {
                return Ok(None);
            }
            return match extracted {
                Ok(body) if !body.trim().is_empty() => Ok(Some(DirectReadOutcome::Text {
                    body,
                    pages: Vec::new(),
                })),
                _ => Ok(None),
            };
        }
        Some(DocumentKind::LegacyDoc | DocumentKind::LegacyXls | DocumentKind::LegacyPpt) => {
            if meta.len() > legacy_office::MAX_LEGACY_OFFICE {
                return Ok(None);
            }
            let mut checked =
                match platform::open_local_checked(path, legacy_office::MAX_LEGACY_OFFICE, None) {
                    Ok(f) => f,
                    Err(_) => return Ok(None),
                };
            let extracted = match doc_kind {
                Some(DocumentKind::LegacyDoc) => legacy_office::doc_text(&mut checked),
                Some(DocumentKind::LegacyXls) => legacy_office::xls_text(&mut checked),
                Some(DocumentKind::LegacyPpt) => legacy_office::ppt_text(&mut checked),
                _ => unreachable!(),
            };
            if checked.verify_unchanged().is_err() {
                return Ok(None);
            }
            return match extracted {
                Ok(body) if !body.trim().is_empty() => Ok(Some(DirectReadOutcome::Text {
                    body,
                    pages: Vec::new(),
                })),
                _ => Ok(None),
            };
        }
        Some(DocumentKind::Rtf) => {
            if meta.len() > legacy_office::MAX_RTF {
                return Ok(None);
            }
            let bytes = match platform::read_local_checked(path, legacy_office::MAX_RTF, None) {
                Ok(b) => b,
                Err(_) => return Ok(None),
            };
            return match legacy_office::rtf_text(&bytes) {
                Ok(body) if !body.trim().is_empty() => Ok(Some(DirectReadOutcome::Text {
                    body,
                    pages: Vec::new(),
                })),
                _ => Ok(None),
            };
        }
        Some(DocumentKind::Subtitle) => {
            if meta.len() > legacy_office::MAX_SUBTITLE {
                return Ok(None);
            }
            let bytes = match platform::read_local_checked(path, legacy_office::MAX_SUBTITLE, None)
            {
                Ok(b) => b,
                Err(_) => return Ok(None),
            };
            return match legacy_office::subtitle_text(&bytes) {
                Ok(body) if !body.trim().is_empty() => Ok(Some(DirectReadOutcome::Text {
                    body,
                    pages: Vec::new(),
                })),
                _ => Ok(None),
            };
        }
        Some(DocumentKind::Pdf) => {
            if meta.len() > MAX_DIRECT_PDF_BYTES {
                return Ok(None);
            }
            let bytes = match platform::read_local_checked(path, MAX_DIRECT_PDF_BYTES, None) {
                Ok(b) => b,
                Err(_) => return Ok(None),
            };
            return match pdf_text::extract(&bytes) {
                Ok(ext) if !ext.body.trim().is_empty() => Ok(Some(DirectReadOutcome::Text {
                    body: ext.body,
                    pages: ext.pages,
                })),
                _ => Ok(None),
            };
        }
        Some(DocumentKind::Image) => return Ok(None),
        Some(DocumentKind::Text) | None => {}
    }

    if meta.len() > MAX_DIRECT_READ_BYTES {
        return Ok(None);
    }

    // Safe local text/markdown/code read through `read_local_checked` (O_NOFOLLOW_ANY + NoMaterialization).
    let bytes = match platform::read_local_checked(path, MAX_DIRECT_READ_BYTES, None) {
        Ok(b) => b,
        Err(_) => return Ok(None),
    };
    if bytes.contains(&0) {
        return Ok(None);
    }
    let body = String::from_utf8_lossy(&bytes).into_owned();
    if body.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(DirectReadOutcome::Text {
            body,
            pages: Vec::new(),
        }))
    }
}

fn is_skipped_scope_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "node_modules"
                | "target"
                | "dist"
                | "build"
                | "__pycache__"
                | ".git"
                | "venv"
                | ".venv"
        )
}

/// Bounded, non-materializing shallow local scan for unindexed scope directories.
fn collect_scope_local_files(scope_dir: &Path) -> (Vec<(PathBuf, i64)>, usize) {
    let mut files = Vec::new();
    let mut skipped_cloud = 0usize;
    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = vec![(scope_dir.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_SCOPE_WALK_VISITED {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let is_placeholder = platform::availability(&path, &meta) == "placeholder";
            if meta.is_dir() {
                if is_placeholder || depth >= MAX_SCOPE_WALK_DEPTH {
                    continue;
                }
                if let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && is_skipped_scope_dir_name(name)
                {
                    continue;
                }
                if !is_blocked_direct_path(&path) {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if is_placeholder {
                skipped_cloud += 1;
                continue;
            }
            if is_blocked_direct_path(&path) {
                continue;
            }
            if !matches!(DocumentKind::for_path(&path), Some(k) if k != DocumentKind::Image) {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            files.push((path, mtime));
        }
        if visited > MAX_SCOPE_WALK_VISITED {
            break;
        }
    }

    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    files.truncate(MAX_SCOPE_LOCAL_FILES);
    (files, skipped_cloud)
}

struct CandidateExcerpt {
    path: String,
    name: String,
    pdf_page: Option<u32>,
    excerpt: String,
    matched_by: &'static str,
    score: usize,
    mtime: i64,
}

/// Retrieves grounded local excerpts for `qa` strictly respecting `SF_DATALESS` / cloud boundaries
/// and hardware-adaptive low-RAM byte caps.
pub fn retrieve(conn: Option<&Connection>, req: &RagRequest) -> Result<RagContext> {
    let max_excerpts = req
        .max_excerpts
        .unwrap_or(DEFAULT_MAX_EXCERPTS)
        .clamp(1, 12);
    let max_total_bytes = req
        .max_total_bytes
        .unwrap_or_else(default_context_budget_bytes)
        .clamp(1024, 32 * 1024);
    let terms = extract_query_terms(&req.query);

    let mut candidates: Vec<CandidateExcerpt> = Vec::new();
    let mut skipped_cloud = 0usize;

    // 1. Explicit selected files take priority when provided.
    if !req.files.is_empty() {
        for raw_path in req.files.iter().take(MAX_SELECTED_FILES) {
            let path_str = raw_path.to_string_lossy().into_owned();
            let name = raw_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&path_str)
                .to_string();

            // Check indexed catalog first (instantaneous, zero disk read).
            let mut from_db = false;
            if let Some(conn) = conn
                && let Ok(Some((doc_id, avail, body, mtime))) = conn
                    .prepare_cached(
                        "SELECT i.id, i.availability, d.body, coalesce(i.mtime, 0)
                         FROM item i LEFT JOIN document d ON d.id=i.id
                         WHERE i.path=?1",
                    )
                    .and_then(|mut s| {
                        s.query_row([&path_str], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                                r.get::<_, i64>(3)?,
                            ))
                        })
                        .optional()
                    })
            {
                if avail == "placeholder" {
                    skipped_cloud += 1;
                    continue;
                }
                if let Some(body) = body.filter(|b| !b.trim().is_empty()) {
                    from_db = true;
                    let page = if DocumentKind::for_path(raw_path) == Some(DocumentKind::Pdf) {
                        best_pdf_page(conn, doc_id, &body, &terms)
                    } else {
                        None
                    };
                    let source_text = page.map_or(body.as_str(), |(_, p)| p);
                    let (excerpt, hits) =
                        best_excerpt_window(source_text, &terms, MAX_EXCERPT_CHARS);
                    if !excerpt.is_empty() {
                        candidates.push(CandidateExcerpt {
                            path: path_str.clone(),
                            name: name.clone(),
                            pdf_page: page.map(|(n, _)| n),
                            excerpt,
                            matched_by: "selected_index",
                            score: hits.saturating_add(10),
                            mtime,
                        });
                    }
                }
            }

            // Fallback to safe direct local read if not yet in `document` table.
            if !from_db && let Ok(Some(outcome)) = read_local_file_text_safe(raw_path, false) {
                match outcome {
                    DirectReadOutcome::CloudPlaceholder => {
                        skipped_cloud += 1;
                    }
                    DirectReadOutcome::Text { body, pages } => {
                        let page = best_pdf_page_from_spans(&pages, &body, &terms);
                        let source_text = page.map_or(body.as_str(), |(_, p)| p);
                        let (excerpt, hits) =
                            best_excerpt_window(source_text, &terms, MAX_EXCERPT_CHARS);
                        if !excerpt.is_empty() {
                            candidates.push(CandidateExcerpt {
                                path: path_str,
                                name,
                                pdf_page: page.map(|(n, _)| n),
                                excerpt,
                                matched_by: "selected_local",
                                score: hits.saturating_add(10),
                                mtime: 0,
                            });
                        }
                    }
                }
            }
        }
    } else if let Some(scope_dir) = req.scope_dir.as_ref() {
        // 2. Directory-scoped retrieval over indexed local documents, with safe overview & unindexed fallbacks.
        let scope_prefix = normalize_scope_prefix(scope_dir);
        let overview_query = is_overview_query(&req.query);

        let mut seen_ids = HashSet::new();
        let mut rows_found: Vec<(i64, String, String, String, i64, &'static str)> = Vec::new();

        if let Some(conn) = conn {
            // Count skipped cloud-only files inside scope for transparent UX feedback.
            skipped_cloud = conn
                .prepare_cached(
                    "SELECT count(*) FROM item
                     WHERE availability='placeholder' AND kind='file'
                       AND instr(searchable_path, ?1)=1",
                )
                .and_then(|mut s| s.query_row([&scope_prefix], |r| r.get::<_, i64>(0)))
                .unwrap_or(0)
                .max(0) as usize;

            // Pass 2a: FTS5 trigram terms (>= 3 chars) for millisecond index-backed recall.
            let fts_terms: Vec<String> = terms
                .iter()
                .filter(|t| t.chars().count() >= 3 && !t.contains('\0'))
                .map(|t| crate::fts_phrase(t))
                .collect();

            if !fts_terms.is_empty() {
                let fts_query = fts_terms.join(" OR ");
                if let Ok(mut stmt) = conn.prepare_cached(
                    "SELECT i.id, i.path, i.display, d.body, coalesce(i.mtime, 0)
                     FROM content_fts
                     JOIN document d ON d.id=content_fts.rowid
                     JOIN item i ON i.id=d.id
                     WHERE content_fts MATCH ?1
                       AND i.availability IN ('local','provider_metadata_only')
                       AND instr(i.searchable_path, ?2)=1
                     ORDER BY rank
                     LIMIT 24",
                ) && let Ok(mapped) = stmt.query_map(params![fts_query, &scope_prefix], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                }) {
                    for row in mapped.flatten() {
                        if seen_ids.insert(row.0) {
                            rows_found.push((row.0, row.1, row.2, row.3, row.4, "fts5"));
                        }
                    }
                }
            }

            // Pass 2b: Short CJK / exact substring scan inside the scope directory if needed.
            if rows_found.len() < max_excerpts
                && !terms.is_empty()
                && let Ok(mut stmt) = conn.prepare_cached(
                    "SELECT i.id, i.path, i.display, d.body, coalesce(i.mtime, 0)
                     FROM document d
                     JOIN item i ON i.id=d.id
                     WHERE i.availability IN ('local','provider_metadata_only')
                       AND instr(i.searchable_path, ?1)=1
                     ORDER BY i.mtime DESC
                     LIMIT 120",
                )
                && let Ok(mapped) = stmt.query_map([&scope_prefix], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })
            {
                for row in mapped.flatten() {
                    if seen_ids.contains(&row.0) {
                        continue;
                    }
                    let lowered = norm(&row.3);
                    if terms.iter().any(|t| lowered.contains(t.as_str())) {
                        seen_ids.insert(row.0);
                        rows_found.push((row.0, row.1, row.2, row.3, row.4, "scope_scan"));
                    }
                }
            }

            // Pass 2c: Overview/summary questions (0 literal keyword hits, or explicit overview intent
            // that only matched 1-2 docs casually containing words like "目录"/"内容") top up with
            // the most recently modified indexed documents in this folder so `qa 总结一下目录内容` works.
            if (rows_found.is_empty() || (overview_query && rows_found.len() < max_excerpts))
                && let Ok(mut stmt) = conn.prepare_cached(
                    "SELECT i.id, i.path, i.display, d.body, coalesce(i.mtime, 0)
                     FROM document d
                     JOIN item i ON i.id=d.id
                     WHERE i.availability IN ('local','provider_metadata_only')
                       AND instr(i.searchable_path, ?1)=1
                     ORDER BY i.mtime DESC
                     LIMIT ?2",
                )
                && let Ok(mapped) =
                    stmt.query_map(params![&scope_prefix, (max_excerpts * 2) as i64], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, i64>(4)?,
                        ))
                    })
            {
                for row in mapped.flatten() {
                    if rows_found.len() >= max_excerpts {
                        break;
                    }
                    if seen_ids.insert(row.0) {
                        rows_found.push((row.0, row.1, row.2, row.3, row.4, "scope_recent"));
                    }
                }
            }

            for (doc_id, path, name, body, mtime, matched_by) in rows_found {
                let page = if DocumentKind::for_path(Path::new(&path)) == Some(DocumentKind::Pdf) {
                    best_pdf_page(conn, doc_id, &body, &terms)
                } else {
                    None
                };
                let source_text = page.map_or(body.as_str(), |(_, p)| p);
                let (excerpt, hits) = best_excerpt_window(source_text, &terms, MAX_EXCERPT_CHARS);
                if !excerpt.is_empty() {
                    candidates.push(CandidateExcerpt {
                        path,
                        name,
                        pdf_page: page.map(|(n, _)| n),
                        excerpt,
                        matched_by,
                        score: hits,
                        mtime,
                    });
                }
            }
        }

        // Pass 2d: Safe direct local fallback when this folder has zero full-text indexed docs yet
        // (e.g. user tabbed into any local folder without adding it to Content Indexing).
        // Strictly skips SF_DATALESS / cloud placeholders, symlinks, and sensitive credentials.
        if candidates.is_empty() {
            let mut local_files: Vec<(PathBuf, i64)> = Vec::new();
            if let Some(conn) = conn
                && let Ok(mut stmt) = conn.prepare_cached(
                    "SELECT i.path, coalesce(i.mtime, 0)
                     FROM item i
                     WHERE i.kind='file'
                       AND i.availability IN ('local','provider_metadata_only')
                       AND instr(i.searchable_path, ?1)=1
                     ORDER BY i.mtime DESC
                     LIMIT 48",
                )
                && let Ok(mapped) = stmt.query_map([&scope_prefix], |r| {
                    Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, i64>(1)?))
                })
            {
                for (path, mtime) in mapped.flatten() {
                    if !is_blocked_direct_path(&path)
                        && matches!(DocumentKind::for_path(&path), Some(k) if k != DocumentKind::Image)
                    {
                        local_files.push((path, mtime));
                        if local_files.len() >= MAX_SCOPE_LOCAL_FILES {
                            break;
                        }
                    }
                }
            }
            if local_files.is_empty() {
                let (walked, walked_cloud) = collect_scope_local_files(scope_dir);
                local_files = walked;
                skipped_cloud = skipped_cloud.max(walked_cloud);
            }

            let mut matched_local = Vec::new();
            let mut fallback_local = Vec::new();
            for (path, mtime) in local_files {
                let Ok(Some(outcome)) = read_local_file_text_safe(&path, true) else {
                    continue;
                };
                match outcome {
                    DirectReadOutcome::CloudPlaceholder => {
                        skipped_cloud += 1;
                    }
                    DirectReadOutcome::Text { body, pages } => {
                        let page = best_pdf_page_from_spans(&pages, &body, &terms);
                        let source_text = page.map_or(body.as_str(), |(_, p)| p);
                        let (excerpt, hits) =
                            best_excerpt_window(source_text, &terms, MAX_EXCERPT_CHARS);
                        if excerpt.is_empty() {
                            continue;
                        }
                        let path_str = path.to_string_lossy().into_owned();
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(&path_str)
                            .to_string();
                        let cand = CandidateExcerpt {
                            path: path_str,
                            name,
                            pdf_page: page.map(|(n, _)| n),
                            excerpt,
                            matched_by: if hits > 0 {
                                "scope_local"
                            } else {
                                "scope_local_recent"
                            },
                            score: hits,
                            mtime,
                        };
                        if hits > 0 {
                            matched_local.push(cand);
                        } else {
                            fallback_local.push(cand);
                        }
                    }
                }
            }
            if !matched_local.is_empty() {
                candidates.extend(matched_local);
                if overview_query && candidates.len() < max_excerpts {
                    let needed = max_excerpts.saturating_sub(candidates.len());
                    candidates.extend(fallback_local.into_iter().take(needed));
                }
            } else {
                candidates.extend(fallback_local);
            }
        }

        // Pass 2e: Safe zero-hydration directory inventory fallback when a non-empty folder has no
        // extractable text documents (e.g. scanned image PDFs, photo albums, media, or cloud files).
        if candidates.is_empty()
            && let Some(inventory) =
                build_scope_inventory_candidate(conn, scope_dir, &scope_prefix, &mut skipped_cloud)
        {
            candidates.push(inventory);
        }
    }

    // Rank by match hit density DESC, then recency DESC, then deterministic path.
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.mtime.cmp(&a.mtime))
            .then_with(|| a.path.cmp(&b.path))
    });

    // Enforce per-file cap and total low-RAM byte budget.
    let mut citations = Vec::new();
    let mut per_file_count: HashMap<String, usize> = HashMap::new();
    let mut used_bytes = 0usize;
    let mut truncated = false;
    let mut prompt_context = String::new();

    for cand in candidates {
        if citations.len() >= max_excerpts {
            truncated = true;
            break;
        }
        let count = per_file_count.entry(cand.path.clone()).or_insert(0);
        if *count >= MAX_EXCERPTS_PER_FILE {
            continue;
        }
        let next_idx = citations.len() + 1;
        let header = match cand.pdf_page {
            Some(page) => format!("[{next_idx}] {} (P.{page})\n", cand.name),
            None => format!("[{next_idx}] {}\n", cand.name),
        };
        let block_len = header.len() + cand.excerpt.len() + 2;
        let mut excerpt = cand.excerpt;
        if used_bytes + block_len > max_total_bytes {
            let avail = max_total_bytes.saturating_sub(used_bytes + header.len() + 2);
            if avail < 120 {
                truncated = true;
                break;
            }
            let mut cut = avail.min(excerpt.len());
            while cut > 0 && !excerpt.is_char_boundary(cut) {
                cut -= 1;
            }
            excerpt.truncate(cut);
            truncated = true;
        }
        *count += 1;
        prompt_context.push_str(&header);
        prompt_context.push_str(&excerpt);
        prompt_context.push_str("\n\n");
        used_bytes = prompt_context.len();
        citations.push(RagCitation {
            index: next_idx,
            path: cand.path,
            name: cand.name,
            pdf_page: cand.pdf_page,
            excerpt,
            matched_by: cand.matched_by.to_string(),
        });
    }

    Ok(RagContext {
        citations,
        prompt_context: prompt_context.trim().to_string(),
        skipped_cloud,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_retrieval_returns_citations_respects_budget_and_skips_cloud_placeholders() -> Result<()>
    {
        let dir = std::fs::canonicalize(std::env::temp_dir())?
            .join(format!("lumen-rag-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("project");
        std::fs::create_dir_all(&project)?;
        let db = dir.join("index.sqlite");
        let (writer, _lease) = crate::open_write(&db, false)?;
        let p_contract = project.join("contract.md");
        let p_notes = project.join("notes.md");
        let p_cloud = project.join("cloud-only.pdf");
        std::fs::write(
            &p_contract,
            "Section 4. Penalty clause: Late delivery incurs a 2% weekly liquidated damages fee.",
        )?;
        std::fs::write(&p_notes, "违约金条款：逾期交付按每周 2% 计算违约金。")?;

        let s_contract = p_contract.to_string_lossy().into_owned();
        let s_notes = p_notes.to_string_lossy().into_owned();
        let s_cloud = p_cloud.to_string_lossy().into_owned();
        writer.execute(
            "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES(1,?1,'contract.md','file','local','contract.md','','',?2,100),
                   (2,?3,'notes.md','file','local','notes.md','','',?4,200),
                   (3,?5,'cloud-only.pdf','file','placeholder','cloud-only.pdf','','',?6,300)",
            params![
                s_contract,
                norm(&s_contract),
                s_notes,
                norm(&s_notes),
                s_cloud,
                norm(&s_cloud)
            ],
        )?;
        writer.execute_batch(
            "INSERT INTO document(id,body,normalized)
             VALUES(1,'Section 4. Penalty clause: Late delivery incurs a 2% weekly liquidated damages fee.',
                      'section 4. penalty clause: late delivery incurs a 2% weekly liquidated damages fee.'),
                   (2,'违约金条款：逾期交付按每周 2% 计算违约金。',
                      '违约金条款：逾期交付按每周 2% 计算违约金。');
             INSERT INTO content_fts(rowid,body)
             VALUES(1,'section 4. penalty clause: late delivery incurs a 2% weekly liquidated damages fee.'),
                   (2,'违约金条款：逾期交付按每周 2% 计算违约金。');",
        )?;
        drop(writer);

        let reader = crate::open_read(&db)?;

        // 1. English directory-scoped FTS5 recall + cloud skip accounting
        let ctx_en = retrieve(
            Some(&reader),
            &RagRequest {
                query: "What is the penalty clause for late delivery?".to_string(),
                scope_dir: Some(project.clone()),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_en.skipped_cloud, 1);
        assert_eq!(ctx_en.citations.len(), 1);
        assert_eq!(ctx_en.citations[0].index, 1);
        assert_eq!(ctx_en.citations[0].name, "contract.md");
        assert!(ctx_en.prompt_context.contains("[1] contract.md"));

        // 2. Chinese directory-scoped recall
        let ctx_zh = retrieve(
            Some(&reader),
            &RagRequest {
                query: "违约金怎么算？".to_string(),
                scope_dir: Some(project.clone()),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_zh.citations.len(), 1);
        assert_eq!(ctx_zh.citations[0].name, "notes.md");

        // 3. Direct selected local file read (even unindexed)
        let unindexed = project.join("fresh.txt");
        std::fs::write(
            &unindexed,
            "Launch checklist: verify low-RAM budgets on 8GB laptops.",
        )?;
        let ctx_sel = retrieve(
            Some(&reader),
            &RagRequest {
                query: "What is on the launch checklist?".to_string(),
                files: vec![unindexed],
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_sel.citations.len(), 1);
        assert_eq!(ctx_sel.citations[0].matched_by, "selected_local");
        assert!(ctx_sel.citations[0].excerpt.contains("8GB laptops"));

        // 4. Multi-page PDF citation resolves exact page number for preview jump
        let p_pdf = project.join("manual.pdf");
        let s_pdf = p_pdf.to_string_lossy().into_owned();
        let page1 = "Page one overview and installation guide.\n";
        let page2 = "Page two warranty terms: battery replacement is covered for 24 months.\n";
        let full_pdf = format!("{page1}{page2}");
        drop(reader);
        let (writer2, _lease2) = crate::open_write(&db, false)?;
        writer2.execute(
            "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES(4,?1,'manual.pdf','file','local','manual.pdf','','',?2,400)",
            params![s_pdf, norm(&s_pdf)],
        )?;
        writer2.execute(
            "INSERT INTO document(id,body,normalized) VALUES(4,?1,?2)",
            params![full_pdf, norm(&full_pdf)],
        )?;
        writer2.execute(
            "INSERT INTO content_fts(rowid,body) VALUES(4,?1)",
            params![norm(&full_pdf)],
        )?;
        writer2.execute(
            "CREATE TABLE IF NOT EXISTS pdf_page(document_id INTEGER NOT NULL, page INTEGER NOT NULL, start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, PRIMARY KEY(document_id, page))",
            [],
        )?;
        writer2.execute(
            "INSERT INTO pdf_page VALUES(4,1,0,?1),(4,2,?1,?2)",
            params![page1.len() as u32, full_pdf.len() as u32],
        )?;
        drop(writer2);
        let reader2 = crate::open_read(&db)?;
        let ctx_pdf = retrieve(
            Some(&reader2),
            &RagRequest {
                query: "How long is battery replacement warranty?".to_string(),
                scope_dir: Some(project.clone()),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_pdf.citations.len(), 1);
        assert_eq!(ctx_pdf.citations[0].name, "manual.pdf");
        assert_eq!(ctx_pdf.citations[0].pdf_page, Some(2));
        assert!(ctx_pdf.prompt_context.contains("[1] manual.pdf (P.2)"));

        // 5. General summary question with 0 literal keyword matches falls back to recent indexed docs
        let ctx_summary = retrieve(
            Some(&reader2),
            &RagRequest {
                query: "总结一下这个文件夹的核心要点".to_string(),
                scope_dir: Some(project.clone()),
                ..Default::default()
            },
        )?;
        assert!(
            !ctx_summary.citations.is_empty(),
            "summary question should return recent indexed docs in folder"
        );
        assert_eq!(ctx_summary.citations[0].matched_by, "scope_recent");

        // 6. Unindexed folder (conn = None) safely reads local resident Markdown/RTF & skips secrets
        let unindexed_dir = dir.join("unindexed-folder");
        std::fs::create_dir_all(&unindexed_dir)?;
        std::fs::write(
            unindexed_dir.join("roadmap.md"),
            "# Q3 Roadmap\nShip cross-platform RAG Q&A with clickable citations.",
        )?;
        std::fs::write(unindexed_dir.join("auth.json"), r#"{"token":"secret"}"#)?;
        let ctx_unindexed_kw = retrieve(
            None,
            &RagRequest {
                query: "What is on the Q3 roadmap?".to_string(),
                scope_dir: Some(unindexed_dir.clone()),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_unindexed_kw.citations.len(), 1);
        assert_eq!(ctx_unindexed_kw.citations[0].name, "roadmap.md");
        assert_eq!(ctx_unindexed_kw.citations[0].matched_by, "scope_local");
        assert!(!ctx_unindexed_kw.prompt_context.contains("secret"));

        let ctx_unindexed_sum = retrieve(
            None,
            &RagRequest {
                query: "总结一下这里的内容".to_string(),
                scope_dir: Some(unindexed_dir),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_unindexed_sum.citations.len(), 1);
        assert_eq!(
            ctx_unindexed_sum.citations[0].matched_by,
            "scope_local_recent"
        );

        // 7. Folder with only scanned PDFs (no extractable text) + images falls back to metadata inventory
        //    and strictly excludes sensitive credential files.
        let scanned_dir = dir.join("补充材料");
        let photo_sub = scanned_dir.join("证件照");
        std::fs::create_dir_all(&photo_sub)?;
        std::fs::write(scanned_dir.join("毕业证 扫描.pdf"), b"%PDF-1.4\n%%EOF\n")?;
        std::fs::write(photo_sub.join("证件照.jpg"), b"\xff\xd8\xff\xd9")?;
        std::fs::write(scanned_dir.join(".env"), b"SECRET=123")?;
        std::fs::write(scanned_dir.join("secrets.json"), b"{\"k\":\"v\"}")?;
        let ctx_inventory = retrieve(
            None,
            &RagRequest {
                query: "总结一下目录内容".to_string(),
                scope_dir: Some(scanned_dir.clone()),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_inventory.citations.len(), 1);
        assert_eq!(ctx_inventory.citations[0].matched_by, "scope_inventory");
        assert_eq!(ctx_inventory.citations[0].name, "补充材料");
        assert!(ctx_inventory.prompt_context.contains("毕业证 扫描.pdf"));
        assert!(ctx_inventory.prompt_context.contains("证件照.jpg"));
        assert!(ctx_inventory.prompt_context.contains("no text layer"));
        assert!(!ctx_inventory.prompt_context.contains("secrets.json"));
        assert!(!ctx_inventory.prompt_context.contains(".env"));

        // 8. Overview query tops up multiple docs even when one doc casually matches "内容".
        let overview_dir = dir.join("overview-multi");
        std::fs::create_dir_all(&overview_dir)?;
        std::fs::write(overview_dir.join("alpha.md"), "目录内容清单：第一部分。")?;
        std::fs::write(overview_dir.join("beta.md"), "Architecture design notes.")?;
        let ctx_overview = retrieve(
            None,
            &RagRequest {
                query: "总结一下目录内容".to_string(),
                scope_dir: Some(overview_dir),
                ..Default::default()
            },
        )?;
        assert_eq!(ctx_overview.citations.len(), 2);

        // 9. Truly empty folder still yields 0 citations so the empty notice is displayed.
        let empty_dir = dir.join("truly-empty");
        std::fs::create_dir_all(&empty_dir)?;
        let ctx_empty = retrieve(
            None,
            &RagRequest {
                query: "总结一下目录内容".to_string(),
                scope_dir: Some(empty_dir),
                ..Default::default()
            },
        )?;
        assert!(ctx_empty.citations.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
