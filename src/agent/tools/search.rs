//! `lumen_search` tool (L0 ReadOnly): exposes Lumen's local filename, FTS5 full-text,
//! quantized semantic, and local image retrieval directly to the embedded agent,
//! strictly respecting credential & cloud boundaries (zero cloud hydration).

use crate::{
    GemmaModel, GemmaSearchSession, Hit, Mode, SearchSession,
    agent::policy::{is_blocked_agent_path, resolve_tool_path},
    rag::RagCitation,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct SearchToolOutput {
    pub text: String,
    pub citations: Vec<RagCitation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeadlessSearchReport {
    pub ok: bool,
    pub query: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub count: usize,
    pub skipped_cloud: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub hits: Vec<Hit>,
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
    let session = GemmaSearchSession::open(db_path, &model).ok()?;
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
    let session = GemmaSearchSession::open(db_path, &model).ok()?;
    let hits = session.search_images(query, limit).ok()?;
    if hits.is_empty() { None } else { Some(hits) }
}

fn path_within_scope(hit_path: &Path, raw_scope: &Path, canonical_scope: Option<&Path>) -> bool {
    if hit_path.starts_with(raw_scope) {
        return true;
    }
    if let Some(canon) = canonical_scope
        && hit_path.starts_with(canon)
    {
        return true;
    }
    false
}

/// Read-only, credential-filtered, zero-cloud-hydration local index query shared by
/// both `lumen_search` (Agent L0 tool) and `lumen search --json` (headless CLI).
pub fn query_local_index_readonly(
    db_path: &Path,
    query: &str,
    mode_str: &str,
    limit: usize,
    scope_dir: Option<&Path>,
) -> Result<HeadlessSearchReport> {
    let query = query.trim();
    ensure!(!query.is_empty(), "search query must not be empty");
    let normalized_mode = match mode_str.trim().to_ascii_lowercase().as_str() {
        "name" => "name",
        "text" => "text",
        "semantic" => "semantic",
        "image" => "image",
        _ => "all",
    };
    let clamped_limit = limit.clamp(1, 100);
    let canonical_scope: Option<PathBuf> = scope_dir.and_then(|s| std::fs::canonicalize(s).ok());

    // Open a lightweight read-only session without allocating the 1M-entry NameSoA pool.
    let mut session = SearchSession::open_with_names(db_path, false)
        .with_context(|| format!("no usable local index at '{}'", db_path.display()))?;
    let fetch_limit = if scope_dir.is_some() || normalized_mode == "image" {
        (clamped_limit * 4).min(200)
    } else {
        (clamped_limit + 4).min(100)
    };

    let mut fallback_note: Option<&'static str> = None;
    let mut hits = match normalized_mode {
        "name" => session.search(query, Mode::Name, fetch_limit)?,
        "text" => session.search(query, Mode::Text, fetch_limit)?,
        "semantic" => {
            if let Some(sem_hits) = try_local_semantic_hits(db_path, query, fetch_limit) {
                sem_hits
            } else {
                fallback_note = Some("semantic index unavailable; degraded to lexical search");
                session.search(query, Mode::All, fetch_limit)?
            }
        }
        "image" => {
            if let Some(img_hits) = try_local_image_hits(db_path, query, fetch_limit) {
                img_hits
            } else {
                fallback_note =
                    Some("image vector index unavailable; degraded to lexical image search");
                let mut lex = session.search(query, Mode::All, fetch_limit)?;
                lex.retain(|h| is_image_extension(Path::new(&h.path)));
                lex
            }
        }
        _ => session.search(query, Mode::All, fetch_limit)?,
    };

    // Enforce credential deny-list and optional scope_dir filter without touching cloud files.
    hits.retain(|h| {
        let p = Path::new(&h.path);
        if is_blocked_agent_path(p) {
            return false;
        }
        if let Some(scope) = scope_dir {
            return path_within_scope(p, scope, canonical_scope.as_deref());
        }
        true
    });
    hits.truncate(clamped_limit);

    let skipped_cloud = hits
        .iter()
        .filter(|h| h.availability == "placeholder")
        .count();

    Ok(HeadlessSearchReport {
        ok: true,
        query: query.to_owned(),
        mode: normalized_mode.to_owned(),
        scope: scope_dir.map(|p| p.to_string_lossy().into_owned()),
        count: hits.len(),
        skipped_cloud,
        note: fallback_note.map(str::to_owned),
        hits,
    })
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

    let report =
        query_local_index_readonly(db_path, query, &mode_str, limit, scope_dir.as_deref())?;
    let hits = &report.hits;
    let skipped_cloud = report.skipped_cloud;
    let fallback_note = report.note.as_deref();

    let mut lines = Vec::new();
    let mut citations = Vec::new();

    for (idx, hit) in hits.iter().enumerate() {
        let is_cloud = hit.availability == "placeholder";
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
        let mut meta_parts = vec![matched.to_owned(), tag.to_owned()];
        if let Some(mtime) = hit.mtime.filter(|&t| t > 0) {
            meta_parts.push(format!("modified {}", format_local_epoch(mtime)));
        }
        if let Some(size) = hit.size_bytes {
            meta_parts.push(format_size_bytes(size));
        }

        lines.push(format!(
            "[{}] {} [{}]{}\n    path: {}{}",
            idx + 1,
            hit.name,
            meta_parts.join(" | "),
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

fn utc_civil_from_days(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u32, d as u32)
}

fn format_utc_epoch(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let rem = epoch_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let (year, month, day) = utc_civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(unix)]
pub(crate) fn format_local_epoch(epoch_secs: i64) -> String {
    let ts = epoch_secs as libc::time_t;
    #[allow(clippy::unnecessary_cast)]
    if (ts as i64) == epoch_secs {
        let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
        // SAFETY: `localtime_r` is thread-safe and writes into our stack-allocated `tm`.
        let ptr = unsafe { libc::localtime_r(&ts, tm.as_mut_ptr()) };
        if !ptr.is_null() {
            // SAFETY: `localtime_r` returned non-null, initializing `tm`.
            let tm = unsafe { tm.assume_init() };
            return format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min
            );
        }
    }
    format_utc_epoch(epoch_secs)
}

#[cfg(windows)]
pub(crate) fn format_local_epoch(epoch_secs: i64) -> String {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    struct WinSystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(ft: *const FileTime, st: *mut WinSystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            tz: *const std::ffi::c_void,
            utc: *const WinSystemTime,
            local: *mut WinSystemTime,
        ) -> i32;
    }
    const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    if let Ok(secs) = u64::try_from(epoch_secs)
        && let Some(ticks) = secs
            .checked_add(WINDOWS_TO_UNIX_EPOCH_SECS)
            .and_then(|s| s.checked_mul(10_000_000))
    {
        let ft = FileTime {
            low: ticks as u32,
            high: (ticks >> 32) as u32,
        };
        let mut utc_st = std::mem::MaybeUninit::<WinSystemTime>::zeroed();
        let mut local_st = std::mem::MaybeUninit::<WinSystemTime>::zeroed();
        // SAFETY: Standard Win32 kernel32 time conversion calls on stack structs.
        unsafe {
            if FileTimeToSystemTime(&ft, utc_st.as_mut_ptr()) != 0
                && SystemTimeToTzSpecificLocalTime(
                    std::ptr::null(),
                    utc_st.as_ptr(),
                    local_st.as_mut_ptr(),
                ) != 0
            {
                let st = local_st.assume_init();
                return format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    st.year, st.month, st.day, st.hour, st.minute
                );
            }
        }
    }
    format_utc_epoch(epoch_secs)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn format_local_epoch(epoch_secs: i64) -> String {
    format_utc_epoch(epoch_secs)
}

pub(crate) fn current_local_date() -> String {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let formatted = format_local_epoch(now_secs);
    formatted
        .split_whitespace()
        .next()
        .unwrap_or("1970-01-01")
        .to_owned()
}

fn format_size_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / KB)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.2} GB", bytes as f64 / GB)
    }
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Search query for Lumen's local index (filename, body text, pinyin, semantic, or image). Split multi-concept queries into short space-separated keywords rather than one long compound phrase (e.g., use '科技局 申报书 time:desc' instead of '成都市科技局转化项目申报书'). Supports inline filters and sorting: time:24h, time:today, time:yesterday, time:7d, time:30d, time:YYYY-MM-DD..YYYY-MM-DD, time:desc (newest first), time:asc, size:desc (largest first), size:asc, size:>10mb, ext:pdf, kind:doc|folder|image. If an initial query returns 0 hits or misses recent files, retry with shorter core keywords, time:desc / time:24h, or mode='name'."
            },
            "mode": {
                "type": "string",
                "enum": ["all", "name", "text", "semantic", "image"],
                "description": "Search filename+text ('all', default; prioritizes filename matches before body-only matches), filename ('name'), document text ('text'), local semantic vectors ('semantic'), or local images ('image'). Degrades cleanly to lexical search if vectors are unindexed."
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, FileTimes};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_temp_dir(tag: &str) -> TempDir {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "lumen-agent-search-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn write_with_mtime(path: &Path, content: &[u8], mtime_secs: u64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
        let f = fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(mtime_secs)))
            .unwrap();
    }

    #[test]
    fn all_mode_prioritizes_filename_hits_above_overflowing_body_hits_and_shows_mtime_size() {
        let tmp = make_temp_dir("rank-time");
        let root = tmp.0.join("files");
        let db = tmp.0.join("index.sqlite");
        fs::create_dir_all(&root).unwrap();

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let old_mtime = now_secs.saturating_sub(30 * 86_400);

        // Seed 15 older body-only documents that match "申报书" via Mode::Text only.
        for i in 0..15 {
            write_with_mtime(
                &root.join(format!("archive/meeting_note_{i:02}.txt")),
                format!("历史会议记录 {i}：这里提到了旧版申报书草稿与成都市科技局流程。")
                    .as_bytes(),
                old_mtime + i as u64,
            );
        }
        let scope = crate::Scope {
            roots: vec![root.clone()],
            content_roots: Some(vec![root.clone()]),
            documents: true,
            ..Default::default()
        };
        crate::scan(&db, &scope).unwrap();
        let _ = crate::index_content(&db, 64).unwrap();

        // Add 3 recent filename-only files (has_doc = 0, just like freshly exported PDF/DOCX
        // before background content extraction completes).
        let v15 = root.join("exports/01_2027成都市科技局成果转化示范项目申报书_V1.5.pdf");
        let v16 = root.join("exports/01_2027成都市科技局成果转化示范项目申报书_V1.6.pdf");
        let v17 = root.join("exports/01_2027成都市科技局成果转化示范项目申报书_V1.7.pdf");
        write_with_mtime(&v15, &vec![b'a'; 2048], now_secs.saturating_sub(3600));
        write_with_mtime(&v16, &vec![b'b'; 3072], now_secs.saturating_sub(1800));
        write_with_mtime(&v17, &vec![b'c'; 4096], now_secs.saturating_sub(60));
        crate::scan(&db, &scope).unwrap();

        // Regression 1: Default mode="all" limit=12 must NOT let 15 Mode::Text hits truncate
        // away Mode::Name filename hits, and must include mtime + human-readable size metadata.
        let out = execute_lumen_search(
            Some(&db),
            None,
            &json!({"query": "申报书", "mode": "all", "limit": 12}),
        )
        .unwrap();
        assert!(
            out.text.contains("申报书_V1.5.pdf")
                && out.text.contains("申报书_V1.6.pdf")
                && out.text.contains("申报书_V1.7.pdf"),
            "filename-matched files must not be evicted by body-only hits:\n{}",
            out.text
        );
        assert!(
            out.text.contains("modified ") && out.text.contains("4.0 KB"),
            "tool output must include formatted modified timestamp and size:\n{}",
            out.text
        );

        // Regression 2: Inline time:desc sorts multi-version hits strictly newest-first.
        let sorted = execute_lumen_search(
            Some(&db),
            None,
            &json!({"query": "科技局 申报书 time:desc", "mode": "all", "limit": 12}),
        )
        .unwrap();
        let p17 = sorted.text.find("V1.7.pdf").expect("V1.7 present");
        let p16 = sorted.text.find("V1.6.pdf").expect("V1.6 present");
        let p15 = sorted.text.find("V1.5.pdf").expect("V1.5 present");
        assert!(
            p17 < p16 && p16 < p15,
            "time:desc must order V1.7 before V1.6 before V1.5:\n{}",
            sorted.text
        );

        // Regression 3: Inline time:24h excludes 30-day-old archive files while keeping today's versions.
        let recent = execute_lumen_search(
            Some(&db),
            None,
            &json!({"query": "申报书 time:24h time:desc", "mode": "all", "limit": 12}),
        )
        .unwrap();
        assert!(recent.text.contains("V1.7.pdf"));
        assert!(recent.text.contains("V1.6.pdf"));
        assert!(recent.text.contains("V1.5.pdf"));
        assert!(
            !recent.text.contains("meeting_note_"),
            "time:24h must exclude 30-day-old archive files:\n{}",
            recent.text
        );
    }

    #[test]
    fn format_helpers_and_schema_expose_date_size_and_sort_guidance() {
        let today = current_local_date();
        let bytes = today.as_bytes();
        assert_eq!(bytes.len(), 10, "expected YYYY-MM-DD, got {today}");
        assert_eq!(bytes[4], b'-');
        assert_eq!(bytes[7], b'-');
        assert!(
            bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit()),
            "invalid date format: {today}"
        );

        let ts = format_local_epoch(1_760_000_000);
        assert!(ts.len() >= 16 && ts.as_bytes()[4] == b'-' && ts.as_bytes()[13] == b':');
        assert_eq!(format_size_bytes(512), "512 B");
        assert_eq!(format_size_bytes(2048), "2.0 KB");
        assert_eq!(format_size_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(format_size_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");

        let s = schema();
        let q_desc = s["properties"]["query"]["description"].as_str().unwrap();
        assert!(q_desc.contains("time:24h"));
        assert!(q_desc.contains("time:today"));
        assert!(q_desc.contains("time:desc"));
        assert!(q_desc.contains("size:desc"));
        assert!(q_desc.contains("space-separated keywords"));
    }
}
