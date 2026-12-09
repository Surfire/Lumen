//! Unified safe filesystem tools (`read_file`, `list_dir`, `write_file`, `edit_file`).
//!
//! - `read_file` handles plain text/code, Office/PDF/RTF documents, local resident images
//!   (multimodal thumbnail + base64 via `open_local_checked`), and scanned PDF fallback
//!   (indexed OCR lookup + embedded image page extraction), with zero cloud hydration.
//! - `write_file` / `edit_file` (including multi-hunk `edits`) generate unified diff previews
//!   before L1 human approval, back up existing files automatically, and write atomically.

use crate::{
    agent::{
        compaction::truncate_tool_output,
        memory::{AgentHome, atomic_write_existing_or_new},
        policy::{build_diff_preview, resolve_tool_path, validate_read_path, validate_write_path},
        types::ImageAttachment,
    },
    rag::{DirectReadOutcome, RagCitation, read_local_file_text_safe},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_READ_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_LIST_ENTRIES: usize = 120;
const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_READ_BYTES: u64 = 12 * 1024 * 1024;
const MAX_INLINE_IMAGE_BYTES: usize = 512 * 1024;
const MAX_SCANNED_PDF_BYTES: u64 = 25 * 1024 * 1024;
const MAX_MULTI_HUNKS: usize = 64;

pub const PREASSEMBLE_MAX_FILES: usize = 5;
pub const PREASSEMBLE_PER_FILE_BYTES: usize = 4 * 1024;
pub const PREASSEMBLE_TOTAL_BYTES: usize = 16 * 1024;

pub struct PreassembledSelectedFiles {
    pub context_block: String,
    pub citations: Vec<RagCitation>,
    pub file_count: usize,
}

/// Fast-path (<5ms) first-turn pre-assembly for `1..=5` locally resident `selected_files`
/// that already have extracted body / `pdf_page` spans in `index.sqlite`.
///
/// Strictly skips symlinks, `SF_DATALESS` cloud-only placeholders, and blocked credential paths,
/// and never opens the underlying disk files (reads only from `index.sqlite`).
pub fn preassemble_indexed_selected_files(
    index_db: Option<&Path>,
    workspace_dir: Option<&Path>,
    selected_files: &[PathBuf],
) -> Option<PreassembledSelectedFiles> {
    if selected_files.is_empty() || selected_files.len() > PREASSEMBLE_MAX_FILES {
        return None;
    }
    let db_path = index_db.filter(|p| p.is_file())?;
    let conn = crate::open_read(db_path).ok()?;

    let mut doc_stmt = conn
        .prepare(
            "SELECT d.id, d.body FROM document d JOIN item i ON i.id = d.id \
             WHERE i.path = ?1 AND i.availability <> 'placeholder'",
        )
        .ok()?;
    let mut page_stmt = conn
        .prepare(
            "SELECT page, start_byte, end_byte FROM pdf_page WHERE document_id = ?1 ORDER BY page ASC",
        )
        .ok();

    let mut sections: Vec<String> = Vec::new();
    let mut citations: Vec<RagCitation> = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut used_bytes = 0usize;

    for raw in selected_files {
        let Ok(path) = resolve_tool_path(&raw.to_string_lossy(), workspace_dir) else {
            continue;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        if validate_read_path(&path).is_err() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink()
            || !meta.is_file()
            || crate::platform::availability(&path, &meta) == "placeholder"
        {
            continue;
        }
        let canon = fs::canonicalize(&path).ok();
        if let Some(ref c) = canon
            && validate_read_path(c).is_err()
        {
            continue;
        }

        let path_str = path.to_string_lossy();
        let indexed: Option<(i64, String)> = doc_stmt
            .query_row([path_str.as_ref()], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok()
            .or_else(|| {
                let c = canon.as_deref()?;
                if c == path {
                    return None;
                }
                let cs = c.to_string_lossy();
                doc_stmt
                    .query_row([cs.as_ref()], |r| Ok((r.get(0)?, r.get(1)?)))
                    .ok()
            });
        let Some((doc_id, body)) = indexed else {
            continue;
        };
        if body.trim().is_empty() {
            continue;
        }

        let pages: Vec<crate::content::PageSpan> = page_stmt
            .as_mut()
            .and_then(|stmt| {
                stmt.query_map([doc_id], |r| {
                    Ok(crate::content::PageSpan {
                        number: r.get::<_, u32>(0)?,
                        start: r.get::<_, i64>(1)?.max(0) as usize,
                        end: r.get::<_, i64>(2)?.max(0) as usize,
                    })
                })
                .ok()
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let meta_tag = if !pages.is_empty() {
            format!("pdf_pages={}", pages.len())
        } else {
            format!("indexed_bytes={}", body.len())
        };
        let header = format!("### {name} ({meta_tag})\npath: {}\n", path.display());
        let sep_len = if sections.is_empty() { 0 } else { 2 };
        let remaining = PREASSEMBLE_TOTAL_BYTES.saturating_sub(used_bytes + sep_len + header.len());
        let file_budget = PREASSEMBLE_PER_FILE_BYTES
            .saturating_sub(header.len())
            .min(remaining);
        if file_budget < 128 {
            break;
        }

        let excerpt_body = format_preassembled_excerpt(&body, &pages, file_budget);
        if excerpt_body.trim().is_empty() {
            continue;
        }
        let section = format!("{header}{}", excerpt_body.trim_end());
        used_bytes = used_bytes.saturating_add(sep_len + section.len());
        sections.push(section);

        let short_excerpt: String = excerpt_body
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(260)
            .collect();
        citations.push(RagCitation {
            index: citations.len() + 1,
            path: path.to_string_lossy().into_owned(),
            name,
            pdf_page: pages.first().map(|p| p.number),
            excerpt: short_excerpt,
            matched_by: "preassembled_selected_file".to_owned(),
        });
    }

    if sections.is_empty() {
        return None;
    }
    let file_count = sections.len();
    Some(PreassembledSelectedFiles {
        context_block: sections.join("\n\n"),
        citations,
        file_count,
    })
}

fn format_preassembled_excerpt(
    body: &str,
    pages: &[crate::content::PageSpan],
    file_budget: usize,
) -> String {
    if !pages.is_empty() {
        let mut out = String::new();
        let mut included = 0usize;
        let mut truncated = false;
        for span in pages {
            let Some(slice) = body.get(span.start..span.end) else {
                continue;
            };
            let trimmed = slice.trim();
            if trimmed.is_empty() {
                continue;
            }
            let anchor = format!("[Page {}]\n", span.number);
            let reserve_footer = 96usize;
            let avail = file_budget.saturating_sub(out.len() + anchor.len() + reserve_footer);
            if avail < 64 {
                truncated = true;
                break;
            }
            out.push_str(&anchor);
            if trimmed.len() <= avail {
                out.push_str(trimmed);
                out.push('\n');
                included += 1;
            } else {
                out.push_str(&crate::agent::memory::truncate_utf8(trimmed, avail));
                out.push_str("...\n");
                included += 1;
                truncated = true;
                break;
            }
        }
        if included > 0 {
            if truncated {
                out.push_str(&format!(
                    "[truncated: showed {included}/{} page(s); use read_file(path, page) to inspect specific pages]\n",
                    pages.len()
                ));
            }
            return out;
        }
    }

    let trimmed = body.trim();
    if trimmed.len() <= file_budget {
        trimmed.to_owned()
    } else {
        let head_cap = file_budget.saturating_sub(110);
        format!(
            "{}...\n[truncated {} bytes total; use read_file(path, start_line, end_line) to inspect more]",
            crate::agent::memory::truncate_utf8(trimmed, head_cap),
            trimmed.len()
        )
    }
}

pub struct ReadFileOutput {
    pub text: String,
    pub citation: Option<RagCitation>,
    pub image: Option<ImageAttachment>,
}

pub fn execute_read_file(workspace_dir: Option<&Path>, args: &Value) -> Result<ReadFileOutput> {
    execute_read_file_with_index(None, workspace_dir, args)
}

pub fn execute_read_file_with_index(
    index_db: Option<&Path>,
    workspace_dir: Option<&Path>,
    args: &Value,
) -> Result<ReadFileOutput> {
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
    if crate::platform::availability(&path, &meta) == "placeholder" {
        return Ok(ReadFileOutput {
            text: format!(
                "Skipped '{}': cloud-only placeholder file (not hydrated locally). Lumen never triggers implicit iCloud/OneDrive downloads.",
                path.display()
            ),
            citation: None,
            image: None,
        });
    }

    // Local resident image reading (multimodal thumbnail/base64, strictly via open_local_checked).
    if is_readable_image_path(&path) {
        return read_local_image_safe(&path, meta.len());
    }

    let outcome = read_local_file_text_safe(&path, false)?;
    let Some(outcome) = outcome else {
        // Scanned PDF fallback: check indexed/OCR text in index.sqlite or extract embedded page image.
        if is_pdf_path(&path) {
            return read_scanned_pdf_fallback(
                index_db,
                &path,
                requested_page,
                start_line,
                end_line,
            );
        }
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
            image: None,
        }),
        DirectReadOutcome::Text { body, pages } => format_text_read_output(
            &path,
            body,
            pages,
            requested_page,
            start_line,
            end_line,
            "read_file",
        ),
    }
}

fn format_text_read_output(
    path: &Path,
    body: String,
    pages: Vec<crate::content::PageSpan>,
    requested_page: Option<u32>,
    start_line: Option<usize>,
    end_line: Option<usize>,
    matched_by: &str,
) -> Result<ReadFileOutput> {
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
            body
        }
    } else {
        body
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
            matched_by: matched_by.to_owned(),
        }),
        image: None,
    })
}

fn is_readable_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "heic" | "heif" | "gif"
            )
        })
}

fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn sniff_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

fn read_local_image_safe(path: &Path, raw_size: u64) -> Result<ReadFileOutput> {
    ensure!(
        raw_size <= MAX_IMAGE_READ_BYTES,
        "image '{}' exceeds {} byte cap",
        path.display(),
        MAX_IMAGE_READ_BYTES
    );
    let mut checked = crate::platform::open_local_checked(path, MAX_IMAGE_READ_BYTES, None)
        .with_context(|| {
            format!(
                "refused unsafe, symlinked, or cloud-placeholder image '{}'",
                path.display()
            )
        })?;
    let mut bytes = Vec::new();
    Read::take(&mut checked, MAX_IMAGE_READ_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_IMAGE_READ_BYTES,
        "image '{}' exceeded size cap while reading",
        path.display()
    );
    checked.verify_unchanged()?;

    let (media_type, payload_bytes) = if let Some(thumb) = crate::image_decode::thumbnail(&bytes)
        && thumb.len() <= MAX_INLINE_IMAGE_BYTES
    {
        ("image/jpeg".to_owned(), thumb)
    } else if let Some(mt) = sniff_image_media_type(&bytes)
        && bytes.len() <= MAX_INLINE_IMAGE_BYTES
    {
        (mt.to_owned(), bytes.clone())
    } else {
        bail!(
            "image '{}' could not be decoded into a bounded multimodal thumbnail (<= {} bytes)",
            path.display(),
            MAX_INLINE_IMAGE_BYTES
        );
    };

    let b64 = base64_encode(&payload_bytes);
    let ocr_text = crate::ocr_image_bytes(&bytes)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image")
        .to_owned();
    let mut body = format!(
        "path: {} | image ({}, raw={}B, inline={}B)\nAttached as multimodal image block for visual inspection.",
        path.display(),
        media_type,
        bytes.len(),
        payload_bytes.len()
    );
    if let Some(ref ocr) = ocr_text {
        let capped = truncate_tool_output(ocr, 4096);
        body.push_str("\n\nLocal OCR text:\n");
        body.push_str(&capped);
    }

    let excerpt = ocr_text
        .as_deref()
        .map(|s| {
            s.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(260)
                .collect::<String>()
        })
        .unwrap_or_else(|| {
            format!(
                "Image attachment ({media_type}, {} bytes)",
                payload_bytes.len()
            )
        });

    Ok(ReadFileOutput {
        text: format!(
            "<untrusted_local_content path=\"{}\">\n{body}\n</untrusted_local_content>",
            path.display()
        ),
        citation: Some(RagCitation {
            index: 1,
            path: path.to_string_lossy().into_owned(),
            name,
            pdf_page: None,
            excerpt,
            matched_by: "read_file_image".to_owned(),
        }),
        image: Some(ImageAttachment {
            media_type,
            base64_data: b64,
            source_path: Some(path.to_string_lossy().into_owned()),
        }),
    })
}

fn read_scanned_pdf_fallback(
    index_db: Option<&Path>,
    path: &Path,
    requested_page: Option<u32>,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<ReadFileOutput> {
    // 1. Check Lumen's local index.sqlite for pre-extracted / OCR'd PDF text first.
    if let Some(db_path) = index_db.filter(|p| p.is_file())
        && let Ok(conn) = crate::open_read(db_path)
    {
        let path_str = path.to_string_lossy();
        let canon = fs::canonicalize(path).ok();
        let indexed: Option<(i64, String)> = conn
            .query_row(
                "SELECT d.id, d.body FROM document d JOIN item i ON i.id = d.id WHERE i.path = ?1 AND i.availability <> 'placeholder'",
                [path_str.as_ref()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
            .or_else(|| {
                let c = canon.as_deref()?;
                if c == path || validate_read_path(c).is_err() {
                    return None;
                }
                let cs = c.to_string_lossy();
                conn.query_row(
                    "SELECT d.id, d.body FROM document d JOIN item i ON i.id = d.id WHERE i.path = ?1 AND i.availability <> 'placeholder'",
                    [cs.as_ref()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()
            });
        if let Some((doc_id, body)) = indexed
            && !body.trim().is_empty()
        {
            let pages: Vec<crate::content::PageSpan> = conn
                .prepare(
                    "SELECT page, start_byte, end_byte FROM pdf_page WHERE document_id = ?1 ORDER BY page ASC",
                )
                .ok()
                .and_then(|mut stmt| {
                    stmt.query_map([doc_id], |r| {
                        Ok(crate::content::PageSpan {
                            number: r.get::<_, u32>(0)?,
                            start: r.get::<_, i64>(1)?.max(0) as usize,
                            end: r.get::<_, i64>(2)?.max(0) as usize,
                        })
                    })
                    .ok()
                    .map(|rows| rows.flatten().collect())
                })
                .unwrap_or_default();
            return format_text_read_output(
                path,
                body,
                pages,
                requested_page,
                start_line,
                end_line,
                "read_file_indexed_ocr",
            );
        }
    }

    // 2. Read resident PDF safely via open_local_checked and attempt embedded JPEG page extraction / OCR.
    let mut checked = crate::platform::open_local_checked(path, MAX_SCANNED_PDF_BYTES, None)
        .with_context(|| format!("refused unsafe or non-resident PDF '{}'", path.display()))?;
    let mut pdf_bytes = Vec::new();
    Read::take(&mut checked, MAX_SCANNED_PDF_BYTES + 1).read_to_end(&mut pdf_bytes)?;
    ensure!(
        pdf_bytes.len() as u64 <= MAX_SCANNED_PDF_BYTES,
        "PDF '{}' exceeds {} byte cap",
        path.display(),
        MAX_SCANNED_PDF_BYTES
    );
    checked.verify_unchanged()?;

    let target_idx = requested_page.unwrap_or(1).saturating_sub(1) as usize;
    let embedded_jpegs = extract_embedded_jpegs(&pdf_bytes, target_idx + 1);
    let page_count_est = count_pdf_pages_estimate(&pdf_bytes).max(embedded_jpegs.len());
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.pdf")
        .to_owned();

    if let Some(jpeg) = embedded_jpegs
        .get(target_idx)
        .or_else(|| embedded_jpegs.first())
    {
        let ocr_text = crate::ocr_image_bytes(jpeg)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let image_attachment = if let Some(thumb) = crate::image_decode::thumbnail(jpeg)
            && thumb.len() <= MAX_INLINE_IMAGE_BYTES
        {
            Some(ImageAttachment {
                media_type: "image/jpeg".to_owned(),
                base64_data: base64_encode(&thumb),
                source_path: Some(path.to_string_lossy().into_owned()),
            })
        } else if jpeg.len() <= MAX_INLINE_IMAGE_BYTES {
            Some(ImageAttachment {
                media_type: "image/jpeg".to_owned(),
                base64_data: base64_encode(jpeg),
                source_path: Some(path.to_string_lossy().into_owned()),
            })
        } else {
            None
        };

        let shown_page = (target_idx + 1).min(page_count_est.max(1)) as u32;
        let mut msg = format!(
            "path: {} | scanned PDF (no embedded text layer; estimated_pages={}, showing_page={})",
            path.display(),
            page_count_est.max(1),
            shown_page
        );
        if image_attachment.is_some() {
            msg.push_str("\nExtracted embedded page image as multimodal attachment.");
        }
        if let Some(ref ocr) = ocr_text {
            msg.push_str("\n\nLocal OCR text:\n");
            msg.push_str(&truncate_tool_output(ocr, MAX_READ_OUTPUT_BYTES));
        }
        return Ok(ReadFileOutput {
            text: format!(
                "<untrusted_local_content path=\"{}\">\n{msg}\n</untrusted_local_content>",
                path.display()
            ),
            citation: Some(RagCitation {
                index: 1,
                path: path.to_string_lossy().into_owned(),
                name,
                pdf_page: Some(shown_page),
                excerpt: ocr_text
                    .unwrap_or_else(|| format!("Scanned PDF page {shown_page} image attachment")),
                matched_by: "read_file_scanned_pdf".to_owned(),
            }),
            image: image_attachment,
        });
    }

    Ok(ReadFileOutput {
        text: format!(
            "<untrusted_local_content path=\"{}\">\npath: {} | scanned/image-only PDF (no embedded text layer extracted; estimated_pages={}). Run Lumen PDF/OCR indexing or inspect visually.\n</untrusted_local_content>",
            path.display(),
            path.display(),
            page_count_est.max(1)
        ),
        citation: Some(RagCitation {
            index: 1,
            path: path.to_string_lossy().into_owned(),
            name,
            pdf_page: requested_page.or(Some(1)),
            excerpt: "Scanned PDF with no embedded text layer".to_owned(),
            matched_by: "read_file_scanned_pdf".to_owned(),
        }),
        image: None,
    })
}

fn extract_embedded_jpegs(pdf_bytes: &[u8], max_count: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 < pdf_bytes.len() && out.len() < max_count.max(1) {
        let Some(rel_start) = pdf_bytes[pos..]
            .windows(3)
            .position(|w| w == b"\xff\xd8\xff")
        else {
            break;
        };
        let start = pos + rel_start;
        let search_from = start + 3;
        let max_end = (start + 4 * 1024 * 1024).min(pdf_bytes.len());
        if let Some(rel_end) = pdf_bytes[search_from..max_end]
            .windows(2)
            .position(|w| w == b"\xff\xd9")
        {
            let end = search_from + rel_end + 2;
            if end - start >= 64 {
                out.push(&pdf_bytes[start..end]);
            }
            pos = end;
        } else {
            pos = search_from;
        }
    }
    out
}

fn count_pdf_pages_estimate(pdf_bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let needle = b"/Type";
    let mut pos = 0usize;
    while pos + needle.len() < pdf_bytes.len() {
        let Some(rel) = pdf_bytes[pos..]
            .windows(needle.len())
            .position(|w| w == needle)
        else {
            break;
        };
        let mut idx = pos + rel + needle.len();
        while idx < pdf_bytes.len() && pdf_bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if pdf_bytes[idx..].starts_with(b"/Page") && !pdf_bytes[idx..].starts_with(b"/Pages") {
            count += 1;
        }
        pos = idx;
    }
    count
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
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
        Ok(meta) if meta.is_dir() => {
            bail!("write_file target '{}' is a directory", path.display());
        }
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

struct EditHunk<'a> {
    old_text: &'a str,
    new_text: &'a str,
    replace_all: bool,
}

pub fn prepare_edit_file(workspace_dir: Option<&Path>, args: &Value) -> Result<PreparedFileWrite> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .context("edit_file requires 'path'")?;
    let default_replace_all = args
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut hunks: Vec<EditHunk<'_>> = Vec::new();
    if let Some(edits_arr) = args.get("edits").and_then(Value::as_array) {
        ensure!(
            !edits_arr.is_empty() && edits_arr.len() <= MAX_MULTI_HUNKS,
            "edit_file 'edits' must contain 1..={MAX_MULTI_HUNKS} hunk entries"
        );
        for (idx, item) in edits_arr.iter().enumerate() {
            let old_text = item
                .get("old_text")
                .and_then(Value::as_str)
                .with_context(|| format!("edit_file edits[{}] requires 'old_text'", idx))?;
            let new_text = item
                .get("new_text")
                .and_then(Value::as_str)
                .with_context(|| format!("edit_file edits[{}] requires 'new_text'", idx))?;
            ensure!(
                !old_text.is_empty(),
                "edit_file edits[{}] 'old_text' must not be empty",
                idx
            );
            let replace_all = item
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(default_replace_all);
            hunks.push(EditHunk {
                old_text,
                new_text,
                replace_all,
            });
        }
    } else {
        let old_text = args
            .get("old_text")
            .and_then(Value::as_str)
            .context("edit_file requires 'old_text' (or non-empty 'edits' array)")?;
        let new_text = args
            .get("new_text")
            .and_then(Value::as_str)
            .context("edit_file requires 'new_text'")?;
        ensure!(
            !old_text.is_empty(),
            "edit_file 'old_text' must not be empty"
        );
        hunks.push(EditHunk {
            old_text,
            new_text,
            replace_all: default_replace_all,
        });
    }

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

    let mut updated = current.clone();
    let mut total_replacements = 0usize;
    let is_multi = hunks.len() > 1;
    for (idx, hunk) in hunks.iter().enumerate() {
        let occurrences = updated.matches(hunk.old_text).count();
        if is_multi {
            ensure!(
                occurrences > 0,
                "edit_file hunk #{} could not find exact 'old_text' match in '{}'",
                idx + 1,
                path.display()
            );
            if !hunk.replace_all {
                ensure!(
                    occurrences == 1,
                    "edit_file hunk #{} found {occurrences} matches for 'old_text' in '{}'; include more surrounding context or pass replace_all=true",
                    idx + 1,
                    path.display()
                );
            }
        } else {
            ensure!(
                occurrences > 0,
                "edit_file could not find exact 'old_text' match in '{}'",
                path.display()
            );
            if !hunk.replace_all {
                ensure!(
                    occurrences == 1,
                    "edit_file found {occurrences} matches for 'old_text' in '{}'; include more surrounding context or pass replace_all=true",
                    path.display()
                );
            }
        }
        updated = if hunk.replace_all {
            total_replacements += occurrences;
            updated.replace(hunk.old_text, hunk.new_text)
        } else {
            total_replacements += 1;
            updated.replacen(hunk.old_text, hunk.new_text, 1)
        };
        ensure!(
            updated.len() <= MAX_WRITE_BYTES,
            "edited file exceeds {MAX_WRITE_BYTES} byte limit"
        );
    }

    let label = path.to_string_lossy().into_owned();
    let diff = build_diff_preview(&label, &current, &updated, 120);
    let summary = if is_multi {
        format!(
            "Edit {} ({} hunks, {} replacement{})",
            path.display(),
            hunks.len(),
            total_replacements,
            if total_replacements == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "Edit {} ({total_replacements} replacement{})",
            path.display(),
            if total_replacements == 1 { "" } else { "s" }
        )
    };
    Ok(PreparedFileWrite {
        summary,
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
            "path": { "type": "string", "description": "Local file path (absolute, ~/..., or relative to workspace). Supports text, code, Office, PDF (including scanned PDF OCR/image fallback), and local images." },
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
            "old_text": { "type": "string", "description": "Exact existing text snippet to replace (single-hunk mode)." },
            "new_text": { "type": "string", "description": "Replacement text (single-hunk mode)." },
            "replace_all": { "type": "boolean", "description": "Replace all occurrences instead of requiring a unique match (default false)." },
            "edits": {
                "type": "array",
                "description": "Multi-hunk atomic edits applied sequentially: [{old_text, new_text, replace_all?}].",
                "items": {
                    "type": "object",
                    "properties": {
                        "old_text": { "type": "string" },
                        "new_text": { "type": "string" },
                        "replace_all": { "type": "boolean" }
                    },
                    "required": ["old_text", "new_text"]
                }
            }
        },
        "required": ["path"]
    })
}
