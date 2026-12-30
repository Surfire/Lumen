//! Format-specific local document preview renderers backed by [`lumen_preview`].

#[cfg(windows)]
use super::MAX_ENCODED_IMAGE_BYTES;
use super::cloud::{
    is_path_cloud_placeholder_or_disallowed, is_zh_locale, l10n, localize_resident_reason,
    read_bytes_or_outcome,
};
use super::formats::{
    count_html_text_matches, decode_html_text, decode_utf8_text, extract_docx_html_cancellable,
    extract_query_needles, extract_rtf_text, highlight_text_to_html, parse_image_dimensions,
    read_zip_utf8_optional, sanitize_svg_with_dims, sniff_raster_image_mime, url_host,
};
#[cfg(windows)]
use super::pdf::win_native;
use super::registry::{
    LocalSiblingImageResolver, PreviewResourceRegistry, compute_image_viewport_height,
    generate_random_hex, wrap_and_register, wrap_and_register_with_media,
};
use super::{
    MAX_ARCHIVE_BYTES, MAX_DELIMITED_COLS, MAX_DELIMITED_ROWS, MAX_DOCUMENT_BYTES,
    MAX_DOCX_ENTRIES, MAX_DOCX_TOTAL_XML, MAX_FOLDER_PREVIEW_ENTRIES, MAX_HIGHLIGHT_MARKS,
    MAX_IMAGE_BYTES, MAX_LINK_FILE_BYTES, MAX_MEDIA_BYTES, MAX_PPTX_SLIDE_XML, MAX_PPTX_SLIDES,
    MAX_RTF_BYTES, MAX_SVG_BYTES, MAX_XML_DEPTH, MAX_ZIP_PREVIEW_ENTRIES, PreviewOutcome,
    is_render_cancelled,
};
use lumen_preview::{escape_html, excel_column_name, is_numeric_cell};
use lumen_win_foundation::shared::PREVIEW_ORIGIN;
use quick_xml::{escape::resolve_xml_entity, events::Event, reader::NsReader};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use zip::ZipArchive;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_text_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    is_code: bool,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "二进制或非 UTF-8 文件，无法作为文本预览",
                "Binary or non-UTF-8 file cannot be previewed as text",
            )
            .to_string(),
        };
    };

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;

    let badge = if ext.is_empty() {
        "TEXT".to_string()
    } else {
        ext.to_ascii_uppercase()
    };
    let line_unit = l10n(is_zh, "行", "lines");
    let header_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {} {}</span></div>",
        escape_html(title),
        escape_html(&badge),
        lines.len(),
        line_unit
    );

    let body_html = if is_code {
        let style = comment_style_for_ext(ext);
        let is_rust = ext == "rs";
        let mut in_block_comment = false;
        let mut out = String::with_capacity(normalized.len() + lines.len() * 64);
        out.push_str(&header_html);
        out.push_str("<pre class=\"lumen-code-view\"><code>");
        for line in &lines {
            out.push_str("<span class=\"lumen-code-line\">");
            out.push_str(&highlight_code_line_to_html(
                line,
                style,
                is_rust,
                &mut in_block_comment,
                &needles,
                &mut match_count,
                &mut active_set,
            ));
            out.push('\n');
            out.push_str("</span>");
        }
        out.push_str("</code></pre>");
        out
    } else {
        let highlighted =
            highlight_text_to_html(&normalized, &needles, &mut match_count, &mut active_set);
        format!("{header_html}<div class=\"lumen-plain-prose\">{highlighted}</div>")
    };

    let format_label = if ext.is_empty() {
        if is_code { "code" } else { "txt" }
    } else {
        ext
    };
    wrap_and_register(
        path_str,
        title,
        format_label,
        &body_html,
        if is_code {
            "lumen-mode-code"
        } else {
            "lumen-mode-plain"
        },
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn format_inert_link(inner_html: &str, raw_url: &str, title: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return inner_html.to_string();
    }
    if trimmed.starts_with('#') {
        let slug = trimmed.trim_start_matches('#');
        if !slug.is_empty()
            && slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return format!("<a href=\"#{}\">{inner_html}</a>", escape_html(slug));
        }
        return inner_html.to_string();
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect();
    let lower = cleaned.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        let title_attr = if title.is_empty() {
            String::new()
        } else {
            format!(" title=\"{}\"", escape_html(title))
        };
        return format!(
            "<span class=\"lumen-link\" data-lumen-url=\"{}\"{title_attr}>{inner_html}</span>",
            escape_html(trimmed)
        );
    }
    inner_html.to_string()
}

/// Self-closes HTML void elements (`meta`, `link`, `base`, `embed`, `input`) that
/// `lumen_preview::HTMLSanitizer` treats as container tags so an unclosed `<embed>`
/// or `<meta>` never causes the sanitizer to stop before the rest of the document.
fn self_close_dropped_void_tags(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    let mut last = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments verbatim
        if bytes[i..].starts_with(b"<!--") {
            if let Some(rel) = html[i + 4..].find("-->") {
                i = i + 4 + rel + 3;
            } else {
                break;
            }
            continue;
        }
        // Extract ASCII tag name after `<`
        let mut name_start = i + 1;
        while name_start < bytes.len() && bytes[name_start].is_ascii_whitespace() {
            name_start += 1;
        }
        let mut name_end = name_start;
        while name_end < bytes.len() && bytes[name_end].is_ascii_alphanumeric() {
            name_end += 1;
        }
        let tag_lower = html[name_start..name_end].to_ascii_lowercase();
        let is_void_dropped = matches!(
            tag_lower.as_str(),
            "meta" | "link" | "base" | "embed" | "input"
        );
        if is_void_dropped {
            // Find matching `>` outside quotes
            let mut j = name_end;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'>' {
                out.push_str(&html[last..i]);
                last = j + 1;
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&html[last..]);
    out
}

fn sanitize_html_offline(raw_html: &str, resolver: &mut LocalSiblingImageResolver<'_>) -> String {
    let pre = self_close_dropped_void_tags(raw_html);
    let sanitized_raw = lumen_preview::HTMLSanitizer::sanitize(&pre, false, |raw_src, _| {
        Some(resolver.resolve(raw_src))
    });
    neutralize_external_links(&sanitized_raw)
}

/// Converts any external `<a ... href="http(s)://...">` emitted by `lumen_preview::HTMLSanitizer`
/// into an inert non-navigating link carrying `data-lumen-url` (preserving `#anchor` links).
fn neutralize_external_links(sanitized: &str) -> String {
    let mut out = String::with_capacity(sanitized.len());
    let mut rest = sanitized;
    while let Some(a_idx) = rest.find("<a ") {
        out.push_str(&rest[..a_idx]);
        let after_a = &rest[a_idx..];
        let Some(gt_idx) = after_a.find('>') else {
            out.push_str(after_a);
            return out;
        };
        let tag = &after_a[..=gt_idx];
        if let Some(href_pos) = tag.find(" href=\"") {
            let val_start = href_pos + " href=\"".len();
            if let Some(val_end_rel) = tag[val_start..].find('"') {
                let val_end = val_start + val_end_rel;
                let href_val = &tag[val_start..val_end];
                if !href_val.starts_with('#') {
                    out.push_str(&tag[..href_pos]);
                    out.push_str(" class=\"lumen-link\" data-lumen-url=\"");
                    out.push_str(href_val);
                    out.push('"');
                    out.push_str(&tag[val_end + 1..]);
                    rest = &after_a[gt_idx + 1..];
                    continue;
                }
            }
        }
        out.push_str(tag);
        rest = &after_a[gt_idx + 1..];
    }
    out.push_str(rest);
    out
}

fn render_markdown_inlines_offline(
    inlines: &[lumen_preview::MarkdownInline],
    out: &mut String,
    resolver: &mut LocalSiblingImageResolver<'_>,
    is_zh: bool,
) {
    use lumen_preview::{MarkdownInline, ResolvedImageSource};
    for inline in inlines {
        match inline {
            MarkdownInline::Text(t) => out.push_str(&escape_html(t)),
            MarkdownInline::Code(c) => {
                out.push_str("<code>");
                out.push_str(&escape_html(c));
                out.push_str("</code>");
            }
            MarkdownInline::Emphasis(children) => {
                out.push_str("<em>");
                render_markdown_inlines_offline(children, out, resolver, is_zh);
                out.push_str("</em>");
            }
            MarkdownInline::Strong(children) => {
                out.push_str("<strong>");
                render_markdown_inlines_offline(children, out, resolver, is_zh);
                out.push_str("</strong>");
            }
            MarkdownInline::Strikethrough(children) => {
                out.push_str("<del>");
                render_markdown_inlines_offline(children, out, resolver, is_zh);
                out.push_str("</del>");
            }
            MarkdownInline::Link {
                href,
                title,
                children,
            } => {
                let mut inner = String::new();
                render_markdown_inlines_offline(children, &mut inner, resolver, is_zh);
                out.push_str(&format_inert_link(&inner, href, title));
            }
            MarkdownInline::Image { alt, url, title } => match resolver.resolve(url) {
                ResolvedImageSource::Local(safe_url) => {
                    out.push_str("<img src=\"");
                    out.push_str(&escape_html(&safe_url));
                    out.push_str("\" alt=\"");
                    out.push_str(&escape_html(alt));
                    out.push('"');
                    if !title.is_empty() {
                        out.push_str(" title=\"");
                        out.push_str(&escape_html(title));
                        out.push('"');
                    }
                    out.push('>');
                }
                ResolvedImageSource::Remote(remote_url) => {
                    let label = alt.trim();
                    let fallback = if label.is_empty() {
                        url_host(&remote_url).unwrap_or(l10n(is_zh, "远程图片", "Image"))
                    } else {
                        label
                    };
                    out.push_str("<span class=\"lumen-remote-badge\">");
                    out.push_str(&escape_html(fallback));
                    out.push_str("</span>");
                }
                ResolvedImageSource::BlockedCloud => {
                    let label = alt.trim();
                    let fallback = if label.is_empty() {
                        l10n(is_zh, "云端图片未下载", "Cloud image")
                    } else {
                        label
                    };
                    out.push_str("<span class=\"lumen-img-fallback\">");
                    out.push_str(&escape_html(fallback));
                    out.push_str("</span>");
                }
                ResolvedImageSource::Invalid => {
                    if !alt.is_empty() {
                        out.push_str("<span class=\"lumen-img-fallback\">");
                        out.push_str(&escape_html(alt));
                        out.push_str("</span>");
                    }
                }
            },
            MarkdownInline::SoftBreak => out.push('\n'),
            MarkdownInline::HardBreak => out.push_str("<br>"),
            MarkdownInline::RawHtml(h) => {
                out.push_str(&sanitize_html_offline(h, resolver));
            }
        }
    }
}

fn render_markdown_blocks_offline(
    blocks: &[lumen_preview::MarkdownBlock],
    out: &mut String,
    resolver: &mut LocalSiblingImageResolver<'_>,
    is_zh: bool,
) {
    use lumen_preview::{MarkdownBlock, TableAlign};
    for block in blocks {
        match block {
            MarkdownBlock::Heading {
                level,
                slug,
                inlines,
            } => {
                out.push_str(&format!("<h{level} id=\"{}\">", escape_html(slug)));
                render_markdown_inlines_offline(inlines, out, resolver, is_zh);
                out.push_str(&format!("</h{level}>\n"));
            }
            MarkdownBlock::Paragraph { inlines } => {
                out.push_str("<p>");
                render_markdown_inlines_offline(inlines, out, resolver, is_zh);
                out.push_str("</p>\n");
            }
            MarkdownBlock::FencedCode { language, code, .. } => {
                if language.is_empty() {
                    out.push_str("<pre><code>");
                } else {
                    out.push_str(&format!(
                        "<pre><code class=\"language-{}\">",
                        escape_html(language)
                    ));
                }
                out.push_str(&escape_html(code));
                out.push_str("</code></pre>\n");
            }
            MarkdownBlock::BlockQuote { blocks } => {
                out.push_str("<blockquote>");
                render_markdown_blocks_offline(blocks, out, resolver, is_zh);
                out.push_str("</blockquote>\n");
            }
            MarkdownBlock::List {
                ordered,
                start,
                items,
            } => {
                let tag = if *ordered { "ol" } else { "ul" };
                if *ordered && *start != 1 {
                    out.push_str(&format!("<{tag} start=\"{start}\">\n"));
                } else {
                    out.push_str(&format!("<{tag}>\n"));
                }
                for item in items {
                    out.push_str("<li>");
                    if let Some(checked) = item.task_checked {
                        if checked {
                            out.push_str("<span class=\"lumen-task lumen-task-done\">✓</span>");
                        } else {
                            out.push_str("<span class=\"lumen-task\"></span>");
                        }
                    }
                    render_markdown_inlines_offline(&item.inlines, out, resolver, is_zh);
                    render_markdown_blocks_offline(&item.nested, out, resolver, is_zh);
                    out.push_str("</li>\n");
                }
                out.push_str(&format!("</{tag}>\n"));
            }
            MarkdownBlock::Table {
                headers,
                alignments,
                rows,
            } => {
                let col_count = headers.len().max(alignments.len());
                let align_attr = |c: usize| -> &'static str {
                    match alignments.get(c).copied().unwrap_or(TableAlign::None) {
                        TableAlign::None => "",
                        TableAlign::Left => " class=\"lumen-align-left\"",
                        TableAlign::Center => " class=\"lumen-align-center\"",
                        TableAlign::Right => " class=\"lumen-align-right\"",
                    }
                };
                out.push_str("<div class=\"lumen-table-wrap\"><table><thead><tr>");
                for c in 0..col_count {
                    out.push_str(&format!("<th{}>", align_attr(c)));
                    if let Some(cell) = headers.get(c) {
                        render_markdown_inlines_offline(cell, out, resolver, is_zh);
                    }
                    out.push_str("</th>");
                }
                out.push_str("</tr></thead><tbody>");
                for row in rows {
                    out.push_str("<tr>");
                    for c in 0..col_count {
                        out.push_str(&format!("<td{}>", align_attr(c)));
                        if let Some(cell) = row.get(c) {
                            render_markdown_inlines_offline(cell, out, resolver, is_zh);
                        }
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</tbody></table></div>\n");
            }
            MarkdownBlock::ThematicBreak => out.push_str("<hr>\n"),
            MarkdownBlock::RawHtml { sanitized_html } => {
                out.push_str(&sanitize_html_offline(sanitized_html, resolver));
                out.push('\n');
            }
            MarkdownBlock::Details {
                open,
                summary,
                blocks,
            } => {
                if *open {
                    out.push_str("<details open>\n");
                } else {
                    out.push_str("<details>\n");
                }
                if let Some(sum) = summary {
                    out.push_str("<summary>");
                    render_markdown_inlines_offline(sum, out, resolver, is_zh);
                    out.push_str("</summary>\n");
                }
                render_markdown_blocks_offline(blocks, out, resolver, is_zh);
                out.push_str("</details>\n");
            }
        }
    }
}

pub(super) fn render_markdown_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "Markdown 文件不是有效的 UTF-8 编码",
                "Markdown file is not valid UTF-8",
            )
            .to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut resolver = LocalSiblingImageResolver::new(base_dir, registry);
    let doc = lumen_preview::MarkdownParser::new().parse(&text);
    let mut rendered = String::with_capacity(text.len());
    render_markdown_blocks_offline(&doc.blocks, &mut rendered, &mut resolver, is_zh);
    let body_html = format!("<article class=\"lumen-markdown\">{rendered}</article>");
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&body_html, &needles);

    wrap_and_register(
        path_str,
        title,
        "md",
        &body_html,
        "lumen-mode-markdown",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}

pub(super) fn render_html_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_html) = decode_html_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "HTML 文档为空或无法解码",
                "Empty or undecodable HTML document",
            )
            .to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut resolver = LocalSiblingImageResolver::new(base_dir, registry);
    let sanitized = sanitize_html_offline(&raw_html, &mut resolver);
    let body_html = format!("<div class=\"lumen-html-doc\">{sanitized}</div>");
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&body_html, &needles);

    wrap_and_register(
        path_str,
        title,
        "html",
        &body_html,
        "lumen-mode-html",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}
#[allow(clippy::too_many_arguments)]
pub(super) fn render_delimited_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    delimiter: char,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "表格文本文件不是有效的 UTF-8 编码",
                "Delimited file is not valid UTF-8",
            )
            .to_string(),
        };
    };
    let table =
        lumen_preview::parse_delimited(&text, delimiter, MAX_DELIMITED_ROWS, MAX_DELIMITED_COLS);
    let (rows, truncated) = (table.rows, table.truncated);
    if rows.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "表格文件为空，没有可显示的行",
                "Delimited file has no rows",
            )
            .to_string(),
        };
    }

    let col_count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut html = String::from(
        "<div class=\"lumen-sheet-shell\"><div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>",
    );
    let header_row = &rows[0];
    for c in 0..col_count {
        let label = header_row
            .get(c)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| excel_column_name(c));
        html.push_str("<th>");
        html.push_str(&escape_html(&label));
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for (idx, row) in rows.iter().skip(1).enumerate() {
        html.push_str("<tr><td class=\"lumen-row-num\">");
        html.push_str(&(idx + 1).to_string());
        html.push_str("</td>");
        for c in 0..col_count {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            if is_numeric_cell(cell) {
                html.push_str("<td class=\"lumen-num\">");
            } else {
                html.push_str("<td>");
            }
            html.push_str(&escape_html(cell));
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div>");
    if truncated {
        let note = if is_zh {
            format!("预览已截断（最多显示 {MAX_DELIMITED_ROWS} 行 / {MAX_DELIMITED_COLS} 列）。")
        } else {
            format!(
                "Preview truncated at {MAX_DELIMITED_ROWS} rows / {MAX_DELIMITED_COLS} columns."
            )
        };
        html.push_str(&format!("<div class=\"lumen-truncated-note\">{note}</div>"));
    }
    html.push_str("</div>");

    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&html, &needles);

    wrap_and_register(
        path_str,
        title,
        ext,
        &html,
        "lumen-mode-spreadsheet",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        480,
        locale,
        registry,
    )
}

pub(super) fn render_xlsx_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    locale: &str,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Ok(decoded) = lumen_preview::extract_xlsx_preview_model(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "无法解析 .xlsx 工作簿",
                "Could not decode .xlsx workbook",
            )
            .to_string(),
        };
    };
    if decoded.sheets.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "工作簿不包含任何工作表",
                "Workbook contains no worksheets",
            )
            .to_string(),
        };
    }

    let active_sheet = sheet_index.min(decoded.sheets.len() - 1);
    let sheet_names: Vec<String> = decoded.sheets.iter().map(|s| s.name.clone()).collect();

    let mut html = String::with_capacity(4096);
    html.push_str("<div class=\"lumen-sheet-shell\">");
    html.push_str("<div class=\"lumen-sheet-tabs\" role=\"tablist\">");
    for (idx, sheet) in decoded.sheets.iter().enumerate() {
        let active = if idx == active_sheet {
            " is-active"
        } else {
            ""
        };
        let selected = if idx == active_sheet { "true" } else { "false" };
        html.push_str(&format!(
            "<button type=\"button\" class=\"lumen-sheet-tab{active}\" role=\"tab\" aria-selected=\"{selected}\" data-sheet-idx=\"{idx}\" data-sheet-name=\"{}\">{}</button>",
            escape_html(&sheet.name),
            escape_html(&sheet.name)
        ));
    }
    html.push_str("</div>");

    let empty_sheet_label = l10n(is_zh, "空白工作表", "Empty sheet");
    let truncated_note = l10n(
        is_zh,
        "大型工作簿预览已截断，以保持即时渲染响应。",
        "Large workbook preview truncated to keep rendering instant.",
    );

    for (idx, sheet) in decoded.sheets.iter().enumerate() {
        let active = if idx == active_sheet {
            " is-active"
        } else {
            ""
        };
        html.push_str(&format!(
            "<section class=\"lumen-sheet-panel{active}\" data-sheet-idx=\"{idx}\" data-sheet-name=\"{}\">",
            escape_html(&sheet.name)
        ));
        if sheet.rows.is_empty() {
            html.push_str(&format!(
                "<div class=\"lumen-sheet-empty\">{empty_sheet_label}</div>"
            ));
        } else {
            let col_count = sheet.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            html.push_str("<div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>");
            for c in 0..col_count {
                html.push_str("<th>");
                html.push_str(&excel_column_name(c));
                html.push_str("</th>");
            }
            html.push_str("</tr></thead><tbody>");
            for (r_idx, row) in sheet.rows.iter().enumerate() {
                if r_idx == 0 {
                    html.push_str(
                        "<tr class=\"lumen-first-row\"><td class=\"lumen-row-num\">1</td>",
                    );
                } else {
                    html.push_str(&format!(
                        "<tr><td class=\"lumen-row-num\">{}</td>",
                        r_idx + 1
                    ));
                }
                for c in 0..col_count {
                    let cell = row.get(c).map(String::as_str).unwrap_or("");
                    if is_numeric_cell(cell) {
                        html.push_str("<td class=\"lumen-num\">");
                    } else {
                        html.push_str("<td>");
                    }
                    html.push_str(&escape_html(cell));
                    html.push_str("</td>");
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table></div>");
        }
        if sheet.truncated {
            html.push_str(&format!(
                "<div class=\"lumen-truncated-note\">{truncated_note}</div>"
            ));
        }
        html.push_str("</section>");
    }
    html.push_str("</div>");

    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&html, &needles);

    wrap_and_register(
        path_str,
        title,
        "xlsx",
        &html,
        "lumen-mode-spreadsheet",
        "",
        query,
        Some(match_count),
        sheet_names,
        active_sheet,
        0,
        0,
        500,
        locale,
        registry,
    )
}
pub(super) fn render_docx_preview_cancellable(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return Some(*outcome),
    };
    if is_render_cancelled(cancel) {
        return None;
    }

    let body_inner = match extract_docx_html_cancellable(&bytes, is_zh, registry, cancel) {
        Ok(html) if !html.trim().is_empty() => html,
        Ok(_) => {
            return Some(PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "DOCX 文档没有可显示的文本内容",
                    "DOCX document has no visible content",
                )
                .to_string(),
            });
        }
        Err(err) if err == "__cancelled__" => return None,
        Err(err) => {
            return Some(PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .docx 文档: {err}")
                } else {
                    format!("Could not decode .docx archive: {err}")
                },
            });
        }
    };
    if is_render_cancelled(cancel) {
        return None;
    }

    let wrapped_body = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">{body_inner}</div></div>"
    );
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&wrapped_body, &needles);

    Some(wrap_and_register(
        path_str,
        title,
        "docx",
        &wrapped_body,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        500,
        locale,
        registry,
    ))
}

pub(super) fn render_image_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_IMAGE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(mime) = sniff_raster_image_mime(&bytes, Some(ext)) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "不支持或已损坏的图片文件",
                "Unsupported or corrupted image file",
            )
            .to_string(),
        };
    };

    #[cfg(windows)]
    let prepared: Option<(u32, u32, &'static str, Vec<u8>)> =
        match win_native::process_image_with_wic(&bytes, mime) {
            Some(res) => Some(res),
            None => {
                // Header-only synthetic images or web-native formats <= 2 MiB fall back cleanly.
                if bytes.len() <= MAX_ENCODED_IMAGE_BYTES
                    && !matches!(mime, "image/heic" | "image/heif")
                {
                    parse_image_dimensions(&bytes).map(|(w, h)| (w, h, mime, bytes))
                } else {
                    None
                }
            }
        };

    #[cfg(not(windows))]
    let prepared: Option<(u32, u32, &'static str, Vec<u8>)> =
        parse_image_dimensions(&bytes).map(|(w, h)| (w, h, mime, bytes));

    let Some((width, height, out_mime, out_bytes)) = prepared else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "无法解析图片尺寸或解码图像",
                "Could not decode image dimensions",
            )
            .to_string(),
        };
    };

    let img_token = format!("img-{}", generate_random_hex(12));
    registry.insert(img_token.clone(), out_mime.to_string(), out_bytes);
    let img_src = format!("{PREVIEW_ORIGIN}/preview/{img_token}");
    let viewport_height = compute_image_viewport_height(width, height);

    let body_html = format!(
        "<div class=\"lumen-image-stage\">\
        <img class=\"lumen-image-fit\" src=\"{}\" alt=\"{}\">\
        <div class=\"lumen-image-meta\">{} × {} px</div>\
        </div>",
        escape_html(&img_src),
        escape_html(title),
        width,
        height
    );

    wrap_and_register(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-image",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        0,
        0,
        viewport_height,
        locale,
        registry,
    )
}

pub(super) fn render_svg_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_SVG_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_svg) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "SVG 文件不是有效的 UTF-8 编码",
                "SVG file is not valid UTF-8",
            )
            .to_string(),
        };
    };
    let Some((sanitized_svg, dims)) = sanitize_svg_with_dims(&raw_svg) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "SVG 文档无效或无法安全净化",
                "SVG document is invalid or could not be sanitized",
            )
            .to_string(),
        };
    };

    let img_token = format!("img-{}", generate_random_hex(12));
    registry.insert(
        img_token.clone(),
        "image/svg+xml; charset=utf-8".to_string(),
        sanitized_svg.into_bytes(),
    );
    let img_src = format!("{PREVIEW_ORIGIN}/preview/{img_token}");
    let (viewport_height, meta_label) = match dims {
        Some((w, h)) => (
            compute_image_viewport_height(w, h),
            format!("SVG · {w} × {h}"),
        ),
        None => (420, "SVG".to_string()),
    };

    let body_html = format!(
        "<div class=\"lumen-image-stage\">\
        <img class=\"lumen-image-fit\" src=\"{}\" alt=\"{}\">\
        <div class=\"lumen-image-meta\">{meta_label}</div>\
        </div>",
        escape_html(&img_src),
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "svg",
        &body_html,
        "lumen-mode-image",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        0,
        0,
        viewport_height,
        locale,
        registry,
    )
}

pub(super) fn render_rtf_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_RTF_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let text = match extract_rtf_text(&bytes) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "RTF 文档没有可显示的文本内容",
                    "RTF document has no visible content",
                )
                .to_string(),
            };
        }
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .rtf 文档: {err}")
                } else {
                    format!("Could not decode .rtf document: {err}")
                },
            };
        }
    };

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let line_count = normalized.lines().count().max(1);
    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;
    let highlighted =
        highlight_text_to_html(&normalized, &needles, &mut match_count, &mut active_set);
    let line_unit = l10n(is_zh, "行", "lines");
    let body_html = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\
        <div class=\"lumen-pdf-header\"><span class=\"lumen-remote-badge\">RTF</span>\
        <span class=\"lumen-file-meta\">{line_count} {line_unit}</span></div>\
        <h2 class=\"lumen-pdf-title\">{}</h2>\
        <div class=\"lumen-rtf-body\">{highlighted}</div>\
        </div></div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "rtf",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        480,
        locale,
        registry,
    )
}

// MARK: - QuickLook Extended Renderers (Syntax, PPTX, Links, Folder, ZIP, Media)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyntaxKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommentStyle {
    SlashAndBlock,
    Hash,
    DoubleDash,
    Semicolon,
    None,
}

fn comment_style_for_ext(ext: &str) -> CommentStyle {
    match ext {
        "rs" | "swift" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "c" | "h" | "cc" | "cpp"
        | "cxx" | "hpp" | "go" | "java" | "kt" | "kts" | "cs" | "php" | "css" | "scss" | "less"
        | "jsonc" | "scala" | "groovy" | "dart" | "zig" | "proto" => CommentStyle::SlashAndBlock,
        "py" | "sh" | "bash" | "zsh" | "rb" | "pl" | "pm" | "r" | "yaml" | "yml" | "toml"
        | "ini" | "cfg" | "conf" | "ps1" | "nix" | "tf" | "tfvars" | "hcl" | "jl" | "nim"
        | "cmake" | "gitignore" | "dockerignore" | "editorconfig" | "env" | "properties" => {
            CommentStyle::Hash
        }
        "sql" | "lua" | "hs" | "elm" => CommentStyle::DoubleDash,
        "clj" | "cljs" | "asm" => CommentStyle::Semicolon,
        _ => CommentStyle::None,
    }
}

fn is_syntax_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "let"
            | "mut"
            | "const"
            | "pub"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "if"
            | "else"
            | "elif"
            | "match"
            | "return"
            | "break"
            | "continue"
            | "async"
            | "await"
            | "use"
            | "mod"
            | "crate"
            | "self"
            | "Self"
            | "super"
            | "type"
            | "where"
            | "unsafe"
            | "extern"
            | "function"
            | "var"
            | "class"
            | "interface"
            | "export"
            | "import"
            | "from"
            | "default"
            | "switch"
            | "case"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "def"
            | "except"
            | "raise"
            | "with"
            | "as"
            | "pass"
            | "yield"
            | "lambda"
            | "None"
            | "True"
            | "False"
            | "true"
            | "false"
            | "null"
            | "nil"
            | "undefined"
            | "func"
            | "package"
            | "defer"
            | "go"
            | "chan"
            | "select"
            | "guard"
            | "protocol"
            | "extension"
            | "private"
            | "public"
            | "internal"
            | "static"
            | "final"
            | "void"
            | "bool"
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "INSERT"
            | "UPDATE"
            | "DELETE"
            | "JOIN"
            | "CREATE"
            | "TABLE"
            | "AND"
            | "OR"
            | "NOT"
            | "NULL"
    )
}

fn push_syntax_token(
    tokens: &mut Vec<(usize, usize, SyntaxKind)>,
    start: usize,
    end: usize,
    kind: SyntaxKind,
) {
    if start >= end {
        return;
    }
    if kind == SyntaxKind::Plain
        && let Some(last) = tokens.last_mut()
        && last.2 == SyntaxKind::Plain
        && last.1 == start
    {
        last.1 = end;
        return;
    }
    tokens.push((start, end, kind));
}

fn scan_quoted_string(line: &str, start: usize, quote: u8) -> usize {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    bytes.len()
}

fn rust_char_literal_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'\\' {
        i += 1;
        if i >= bytes.len() {
            return None;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        while i < bytes.len() && i - start <= 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i].is_ascii_whitespace() {
                return None;
            }
            i += line[i..].chars().next().map_or(1, char::len_utf8);
        }
        None
    } else {
        let ch_len = line[i..].chars().next()?.len_utf8();
        let after = i + ch_len;
        (bytes.get(after) == Some(&b'\'')).then_some(after + 1)
    }
}

fn tokenize_code_line(
    line: &str,
    style: CommentStyle,
    is_rust: bool,
    in_block_comment: &mut bool,
) -> Vec<(usize, usize, SyntaxKind)> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if *in_block_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                push_syntax_token(&mut tokens, i, end, SyntaxKind::Comment);
                *in_block_comment = false;
                i = end;
                continue;
            }
            push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
            break;
        }

        if style == CommentStyle::SlashAndBlock {
            if line[i..].starts_with("//") {
                push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
                break;
            }
            if line[i..].starts_with("/*") {
                if let Some(rel) = line[i + 2..].find("*/") {
                    let end = i + 2 + rel + 2;
                    push_syntax_token(&mut tokens, i, end, SyntaxKind::Comment);
                    i = end;
                } else {
                    push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
                    *in_block_comment = true;
                    break;
                }
                continue;
            }
        } else if (style == CommentStyle::Hash && bytes[i] == b'#')
            || (style == CommentStyle::DoubleDash && line[i..].starts_with("--"))
            || (style == CommentStyle::Semicolon && bytes[i] == b';')
        {
            push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
            break;
        }

        if bytes[i] == b'"' || bytes[i] == b'`' {
            let end = scan_quoted_string(line, i, bytes[i]);
            push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
            i = end;
            continue;
        }

        if bytes[i] == b'\'' {
            if is_rust {
                if let Some(end) = rust_char_literal_end(line, i) {
                    push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
                    i = end;
                    continue;
                }
            } else {
                let end = scan_quoted_string(line, i, b'\'');
                push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
                i = end;
                continue;
            }
        }

        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && bytes[i].is_ascii_digit() {
            let mut end = i + 1;
            if bytes[i] == b'0'
                && matches!(
                    bytes.get(end),
                    Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
                )
            {
                end += 1;
                while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b'_') {
                    end += 1;
                }
            } else {
                while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                    end += 1;
                }
                if bytes.get(end) == Some(&b'.')
                    && bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
                {
                    end += 1;
                    while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                        end += 1;
                    }
                }
                if matches!(bytes.get(end), Some(b'e' | b'E')) {
                    let mut exp = end + 1;
                    if matches!(bytes.get(exp), Some(b'+' | b'-')) {
                        exp += 1;
                    }
                    if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                        end = exp;
                        while end < bytes.len()
                            && (bytes[end].is_ascii_digit() || bytes[end] == b'_')
                        {
                            end += 1;
                        }
                    }
                }
            }
            push_syntax_token(&mut tokens, i, end, SyntaxKind::Number);
            i = end;
            continue;
        }

        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let kind = if is_syntax_keyword(&line[i..end]) {
                SyntaxKind::Keyword
            } else {
                SyntaxKind::Plain
            };
            push_syntax_token(&mut tokens, i, end, kind);
            i = end;
            continue;
        }

        let step = line[i..].chars().next().map_or(1, char::len_utf8);
        push_syntax_token(&mut tokens, i, i + step, SyntaxKind::Plain);
        i += step;
    }

    tokens
}

fn find_highlight_ranges(
    text: &str,
    needles: &[String],
    remaining_marks: usize,
) -> Vec<(usize, usize)> {
    if needles.is_empty() || remaining_marks == 0 {
        return Vec::new();
    }
    let lower = text.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for needle in needles {
        let nl = needle.to_lowercase();
        if nl.is_empty() {
            continue;
        }
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(&nl) {
            let start = pos + rel;
            let end = start + nl.len();
            if text.is_char_boundary(start)
                && text.is_char_boundary(end)
                && !ranges.iter().any(|&(s, e)| start < e && end > s)
            {
                ranges.push((start, end));
            }
            pos = end;
        }
    }
    ranges.sort_by_key(|r| r.0);
    if ranges.len() > remaining_marks {
        ranges.truncate(remaining_marks);
    }
    ranges
}

fn emit_syntax_tokens_slice(
    out: &mut String,
    line: &str,
    slice_start: usize,
    slice_end: usize,
    tokens: &[(usize, usize, SyntaxKind)],
) {
    if slice_start >= slice_end {
        return;
    }
    for &(tok_s, tok_e, kind) in tokens {
        if tok_e <= slice_start {
            continue;
        }
        if tok_s >= slice_end {
            break;
        }
        let s = tok_s.max(slice_start);
        let e = tok_e.min(slice_end);
        if s >= e {
            continue;
        }
        let escaped = escape_html(&line[s..e]);
        match kind {
            SyntaxKind::Plain => out.push_str(&escaped),
            SyntaxKind::Keyword => {
                out.push_str("<span class=\"lumen-tok-kw\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::String => {
                out.push_str("<span class=\"lumen-tok-str\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::Comment => {
                out.push_str("<span class=\"lumen-tok-cmt\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::Number => {
                out.push_str("<span class=\"lumen-tok-num\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
        }
    }
}

fn highlight_code_line_to_html(
    line: &str,
    style: CommentStyle,
    is_rust: bool,
    in_block_comment: &mut bool,
    needles: &[String],
    match_count: &mut usize,
    active_set: &mut bool,
) -> String {
    let tokens = tokenize_code_line(line, style, is_rust, in_block_comment);
    let remaining = MAX_HIGHLIGHT_MARKS.saturating_sub(*match_count);
    let ranges = find_highlight_ranges(line, needles, remaining);
    let mut out = String::with_capacity(line.len() + tokens.len() * 24 + ranges.len() * 32);

    if ranges.is_empty() {
        emit_syntax_tokens_slice(&mut out, line, 0, line.len(), &tokens);
        return out;
    }

    let mut cursor = 0usize;
    for (start, end) in ranges {
        if *match_count >= MAX_HIGHLIGHT_MARKS {
            break;
        }
        if start > cursor {
            emit_syntax_tokens_slice(&mut out, line, cursor, start, &tokens);
        }
        let cls = if !*active_set {
            *active_set = true;
            "lumen-hit lumen-hit-active"
        } else {
            "lumen-hit"
        };
        out.push_str("<mark class=\"");
        out.push_str(cls);
        out.push_str("\">");
        emit_syntax_tokens_slice(&mut out, line, start, end, &tokens);
        out.push_str("</mark>");
        *match_count += 1;
        cursor = end;
    }
    if cursor < line.len() {
        emit_syntax_tokens_slice(&mut out, line, cursor, line.len(), &tokens);
    }
    out
}

fn parse_pptx_slide_number(name: &str) -> Option<u32> {
    let inner = name
        .strip_prefix("ppt/slides/slide")?
        .strip_suffix(".xml")?;
    if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    inner.parse::<u32>().ok()
}

fn push_xml_general_ref(
    out: &mut String,
    reference: quick_xml::events::BytesRef<'_>,
) -> Result<(), String> {
    if let Some(ch) = reference
        .resolve_char_ref()
        .map_err(|e| format!("invalid XML char ref: {e}"))?
    {
        out.push(ch);
    } else {
        let name = reference.into_inner();
        if let Some(resolved) = resolve_xml_entity(&name) {
            out.push_str(resolved);
        }
    }
    Ok(())
}

fn extract_pptx_slide_paragraphs(xml: &str) -> Result<Vec<String>, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0usize;
    let mut in_paragraph = false;
    let mut in_text = false;
    let mut current_para = String::new();
    let mut paragraphs = Vec::new();

    loop {
        let (_, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("invalid slide xml: {e}"))?;
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("slide XML depth limit exceeded".to_string());
                }
                match node.local_name().as_ref() {
                    "p" => {
                        in_paragraph = true;
                        current_para.clear();
                    }
                    "t" if in_paragraph => {
                        in_text = true;
                    }
                    "br" if in_paragraph => {
                        current_para.push('\n');
                    }
                    _ => {}
                }
            }
            Event::End(node) => {
                depth = depth.saturating_sub(1);
                match node.local_name().as_ref() {
                    "t" => in_text = false,
                    "p" => {
                        in_paragraph = false;
                        in_text = false;
                        let trimmed = current_para.trim();
                        if !trimmed.is_empty() {
                            paragraphs.push(trimmed.to_string());
                        }
                        current_para.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(text) if in_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::GeneralRef(entity) if in_text => {
                push_xml_general_ref(&mut current_para, entity)?;
            }
            Event::DocType(_) => return Err("XML DOCTYPE is not allowed".to_string()),
            Event::Eof => break,
            _ => {}
        }
    }

    Ok(paragraphs)
}

pub(super) fn render_pptx_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let mut archive = match ZipArchive::new(Cursor::new(&bytes)) {
        Ok(a) => a,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .pptx 压缩包: {err}")
                } else {
                    format!("Could not decode .pptx archive: {err}")
                },
            };
        }
    };
    if archive.len() > MAX_DOCX_ENTRIES {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "PPTX 包含过多条目，无法安全预览",
                "PPTX contains too many entries to preview safely",
            )
            .to_string(),
        };
    }

    let mut slide_entries: Vec<(u32, String)> = (0..archive.len())
        .filter_map(|idx| {
            archive
                .name_for_index(idx)
                .and_then(|r| r.ok())
                .map(|s| s.into_owned())
        })
        .filter_map(|name| parse_pptx_slide_number(&name).map(|num| (num, name)))
        .collect();
    slide_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let total_slides = slide_entries.len();
    if total_slides == 0 {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "PPTX 文档未包含可预览的幻灯片",
                "PPTX document contains no slides to preview",
            )
            .to_string(),
        };
    }

    let truncated = total_slides > MAX_PPTX_SLIDES;
    let mut remaining_xml = MAX_DOCX_TOTAL_XML;
    let mut slides_html = String::new();
    for (num, entry_name) in slide_entries.into_iter().take(MAX_PPTX_SLIDES) {
        let xml = match read_zip_utf8_optional(
            &mut archive,
            &entry_name,
            MAX_PPTX_SLIDE_XML,
            &mut remaining_xml,
        ) {
            Ok(Some(xml)) => xml,
            Ok(None) => continue,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法读取幻灯片 {num}: {err}")
                    } else {
                        format!("Could not decode slide {num}: {err}")
                    },
                };
            }
        };
        let paragraphs = match extract_pptx_slide_paragraphs(&xml) {
            Ok(p) => p,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法解析幻灯片 {num}: {err}")
                    } else {
                        format!("Could not parse slide {num}: {err}")
                    },
                };
            }
        };
        let slide_label = if is_zh {
            format!("第 {num} 页")
        } else {
            format!("Slide {num}")
        };
        slides_html.push_str("<section class=\"lumen-pptx-slide\">");
        slides_html.push_str("<div class=\"lumen-pptx-slide-head\">");
        slides_html.push_str(&escape_html(&slide_label));
        slides_html.push_str("</div><div class=\"lumen-pptx-slide-body\">");
        if paragraphs.is_empty() {
            slides_html.push_str("<p class=\"lumen-pptx-empty\">");
            slides_html.push_str(l10n(
                is_zh,
                "（空白幻灯片或纯图形）",
                "(Blank slide or visual-only content)",
            ));
            slides_html.push_str("</p>");
        } else {
            for para in paragraphs {
                slides_html.push_str("<p>");
                let escaped = escape_html(&para).replace('\n', "<br>");
                slides_html.push_str(&escaped);
                slides_html.push_str("</p>");
            }
        }
        slides_html.push_str("</div></section>");
    }

    let truncation_note = if truncated {
        let msg = if is_zh {
            format!("仅显示前 {MAX_PPTX_SLIDES} 页幻灯片（共 {total_slides} 页）")
        } else {
            format!("Showing first {MAX_PPTX_SLIDES} of {total_slides} slides")
        };
        format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&msg)
        )
    } else {
        String::new()
    };

    let slide_unit = l10n(is_zh, "页幻灯片", "slides");
    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">PPTX · {total_slides} {slide_unit}</span></div>\
        <div class=\"lumen-pptx-stage\">{slides_html}{truncation_note}</div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "pptx",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        520,
        locale,
        registry,
    )
}

fn validate_safe_http_url(raw: &str) -> Option<(String, String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if trimmed.contains(['<', '>', '"', '\'']) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, after_scheme) = if let Some(rest) = lower.strip_prefix("https://") {
        ("HTTPS", &trimmed[8..8 + rest.len()])
    } else {
        let rest = lower.strip_prefix("http://")?;
        ("HTTP", &trimmed[7..7 + rest.len()])
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with(['.', ':']) || authority.contains('@') {
        return None;
    }
    Some((
        scheme.to_string(),
        authority.to_string(),
        trimmed.to_string(),
    ))
}

pub(super) fn parse_url_shortcut_fields(text: &str) -> (Option<String>, Option<String>) {
    let mut in_internet_shortcut = false;
    let mut url = None;
    let mut title = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_internet_shortcut = line[1..line.len() - 1]
                .trim()
                .eq_ignore_ascii_case("internetshortcut");
            continue;
        }
        if !in_internet_shortcut {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let k = key.trim();
            let v = val.trim();
            if k.eq_ignore_ascii_case("url") && url.is_none() && !v.is_empty() {
                url = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("title") && title.is_none() && !v.is_empty() {
                title = Some(v.to_string());
            }
        }
    }
    (url, title)
}

pub(super) fn parse_webloc_plist_fields(
    xml: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut current_key: Option<String> = None;
    let mut in_key = false;
    let mut in_string = false;
    let mut buf = String::new();
    let mut url = None;
    let mut title = None;
    let mut depth = 0usize;

    loop {
        let (_, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("invalid .webloc plist: {e}"))?;
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("plist XML depth limit exceeded".to_string());
                }
                match node.local_name().as_ref() {
                    "key" => {
                        in_key = true;
                        buf.clear();
                    }
                    "string" => {
                        in_string = true;
                        buf.clear();
                    }
                    _ => {}
                }
            }
            Event::End(node) => {
                depth = depth.saturating_sub(1);
                match node.local_name().as_ref() {
                    "key" => {
                        in_key = false;
                        current_key = Some(buf.trim().to_string());
                        buf.clear();
                    }
                    "string" => {
                        in_string = false;
                        let val = buf.trim().to_string();
                        if !val.is_empty() {
                            if current_key.as_deref() == Some("URL") && url.is_none() {
                                url = Some(val);
                            } else if matches!(current_key.as_deref(), Some("Title" | "Name"))
                                && title.is_none()
                            {
                                title = Some(val);
                            }
                        }
                        current_key = None;
                        buf.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(text) if in_key || in_string => {
                buf.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_key || in_string => {
                buf.push_str(&text.xml10_content());
            }
            Event::GeneralRef(entity) if in_key || in_string => {
                push_xml_general_ref(&mut buf, entity)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((url, title))
}

pub(super) fn render_link_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_LINK_FILE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let (raw_url, parsed_title) = if ext == "webloc" {
        if bytes.starts_with(b"bplist00") {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "暂不支持二进制 .webloc 快捷方式",
                    "Binary .webloc property lists are not supported",
                )
                .to_string(),
            };
        }
        let Some(text) = decode_html_text(&bytes) else {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "无法解码 .webloc 文件",
                    "Could not decode .webloc file",
                )
                .to_string(),
            };
        };
        match parse_webloc_plist_fields(&text) {
            Ok(fields) => fields,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法解析 .webloc 文件: {err}")
                    } else {
                        format!("Could not parse .webloc file: {err}")
                    },
                };
            }
        }
    } else {
        let Some(text) = decode_html_text(&bytes) else {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "无法解码 .url 快捷方式",
                    "Could not decode .url shortcut",
                )
                .to_string(),
            };
        };
        parse_url_shortcut_fields(&text)
    };

    let Some((scheme, host, safe_url)) = raw_url.as_deref().and_then(validate_safe_http_url) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "快捷方式未包含有效的 http/https 链接",
                "Shortcut does not contain a valid http/https URL",
            )
            .to_string(),
        };
    };

    let display_title = parsed_title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(title)
                .to_string()
        });
    let offline_note = l10n(
        is_zh,
        "本地链接快捷方式 · 已禁用网络请求",
        "Local link shortcut · Network fetching disabled",
    );
    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {}</span></div>\
        <div class=\"lumen-link-stage\">\
          <div class=\"lumen-link-card\">\
            <div class=\"lumen-link-badges\">\
              <span class=\"lumen-remote-badge\">{}</span>\
              <span class=\"lumen-pdf-page-badge\">{}</span>\
            </div>\
            <h2 class=\"lumen-link-title\">{}</h2>\
            <div class=\"lumen-link-url\">{}</div>\
            <div class=\"lumen-link-note\">{}</div>\
          </div>\
        </div>",
        escape_html(title),
        escape_html(&ext.to_ascii_uppercase()),
        escape_html(&scheme),
        escape_html(&scheme),
        escape_html(&host),
        escape_html(&display_title),
        escape_html(&safe_url),
        escape_html(offline_note)
    );

    wrap_and_register(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-link",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        280,
        locale,
        registry,
    )
}

fn format_human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

pub(super) fn render_folder_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let preflight = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: localize_resident_reason(format!("Cannot access file: {err}"), is_zh),
            };
        }
    };
    if preflight.file_type().is_symlink() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "不支持预览符号链接目录",
                "Symlink directories are not previewed",
            )
            .to_string(),
        };
    }
    if is_path_cloud_placeholder_or_disallowed(path) {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "云端或受限目录无法本地枚举",
                "Cloud-only or restricted directory cannot be listed locally",
            )
            .to_string(),
        };
    }
    if !preflight.is_dir() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(is_zh, "目标不是有效文件夹", "Target is not a directory").to_string(),
        };
    }

    let read_dir = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法读取文件夹内容: {err}")
                } else {
                    format!("Could not read directory: {err}")
                },
            };
        }
    };

    struct FolderEntry {
        name: String,
        is_dir: bool,
        size: Option<u64>,
    }

    let mut entries = Vec::new();
    let mut total_count = 0usize;
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        total_count += 1;
        // DirEntry::metadata() uses lstat / FindNextFileW metadata with zero child file reads.
        let (is_dir, size) = match entry.metadata() {
            Ok(meta) => {
                let dir = meta.is_dir();
                let sz = (!dir && meta.is_file()).then_some(meta.len());
                (dir, sz)
            }
            Err(_) => (entry.file_type().is_ok_and(|ft| ft.is_dir()), None),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if entries.len() < 4096 {
            entries.push(FolderEntry { name, is_dir, size });
        }
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = total_count > MAX_FOLDER_PREVIEW_ENTRIES;
    entries.truncate(MAX_FOLDER_PREVIEW_ENTRIES);

    let item_unit = l10n(is_zh, "项", "items");
    let kind_folder = l10n(is_zh, "文件夹", "Folder");
    let mut list_html = String::new();
    if entries.is_empty() {
        list_html.push_str("<div class=\"lumen-sheet-empty\">");
        list_html.push_str(l10n(is_zh, "空文件夹", "Empty folder"));
        list_html.push_str("</div>");
    } else {
        list_html.push_str("<div class=\"lumen-folder-list\">");
        for item in &entries {
            let badge = if item.is_dir {
                kind_folder.to_string()
            } else {
                item.size.map(format_human_bytes).unwrap_or_default()
            };
            let kind_cls = if item.is_dir {
                "lumen-folder-row is-dir"
            } else {
                "lumen-folder-row"
            };
            list_html.push_str(&format!(
                "<div class=\"{kind_cls}\"><span class=\"lumen-folder-kind\">{}</span><span class=\"lumen-folder-name\">{}</span><span class=\"lumen-folder-meta\">{}</span></div>",
                if item.is_dir { "DIR" } else { "FILE" },
                escape_html(&item.name),
                escape_html(&badge)
            ));
        }
        list_html.push_str("</div>");
    }

    if truncated {
        let note = if is_zh {
            format!("仅显示前 {MAX_FOLDER_PREVIEW_ENTRIES} 项（共 {total_count} 项）")
        } else {
            format!("Showing first {MAX_FOLDER_PREVIEW_ENTRIES} of {total_count} items")
        };
        list_html.push_str(&format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&note)
        ));
    }

    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {total_count} {item_unit}</span></div>{list_html}",
        escape_html(title),
        l10n(is_zh, "文件夹", "FOLDER")
    );

    wrap_and_register(
        path_str,
        title,
        "folder",
        &body_html,
        "lumen-mode-folder",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        420,
        locale,
        registry,
    )
}

pub(super) fn render_zip_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let mut archive = match ZipArchive::new(Cursor::new(&bytes)) {
        Ok(a) => a,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法读取 .zip 压缩包: {err}")
                } else {
                    format!("Could not read .zip archive: {err}")
                },
            };
        }
    };

    let total_entries = archive.len();
    let shown = total_entries.min(MAX_ZIP_PREVIEW_ENTRIES);
    let mut rows_html = String::new();
    for i in 0..shown {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        let Ok(name) = entry.name().map(|s| s.into_owned()) else {
            continue;
        };
        let is_dir = entry.is_dir();
        let size_label = if is_dir {
            l10n(is_zh, "目录", "Dir").to_string()
        } else {
            format_human_bytes(entry.size())
        };
        let comp_label = if is_dir {
            "—".to_string()
        } else {
            format_human_bytes(entry.compressed_size())
        };
        rows_html.push_str(&format!(
            "<tr><td class=\"lumen-row-num\">{}</td><td>{}</td><td class=\"lumen-num\">{}</td><td class=\"lumen-num\">{}</td></tr>",
            i + 1,
            escape_html(&name),
            escape_html(&size_label),
            escape_html(&comp_label)
        ));
    }

    let entry_unit = l10n(is_zh, "项", "entries");
    let col_name = l10n(is_zh, "条目路径", "Path");
    let col_size = l10n(is_zh, "原始大小", "Size");
    let col_comp = l10n(is_zh, "压缩后", "Compressed");
    let table_html = if total_entries == 0 {
        format!(
            "<div class=\"lumen-sheet-empty\">{}</div>",
            l10n(is_zh, "空压缩包", "Empty archive")
        )
    } else {
        format!(
            "<div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table lumen-zip-table\">\
            <thead><tr><th class=\"lumen-row-num\">#</th><th>{col_name}</th><th>{col_size}</th><th>{col_comp}</th></tr></thead>\
            <tbody>{rows_html}</tbody></table></div>"
        )
    };
    let truncation_note = if total_entries > MAX_ZIP_PREVIEW_ENTRIES {
        let msg = if is_zh {
            format!("仅显示前 {MAX_ZIP_PREVIEW_ENTRIES} 项（共 {total_entries} 项）")
        } else {
            format!("Showing first {MAX_ZIP_PREVIEW_ENTRIES} of {total_entries} entries")
        };
        format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&msg)
        )
    } else {
        String::new()
    };

    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">ZIP · {total_entries} {entry_unit}</span></div>{table_html}{truncation_note}",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "zip",
        &body_html,
        "lumen-mode-zip",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn media_mime_for_ext(ext: &str) -> Option<(&'static str, bool)> {
    match ext {
        "mp4" | "m4v" => Some(("video/mp4", true)),
        "mov" => Some(("video/quicktime", true)),
        "webm" => Some(("video/webm", true)),
        "mkv" => Some(("video/x-matroska", true)),
        "mp3" => Some(("audio/mpeg", false)),
        "wav" => Some(("audio/wav", false)),
        "m4a" => Some(("audio/mp4", false)),
        "ogg" => Some(("audio/ogg", false)),
        "flac" => Some(("audio/flac", false)),
        _ => None,
    }
}

pub(super) fn render_media_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let Some((mime, is_video)) = media_mime_for_ext(ext) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: if is_zh {
                format!("暂不支持预览 .{ext} 媒体文件")
            } else {
                format!("Unsupported media format: .{ext}")
            },
        };
    };

    let bytes = match read_bytes_or_outcome(path, path_str, MAX_MEDIA_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    if bytes.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(is_zh, "媒体文件为空", "Media file is empty").to_string(),
        };
    }

    let size_label = format_human_bytes(bytes.len() as u64);
    let media_token = generate_random_hex(12);
    let media_key = format!("media/{media_token}");
    registry.insert(media_key.clone(), mime.to_string(), bytes);
    let media_url = format!("{PREVIEW_ORIGIN}/{media_key}");

    let player_html = if is_video {
        format!(
            "<video class=\"lumen-media-player lumen-video-player\" controls preload=\"metadata\" src=\"{}\"></video>",
            escape_html(&media_url)
        )
    } else {
        format!(
            "<div class=\"lumen-audio-card\">\
              <div class=\"lumen-audio-title\">{}</div>\
              <audio class=\"lumen-media-player lumen-audio-player\" controls preload=\"metadata\" src=\"{}\"></audio>\
            </div>",
            escape_html(title),
            escape_html(&media_url)
        )
    };

    let body_html = format!(
        "<div class=\"lumen-media-stage\">{player_html}<div class=\"lumen-media-meta\">{} · {size_label}</div></div>",
        escape_html(&ext.to_ascii_uppercase())
    );

    wrap_and_register_with_media(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-media",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        0,
        0,
        if is_video { 480 } else { 240 },
        locale,
        registry,
        true,
    )
}

// MARK: - Image Header Parser
