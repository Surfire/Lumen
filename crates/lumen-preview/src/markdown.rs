//! Linear $O(N)$ Markdown AST parser, safe HTML renderer, fenced-code syntax token
//! classifier, and incremental block-boundary splitter for 60fps AI streaming.
//!
//! Upholds formal invariants `INV-79` (no quadratic blowups up to 2 MiB) and
//! `INV-80` (odd-only trailing backslash hard breaks in paragraphs).

use crate::html_sanitizer::{HTMLSanitizer, ResolvedImageSource, escape_html};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Maximum Markdown document input size (`2 MiB`, `INV-79`).
pub const MAX_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;
const MAX_INLINE_DEPTH: usize = 128;

/// Syntax token classification for fenced code blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntaxTokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Macro,
}

impl SyntaxTokenKind {
    pub const fn css_class(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Keyword => Some("tok-kw"),
            Self::String => Some("tok-str"),
            Self::Comment => Some("tok-cmt"),
            Self::Number => Some("tok-num"),
            Self::Type => Some("tok-type"),
            Self::Macro => Some("tok-mac"),
        }
    }
}

/// One classified syntax token inside a code line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxToken {
    pub kind: SyntaxTokenKind,
    pub text: String,
}

/// Table column alignment in GFM pipe tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableAlign {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// Single list item inside an ordered or unordered list block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownListItem {
    pub task_checked: Option<bool>,
    pub inlines: Vec<MarkdownInline>,
    pub nested: Vec<MarkdownBlock>,
}

/// Structured top-level or nested Markdown block AST node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        slug: String,
        inlines: Vec<MarkdownInline>,
    },
    Paragraph {
        inlines: Vec<MarkdownInline>,
    },
    FencedCode {
        language: String,
        code: String,
        highlighted_lines: Vec<Vec<SyntaxToken>>,
    },
    BlockQuote {
        blocks: Vec<MarkdownBlock>,
    },
    List {
        ordered: bool,
        start: usize,
        items: Vec<MarkdownListItem>,
    },
    Table {
        headers: Vec<Vec<MarkdownInline>>,
        alignments: Vec<TableAlign>,
        rows: Vec<Vec<Vec<MarkdownInline>>>,
    },
    ThematicBreak,
    RawHtml {
        sanitized_html: String,
    },
    Details {
        open: bool,
        summary: Option<Vec<MarkdownInline>>,
        blocks: Vec<MarkdownBlock>,
    },
}

/// Structured inline Markdown AST node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum MarkdownInline {
    Text(String),
    Code(String),
    Emphasis(Vec<MarkdownInline>),
    Strong(Vec<MarkdownInline>),
    Strikethrough(Vec<MarkdownInline>),
    Link {
        href: String,
        title: String,
        children: Vec<MarkdownInline>,
    },
    Image {
        alt: String,
        url: String,
        title: String,
    },
    SoftBreak,
    HardBreak,
    RawHtml(String),
}

/// Parsed Markdown AST document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownDocument {
    pub blocks: Vec<MarkdownBlock>,
    pub truncated: bool,
}

/// Result of splitting streaming Markdown at the last finalized top-level block boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamingMarkdownSplit<'a> {
    /// Finalized top-level blocks safe to render once and cache.
    pub stable_prefix: &'a str,
    /// Currently streaming active block tail to re-parse incrementally.
    pub active_tail: &'a str,
    /// Byte offset in the input separating `stable_prefix` and `active_tail`.
    pub split_byte: usize,
    /// `true` if `active_tail` currently ends inside an unclosed fenced code block.
    pub in_unclosed_fence: bool,
}

/// Splits an actively streaming Markdown buffer at the last completed top-level block
/// boundary (never splitting inside an unclosed fenced code block) for 60fps AI streaming.
pub fn split_streaming_markdown(markdown: &str) -> StreamingMarkdownSplit<'_> {
    let mut in_fence: Option<(char, usize)> = None;
    let mut last_safe_boundary = 0usize;
    let mut saw_non_blank_since_boundary = false;
    let mut pos = 0usize;

    while pos < markdown.len() {
        let line_end = markdown[pos..]
            .find('\n')
            .map_or(markdown.len(), |rel| pos + rel + 1);
        let raw_line = &markdown[pos..line_end];
        let trimmed = raw_line.trim();

        if let Some((marker, min_len)) = in_fence {
            if is_fence_close(trimmed, marker, min_len) {
                in_fence = None;
                // Closing a top-level fence completes that block cleanly.
                if raw_line.ends_with('\n') {
                    last_safe_boundary = line_end;
                    saw_non_blank_since_boundary = false;
                }
            }
        } else if let Some((marker, len, _)) = parse_fence_open(trimmed) {
            in_fence = Some((marker, len));
            saw_non_blank_since_boundary = true;
        } else if trimmed.is_empty() {
            if saw_non_blank_since_boundary && raw_line.ends_with('\n') {
                last_safe_boundary = line_end;
                saw_non_blank_since_boundary = false;
            }
        } else {
            saw_non_blank_since_boundary = true;
        }

        pos = line_end;
    }

    StreamingMarkdownSplit {
        stable_prefix: &markdown[..last_safe_boundary],
        active_tail: &markdown[last_safe_boundary..],
        split_byte: last_safe_boundary,
        in_unclosed_fence: in_fence.is_some(),
    }
}

/// Linear $O(N)$ Markdown parser & HTML renderer upholding `INV-79` and `INV-80`.
#[derive(Clone, Debug, Default)]
pub struct MarkdownParser {
    used_slugs: HashMap<String, usize>,
}

impl MarkdownParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses Markdown text into a structured [`MarkdownDocument`] AST in $O(N)$ time (`INV-79`).
    pub fn parse(&mut self, markdown: &str) -> MarkdownDocument {
        self.used_slugs.clear();
        let (bounded, truncated) = truncate_markdown(markdown);
        let normalized = bounded.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<&str> = normalized.split('\n').collect();
        let blocks = self.parse_blocks(&lines);
        MarkdownDocument { blocks, truncated }
    }

    /// Convenience helper: parses `markdown` and renders safe sanitized HTML.
    pub fn render_html<F>(&mut self, markdown: &str, resolve_image: F) -> String
    where
        F: FnMut(&str, &str) -> ResolvedImageSource,
    {
        let doc = self.parse(markdown);
        Self::render_document_html(&doc, resolve_image)
    }

    /// Renders a parsed [`MarkdownDocument`] AST into safe HTML.
    pub fn render_document_html<F>(doc: &MarkdownDocument, mut resolve_image: F) -> String
    where
        F: FnMut(&str, &str) -> ResolvedImageSource,
    {
        let mut out = String::new();
        for block in &doc.blocks {
            render_block_html(block, &mut out, &mut resolve_image);
        }
        out
    }

    fn make_heading_slug(&mut self, text: &str) -> String {
        let plain = strip_inline_formatting(text).to_lowercase();
        let mut slug = String::new();
        for ch in plain.chars() {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                slug.push(ch);
            } else if ch == ' ' || ch == '\t' {
                slug.push('-');
            }
        }
        let base = if slug.is_empty() {
            "section".to_string()
        } else {
            slug
        };
        let count = self.used_slugs.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base
        } else {
            format!("{base}-{}", *count - 1)
        }
    }

    fn parse_blocks(&mut self, lines: &[&str]) -> Vec<MarkdownBlock> {
        let mut blocks = Vec::new();
        let mut i = 0usize;

        while i < lines.len() {
            let line = lines[i];
            let trimmed = line.trim();
            if trimmed.is_empty() {
                i += 1;
                continue;
            }

            // HTML comment block
            if trimmed.starts_with("<!--") {
                while i < lines.len() {
                    if lines[i].contains("-->") {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }

            // Transparent <details> ... </details> wrapper
            let lower_trim = trimmed.to_ascii_lowercase();
            if lower_trim == "<details>"
                || lower_trim == "<details open>"
                || (lower_trim.starts_with("<details ") && lower_trim.ends_with('>'))
            {
                let open = lower_trim.contains("open");
                i += 1;
                let mut summary = None;
                let mut inner_lines: Vec<&str> = Vec::new();
                let mut nesting = 1usize;
                while i < lines.len() {
                    let t = lines[i].trim();
                    let lt = t.to_ascii_lowercase();
                    if lt.starts_with("<details") && lt.ends_with('>') {
                        nesting += 1;
                        inner_lines.push(lines[i]);
                        i += 1;
                        continue;
                    }
                    if lt == "</details>" {
                        nesting -= 1;
                        i += 1;
                        if nesting == 0 {
                            break;
                        }
                        inner_lines.push(lines[i - 1]);
                        continue;
                    }
                    if nesting == 1
                        && summary.is_none()
                        && lt.starts_with("<summary>")
                        && lt.ends_with("</summary>")
                    {
                        let inner = &t[9..t.len() - 10];
                        summary = Some(parse_inline(inner));
                        i += 1;
                        continue;
                    }
                    inner_lines.push(lines[i]);
                    i += 1;
                }
                let inner_blocks = self.parse_blocks(&inner_lines);
                blocks.push(MarkdownBlock::Details {
                    open,
                    summary,
                    blocks: inner_blocks,
                });
                continue;
            }
            if lower_trim == "</details>" {
                i += 1;
                continue;
            }

            // Fenced code block (``` or ~~~)
            if let Some((marker, length, lang)) = parse_fence_open(trimmed) {
                i += 1;
                let mut code_lines = Vec::new();
                while i < lines.len() {
                    if is_fence_close(lines[i].trim(), marker, length) {
                        i += 1;
                        break;
                    }
                    code_lines.push(lines[i]);
                    i += 1;
                }
                let code = code_lines.join("\n");
                let highlighted_lines = tokenize_code(&code, &lang);
                blocks.push(MarkdownBlock::FencedCode {
                    language: lang,
                    code,
                    highlighted_lines,
                });
                continue;
            }

            // ATX Heading (# .. ######)
            if let Some((level, text)) = parse_atx_heading(trimmed) {
                let slug = self.make_heading_slug(text);
                blocks.push(MarkdownBlock::Heading {
                    level,
                    slug,
                    inlines: parse_inline(text),
                });
                i += 1;
                continue;
            }

            // Horizontal rule
            if is_horizontal_rule(trimmed) {
                blocks.push(MarkdownBlock::ThematicBreak);
                i += 1;
                continue;
            }

            // Blockquote
            if trimmed.starts_with('>') {
                let mut quote_lines: Vec<&str> = Vec::new();
                while i < lines.len() {
                    let qt = lines[i].trim();
                    if let Some(after) = qt.strip_prefix('>') {
                        let rest = after.strip_prefix(' ').unwrap_or(after);
                        quote_lines.push(rest);
                        i += 1;
                    } else {
                        break;
                    }
                }
                let inner = self.parse_blocks(&quote_lines);
                blocks.push(MarkdownBlock::BlockQuote { blocks: inner });
                continue;
            }

            // GFM Pipe Table
            if i + 1 < lines.len()
                && let Some(alignments) = parse_table_separator(lines[i + 1])
            {
                let header_cells = split_table_row(lines[i]);
                if !header_cells.is_empty() {
                    i += 2;
                    let mut rows = Vec::new();
                    while i < lines.len() {
                        let row_trim = lines[i].trim();
                        if row_trim.is_empty() || !row_trim.contains('|') {
                            break;
                        }
                        rows.push(
                            split_table_row(lines[i])
                                .into_iter()
                                .map(|c| parse_inline(&c))
                                .collect(),
                        );
                        i += 1;
                    }
                    let headers = header_cells.into_iter().map(|c| parse_inline(&c)).collect();
                    blocks.push(MarkdownBlock::Table {
                        headers,
                        alignments,
                        rows,
                    });
                    continue;
                }
            }

            // Raw HTML block
            if is_html_block_start(trimmed) {
                let block_tag = leading_html_tag_name(trimmed);
                let single_line_closed = block_tag
                    .as_deref()
                    .is_some_and(|tag| lower_trim.contains(&format!("</{tag}>")));
                let mut html_lines = vec![line];
                i += 1;
                if !single_line_closed && !matches!(block_tag.as_deref(), Some("hr" | "br" | "img"))
                {
                    while i < lines.len() {
                        let next = lines[i];
                        let next_trim = next.trim();
                        if next_trim.is_empty() {
                            break;
                        }
                        html_lines.push(next);
                        i += 1;
                        if let Some(tag) = block_tag.as_deref()
                            && next_trim
                                .to_ascii_lowercase()
                                .contains(&format!("</{tag}>"))
                        {
                            break;
                        }
                    }
                }
                let raw_block = html_lines.join("\n");
                let sanitized_html = HTMLSanitizer::sanitize(&raw_block, false, |_, _| None);
                if !sanitized_html.trim().is_empty() {
                    blocks.push(MarkdownBlock::RawHtml { sanitized_html });
                }
                continue;
            }

            // Unordered / Ordered List
            if parse_list_marker(line).is_some() {
                let (list_block, next_idx) = self.parse_list(lines, i);
                blocks.push(list_block);
                i = next_idx;
                continue;
            }

            // Setext heading (next line === or ---)
            if i + 1 < lines.len() {
                let next_trim = lines[i + 1].trim();
                if next_trim.len() >= 3 && next_trim.chars().all(|c| c == '=') {
                    let slug = self.make_heading_slug(trimmed);
                    blocks.push(MarkdownBlock::Heading {
                        level: 1,
                        slug,
                        inlines: parse_inline(trimmed),
                    });
                    i += 2;
                    continue;
                }
                if next_trim.len() >= 3 && next_trim.chars().all(|c| c == '-') {
                    let slug = self.make_heading_slug(trimmed);
                    blocks.push(MarkdownBlock::Heading {
                        level: 2,
                        slug,
                        inlines: parse_inline(trimmed),
                    });
                    i += 2;
                    continue;
                }
            }

            // Paragraph (INV-80: odd-only trailing backslash hard breaks)
            let mut para_lines: Vec<&str> = vec![line.trim_start()];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                let next_trim = next.trim();
                if next_trim.is_empty()
                    || parse_fence_open(next_trim).is_some()
                    || parse_atx_heading(next_trim).is_some()
                    || is_horizontal_rule(next_trim)
                    || next_trim.starts_with('>')
                    || is_html_block_start(next_trim)
                    || parse_list_marker(next).is_some()
                    || (i + 1 < lines.len() && parse_table_separator(lines[i + 1]).is_some())
                {
                    break;
                }
                para_lines.push(next.trim_start());
                i += 1;
            }

            let mut inlines = Vec::new();
            for (idx, p_line) in para_lines.iter().enumerate() {
                let has_next = idx + 1 < para_lines.len();
                let two_space_break = has_next && p_line.ends_with("  ");
                let trimmed_end = p_line.trim_end();
                let trailing_backslashes = if has_next {
                    trimmed_end
                        .bytes()
                        .rev()
                        .take_while(|&b| b == b'\\')
                        .count()
                } else {
                    0
                };
                // INV-80: emit HardBreak ONLY for an odd trailing backslash count (or 2+ spaces).
                let odd_backslash_break = has_next && (trailing_backslashes % 2 == 1);
                let raw_line = if odd_backslash_break {
                    &trimmed_end[..trimmed_end.len() - 1]
                } else {
                    trimmed_end
                };
                inlines.extend(parse_inline(raw_line));
                if has_next {
                    if odd_backslash_break || two_space_break {
                        inlines.push(MarkdownInline::HardBreak);
                    } else {
                        inlines.push(MarkdownInline::SoftBreak);
                    }
                }
            }
            blocks.push(MarkdownBlock::Paragraph { inlines });
        }

        blocks
    }

    fn parse_list(&mut self, lines: &[&str], start: usize) -> (MarkdownBlock, usize) {
        let first = parse_list_marker(lines[start]).expect("caller checked list marker");
        let base_indent = first.indent;
        let ordered = first.ordered;
        let start_num = first.start_number;
        let mut items = Vec::new();
        let mut i = start;

        while i < lines.len() {
            let line = lines[i];
            if line.trim().is_empty() {
                if i + 1 < lines.len()
                    && let Some(next_marker) = parse_list_marker(lines[i + 1])
                    && next_marker.indent == base_indent
                    && next_marker.ordered == ordered
                {
                    i += 1;
                    continue;
                }
                break;
            }
            let Some(marker) = parse_list_marker(line) else {
                break;
            };
            if marker.indent != base_indent || marker.ordered != ordered {
                break;
            }
            i += 1;
            let mut item_lines = vec![marker.content];
            let mut nested = Vec::new();

            while i < lines.len() {
                let next_line = lines[i];
                let next_trim = next_line.trim();
                if next_trim.is_empty() {
                    break;
                }
                if let Some(sub) = parse_list_marker(next_line) {
                    if sub.indent > base_indent {
                        let (sub_block, after_sub) = self.parse_list(lines, i);
                        nested.push(sub_block);
                        i = after_sub;
                        continue;
                    } else {
                        break;
                    }
                }
                let leading_spaces: usize = next_line
                    .chars()
                    .take_while(|&c| c == ' ' || c == '\t')
                    .map(|c| if c == '\t' { 2 } else { 1 })
                    .sum();
                if leading_spaces >= base_indent + 2 {
                    item_lines.push(next_trim.to_string());
                    i += 1;
                } else {
                    break;
                }
            }

            let joined = item_lines.join(" ");
            items.push(MarkdownListItem {
                task_checked: marker.task_checked,
                inlines: parse_inline(&joined),
                nested,
            });
        }

        (
            MarkdownBlock::List {
                ordered,
                start: start_num,
                items,
            },
            i,
        )
    }
}

fn truncate_markdown(markdown: &str) -> (&str, bool) {
    if markdown.len() <= MAX_MARKDOWN_BYTES {
        return (markdown, false);
    }
    let mut end = MAX_MARKDOWN_BYTES;
    while end > 0 && !markdown.is_char_boundary(end) {
        end -= 1;
    }
    (&markdown[..end], true)
}

fn strip_inline_formatting(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
            continue;
        }
        if ch == '>' {
            in_tag = false;
            continue;
        }
        if in_tag || matches!(ch, '`' | '*' | '~') {
            continue;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, String)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim();
    if first == '`' && rest.contains('`') {
        return None;
    }
    let lang = rest.split_whitespace().next().unwrap_or("");
    let safe_lang: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '#'))
        .collect();
    Some((first, count, safe_lang))
}

fn is_fence_close(trimmed: &str, marker: char, min_length: usize) -> bool {
    !trimmed.is_empty() && trimmed.len() >= min_length && trimmed.chars().all(|c| c == marker)
}

fn parse_atx_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &trimmed[hashes..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let mut text = after.trim();
    while let Some(without) = text.strip_suffix('#') {
        if without.is_empty() || without.ends_with(' ') || without.ends_with('\t') {
            text = without.trim_end();
        } else {
            break;
        }
    }
    Some((hashes as u8, text))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let stripped: Vec<char> = trimmed.chars().filter(|&c| c != ' ' && c != '\t').collect();
    stripped.len() >= 3
        && matches!(stripped[0], '-' | '*' | '_')
        && stripped.iter().all(|&c| c == stripped[0])
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return None;
    }
    let cells = split_table_row(trimmed);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for raw in cells {
        let cell = raw.trim();
        if cell.is_empty() {
            return None;
        }
        let starts_colon = cell.starts_with(':');
        let ends_colon = cell.ends_with(':');
        let core_start = usize::from(starts_colon);
        let core_end = if ends_colon && cell.len() > core_start {
            cell.len() - 1
        } else {
            cell.len()
        };
        let core = &cell[core_start..core_end];
        if core.is_empty() || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (starts_colon, ends_colon) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            (true, false) => TableAlign::Left,
            (false, false) => TableAlign::None,
        });
    }
    Some(aligns)
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut in_code = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '|' {
            current.push('|');
            i += 2;
            continue;
        }
        if ch == '`' {
            in_code = !in_code;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '|' && !in_code {
            cells.push(current.trim().to_string());
            current.clear();
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    cells.push(current.trim().to_string());
    cells
}

struct ListMarker {
    indent: usize,
    ordered: bool,
    start_number: usize,
    content: String,
    task_checked: Option<bool>,
}

fn parse_list_marker(line: &str) -> Option<ListMarker> {
    let mut indent = 0usize;
    let mut byte_idx = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => {
                indent += 1;
                byte_idx += 1;
            }
            '\t' => {
                indent += 2;
                byte_idx += 1;
            }
            _ => break,
        }
    }
    let rest = &line[byte_idx..];
    if rest.is_empty() {
        return None;
    }

    if let Some(first) = rest.as_bytes().first().copied()
        && matches!(first, b'-' | b'*' | b'+')
    {
        let after = &rest[1..];
        let sp = after.as_bytes().first().copied()?;
        if sp != b' ' && sp != b'\t' {
            return None;
        }
        let mut body = after[1..].trim();
        let mut task = None;
        if let Some(b) = body.strip_prefix("[ ] ") {
            task = Some(false);
            body = b;
        } else if let Some(b) = body
            .strip_prefix("[x] ")
            .or_else(|| body.strip_prefix("[X] "))
        {
            task = Some(true);
            body = b;
        }
        return Some(ListMarker {
            indent,
            ordered: false,
            start_number: 1,
            content: body.to_string(),
            task_checked: task,
        });
    }

    let digit_len = rest.bytes().take_while(u8::is_ascii_digit).take(9).count();
    if digit_len == 0 || digit_len >= rest.len() {
        return None;
    }
    let punct = rest.as_bytes()[digit_len];
    if punct != b'.' && punct != b')' {
        return None;
    }
    let after_punct = &rest[digit_len + 1..];
    let sp = after_punct.as_bytes().first().copied()?;
    if sp != b' ' && sp != b'\t' {
        return None;
    }
    let start_number: usize = rest[..digit_len].parse().unwrap_or(1);
    Some(ListMarker {
        indent,
        ordered: true,
        start_number,
        content: after_punct[1..].trim().to_string(),
        task_checked: None,
    })
}

const HTML_BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "picture",
    "table",
    "ul",
    "ol",
    "blockquote",
    "pre",
    "hr",
    "figure",
    "section",
    "header",
    "script",
    "style",
    "iframe",
    "object",
    "embed",
    "svg",
];

fn leading_html_tag_name(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix('<')?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let name: String = rest
        .bytes()
        .take_while(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase() as char)
        .collect();
    (!name.is_empty()).then_some(name)
}

fn is_html_block_start(trimmed: &str) -> bool {
    leading_html_tag_name(trimmed).is_some_and(|name| HTML_BLOCK_TAGS.contains(&name.as_str()))
}

// ---------------------------------------------------------------------------
// Linear O(N) Inline Parser (INV-79)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct DelimiterKey {
    delimiter: char,
    count: usize,
}

struct InlineIndexCache {
    chars: Vec<char>,
    match_bracket: Vec<i32>,
    match_paren: Vec<i32>,
    backtick_runs_by_count: Option<HashMap<usize, Vec<usize>>>,
}

impl InlineIndexCache {
    fn new(chars: Vec<char>) -> Self {
        let n = chars.len();
        let mut mb = vec![-1i32; n];
        let mut mp = vec![-1i32; n];
        let mut b_stack: Vec<usize> = Vec::new();
        let mut p_stack: Vec<usize> = Vec::new();
        let mut k = 0usize;
        while k < n {
            let c = chars[k];
            if c == '\\' {
                k += 2;
                continue;
            }
            match c {
                '[' => b_stack.push(k),
                ']' => {
                    if let Some(open) = b_stack.pop() {
                        mb[open] = k as i32;
                    }
                }
                '(' => p_stack.push(k),
                ')' => {
                    if let Some(open) = p_stack.pop() {
                        mp[open] = k as i32;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        Self {
            chars,
            match_bracket: mb,
            match_paren: mp,
            backtick_runs_by_count: None,
        }
    }

    fn ensure_backtick_index(&mut self) {
        if self.backtick_runs_by_count.is_some() {
            return;
        }
        let mut map: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut idx = 0usize;
        while idx < self.chars.len() {
            if self.chars[idx] == '`' {
                let start = idx;
                let mut run = 0usize;
                while idx + run < self.chars.len() && self.chars[idx + run] == '`' {
                    run += 1;
                }
                map.entry(run).or_default().push(start);
                idx += run;
            } else {
                idx += 1;
            }
        }
        self.backtick_runs_by_count = Some(map);
    }

    fn find_closing_ticks(
        &mut self,
        start: usize,
        end: usize,
        count: usize,
        failed_tick_start: &mut HashMap<usize, usize>,
    ) -> Option<usize> {
        if let Some(&floor) = failed_tick_start.get(&count)
            && start >= floor
        {
            return None;
        }
        if self.backtick_runs_by_count.is_some() {
            return self.lookup_backtick_run(start, end, count, failed_tick_start);
        }

        let mut i = start;
        let mut steps = 0usize;
        while i < end {
            steps += 1;
            if steps > 64 && self.chars.len() > 128 {
                self.ensure_backtick_index();
                return self.lookup_backtick_run(start, end, count, failed_tick_start);
            }
            if self.chars[i] == '`' {
                let mut run = 0usize;
                while i + run < end && self.chars[i + run] == '`' {
                    run += 1;
                }
                if run == count {
                    return Some(i);
                }
                i += run;
            } else {
                i += 1;
            }
        }
        let entry = failed_tick_start.entry(count).or_insert(end);
        *entry = (*entry).min(start);
        None
    }

    fn lookup_backtick_run(
        &self,
        start: usize,
        end: usize,
        count: usize,
        failed_tick_start: &mut HashMap<usize, usize>,
    ) -> Option<usize> {
        let runs = self.backtick_runs_by_count.as_ref()?;
        let Some(list) = runs.get(&count) else {
            let entry = failed_tick_start.entry(count).or_insert(end);
            *entry = (*entry).min(start);
            return None;
        };
        let pos = list.partition_point(|&idx| idx < start);
        if pos < list.len() && list[pos] < end {
            return Some(list[pos]);
        }
        let entry = failed_tick_start.entry(count).or_insert(end);
        *entry = (*entry).min(start);
        None
    }
}

fn push_text(out: &mut Vec<MarkdownInline>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(MarkdownInline::Text(last)) = out.last_mut() {
        last.push_str(text);
    } else {
        out.push(MarkdownInline::Text(text.to_string()));
    }
}

fn push_char(out: &mut Vec<MarkdownInline>, ch: char) {
    if let Some(MarkdownInline::Text(last)) = out.last_mut() {
        last.push(ch);
    } else {
        out.push(MarkdownInline::Text(ch.to_string()));
    }
}

fn parse_inline(input: &str) -> Vec<MarkdownInline> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut cache = InlineIndexCache::new(input.chars().collect());
    let len = cache.chars.len();
    parse_inline_range(0, len, &mut cache, 0)
}

fn parse_inline_range(
    lo: usize,
    hi: usize,
    cache: &mut InlineIndexCache,
    depth: usize,
) -> Vec<MarkdownInline> {
    if depth >= MAX_INLINE_DEPTH {
        let plain: String = cache.chars[lo..hi].iter().collect();
        return if plain.is_empty() {
            Vec::new()
        } else {
            vec![MarkdownInline::Text(plain)]
        };
    }

    let mut out = Vec::new();
    let mut i = lo;
    let mut failed_tick_start: HashMap<usize, usize> = HashMap::new();
    let mut failed_delimiter_floor: HashMap<DelimiterKey, usize> = HashMap::new();
    let mut cached_delimiter_match: HashMap<DelimiterKey, (usize, usize)> = HashMap::new();
    let mut next_gt: Option<usize> = None;
    let mut no_more_gt = false;
    let mut failed_drop_tags: HashSet<String> = HashSet::new();
    let mut html_backtick_resets = 0usize;

    while i < hi {
        let ch = cache.chars[i];

        // Backslash escape
        if ch == '\\' && i + 1 < hi {
            let next = cache.chars[i + 1];
            if "\\`*_{}[]()#+-.!|~<>\"'".contains(next) {
                push_char(&mut out, next);
                i += 2;
                continue;
            }
        }

        // Inline code span (`...`)
        if ch == '`' {
            let mut ticks = 0usize;
            while i + ticks < hi && cache.chars[i + ticks] == '`' {
                ticks += 1;
            }
            if let Some(close_idx) =
                cache.find_closing_ticks(i + ticks, hi, ticks, &mut failed_tick_start)
            {
                let mut content: String = cache.chars[i + ticks..close_idx].iter().collect();
                if content.len() >= 2
                    && content.starts_with(' ')
                    && content.ends_with(' ')
                    && !content.chars().all(|c| c == ' ')
                {
                    content = content[1..content.len() - 1].to_string();
                }
                out.push(MarkdownInline::Code(content));
                i = close_idx + ticks;
                continue;
            }
            for _ in 0..ticks {
                push_char(&mut out, '`');
            }
            i += ticks;
            continue;
        }

        // Image ![alt](url)
        if ch == '!'
            && i + 1 < hi
            && cache.chars[i + 1] == '['
            && let Some((label_lo, label_hi, url, title, next_idx)) =
                parse_bracket_link(cache, i + 1, hi)
        {
            let alt: String = cache.chars[label_lo..label_hi].iter().collect();
            out.push(MarkdownInline::Image { alt, url, title });
            i = next_idx;
            continue;
        }

        // Link [label](url)
        if ch == '['
            && let Some((label_lo, label_hi, url, title, next_idx)) =
                parse_bracket_link(cache, i, hi)
        {
            let children = parse_inline_range(label_lo, label_hi, cache, depth + 1);
            if let Some(safe_href) = HTMLSanitizer::sanitize_href(&url) {
                out.push(MarkdownInline::Link {
                    href: safe_href,
                    title,
                    children,
                });
            } else {
                out.extend(children);
            }
            i = next_idx;
            continue;
        }

        // Inline HTML or Autolink <...>
        if ch == '<' {
            if !no_more_gt && next_gt.is_none_or(|g| g < i) {
                let mut k = i + 1;
                while k < hi && cache.chars[k] != '>' {
                    k += 1;
                }
                if k < hi {
                    next_gt = Some(k);
                } else {
                    no_more_gt = true;
                    next_gt = None;
                }
            }
            if let Some(close) = next_gt {
                let can_start = i + 1 < close
                    && (cache.chars[i + 1].is_ascii_alphabetic()
                        || cache.chars[i + 1] == '!'
                        || (cache.chars[i + 1] == '/'
                            && i + 2 < close
                            && cache.chars[i + 2].is_ascii_alphabetic()));
                if can_start {
                    let advance_html = |i: &mut usize,
                                        next_idx: usize,
                                        chars: &[char],
                                        cached_dm: &mut HashMap<DelimiterKey, (usize, usize)>,
                                        failed_df: &mut HashMap<DelimiterKey, usize>,
                                        resets: &mut usize| {
                        if chars[*i + 1..next_idx].contains(&'`') {
                            cached_dm.clear();
                            if *resets < 32 {
                                *resets += 1;
                                failed_df.clear();
                            }
                        }
                        *i = next_idx;
                    };

                    let inside: String = cache.chars[i + 1..close].iter().collect();
                    let lower_inside = inside.to_ascii_lowercase();
                    if (lower_inside.starts_with("https://") || lower_inside.starts_with("http://"))
                        && !inside.contains(' ')
                    {
                        out.push(MarkdownInline::Link {
                            href: inside.clone(),
                            title: String::new(),
                            children: vec![MarkdownInline::Text(inside)],
                        });
                        advance_html(
                            &mut i,
                            close + 1,
                            &cache.chars,
                            &mut cached_delimiter_match,
                            &mut failed_delimiter_floor,
                            &mut html_backtick_resets,
                        );
                        continue;
                    }

                    let snippet: String = cache.chars[i..=close].iter().collect();
                    if let Some(tag_name) = leading_html_tag_name(&snippet)
                        && HTMLSanitizer::is_dropped_container_tag(&tag_name)
                    {
                        if !failed_drop_tags.contains(&tag_name) {
                            if let Some(end_upper) =
                                find_closing_html_tag_upper(&cache.chars, i, hi, &tag_name)
                            {
                                advance_html(
                                    &mut i,
                                    end_upper,
                                    &cache.chars,
                                    &mut cached_delimiter_match,
                                    &mut failed_delimiter_floor,
                                    &mut html_backtick_resets,
                                );
                            } else {
                                failed_drop_tags.insert(tag_name);
                                advance_html(
                                    &mut i,
                                    close + 1,
                                    &cache.chars,
                                    &mut cached_delimiter_match,
                                    &mut failed_delimiter_floor,
                                    &mut html_backtick_resets,
                                );
                            }
                        } else {
                            advance_html(
                                &mut i,
                                close + 1,
                                &cache.chars,
                                &mut cached_delimiter_match,
                                &mut failed_delimiter_floor,
                                &mut html_backtick_resets,
                            );
                        }
                        continue;
                    }

                    if is_likely_html_tag(&inside) {
                        let clean = HTMLSanitizer::sanitize(&snippet, false, |_, _| None);
                        if !clean.is_empty() {
                            out.push(MarkdownInline::RawHtml(clean));
                        }
                        advance_html(
                            &mut i,
                            close + 1,
                            &cache.chars,
                            &mut cached_delimiter_match,
                            &mut failed_delimiter_floor,
                            &mut html_backtick_resets,
                        );
                        continue;
                    }
                }
            }
            push_char(&mut out, '<');
            i += 1;
            continue;
        }

        // Strikethrough ~~...~~
        if ch == '~'
            && i + 1 < hi
            && cache.chars[i + 1] == '~'
            && let Some(end) = find_closing_delimiter(
                cache,
                i + 2,
                hi,
                '~',
                2,
                &mut failed_tick_start,
                &mut failed_delimiter_floor,
                &mut cached_delimiter_match,
            )
        {
            let inner = parse_inline_range(i + 2, end, cache, depth + 1);
            out.push(MarkdownInline::Strikethrough(inner));
            i = end + 2;
            continue;
        }

        // Bold / Italic (* or _)
        if ch == '*' || ch == '_' {
            let prev_is_word = i > lo && cache.chars[i - 1].is_alphanumeric();
            if ch == '_' && prev_is_word {
                push_char(&mut out, ch);
                i += 1;
                continue;
            }
            if i + 2 < hi
                && cache.chars[i + 1] == ch
                && cache.chars[i + 2] == ch
                && let Some(end) = find_closing_delimiter(
                    cache,
                    i + 3,
                    hi,
                    ch,
                    3,
                    &mut failed_tick_start,
                    &mut failed_delimiter_floor,
                    &mut cached_delimiter_match,
                )
            {
                let inner = parse_inline_range(i + 3, end, cache, depth + 1);
                out.push(MarkdownInline::Strong(vec![MarkdownInline::Emphasis(
                    inner,
                )]));
                i = end + 3;
                continue;
            }
            if i + 1 < hi
                && cache.chars[i + 1] == ch
                && let Some(end) = find_closing_delimiter(
                    cache,
                    i + 2,
                    hi,
                    ch,
                    2,
                    &mut failed_tick_start,
                    &mut failed_delimiter_floor,
                    &mut cached_delimiter_match,
                )
            {
                let inner = parse_inline_range(i + 2, end, cache, depth + 1);
                out.push(MarkdownInline::Strong(inner));
                i = end + 2;
                continue;
            }
            if let Some(end) = find_closing_delimiter(
                cache,
                i + 1,
                hi,
                ch,
                1,
                &mut failed_tick_start,
                &mut failed_delimiter_floor,
                &mut cached_delimiter_match,
            ) {
                let next_is_word = end + 1 < hi && cache.chars[end + 1].is_alphanumeric();
                if !(ch == '_' && next_is_word) {
                    let inner = parse_inline_range(i + 1, end, cache, depth + 1);
                    out.push(MarkdownInline::Emphasis(inner));
                    i = end + 1;
                    continue;
                }
            }
        }

        push_char(&mut out, ch);
        i += 1;
    }

    let _ = push_text;
    out
}

#[allow(clippy::too_many_arguments)]
fn find_closing_delimiter(
    cache: &mut InlineIndexCache,
    start: usize,
    end: usize,
    delimiter: char,
    count: usize,
    failed_tick_start: &mut HashMap<usize, usize>,
    failed_delimiter_floor: &mut HashMap<DelimiterKey, usize>,
    cached_delimiter_match: &mut HashMap<DelimiterKey, (usize, usize)>,
) -> Option<usize> {
    if start >= end || cache.chars[start].is_whitespace() {
        return None;
    }
    let key = DelimiterKey { delimiter, count };
    if let Some(&floor) = failed_delimiter_floor.get(&key)
        && start >= floor
    {
        return None;
    }
    if let Some(&(min_start, match_end)) = cached_delimiter_match.get(&key)
        && start >= min_start
        && start < match_end
    {
        return Some(match_end);
    }

    let mut i = start;
    while i + count <= end {
        if cache.chars[i] == '\\' {
            i += 2;
            continue;
        }
        if cache.chars[i] == '`' {
            let mut ticks = 0usize;
            while i + ticks < end && cache.chars[i + ticks] == '`' {
                ticks += 1;
            }
            if let Some(close) = cache.find_closing_ticks(i + ticks, end, ticks, failed_tick_start)
            {
                i = close + ticks;
                continue;
            }
            i += ticks;
            continue;
        }
        let matched = (0..count).all(|k| cache.chars[i + k] == delimiter);
        if matched && i > start && !cache.chars[i - 1].is_whitespace() {
            cached_delimiter_match.insert(key, (start, i));
            return Some(i);
        }
        i += 1;
    }
    let entry = failed_delimiter_floor.entry(key).or_insert(end);
    *entry = (*entry).min(start);
    None
}

fn parse_bracket_link(
    cache: &InlineIndexCache,
    open_bracket: usize,
    end: usize,
) -> Option<(usize, usize, String, String, usize)> {
    let cb = cache.match_bracket[open_bracket];
    if cb < 0 {
        return None;
    }
    let cb = cb as usize;
    if cb + 1 >= end || cache.chars[cb + 1] != '(' {
        return None;
    }
    let cp = cache.match_paren[cb + 1];
    if cp <= (cb + 1) as i32 {
        return None;
    }
    let cp = cp as usize;
    if cp >= end {
        return None;
    }
    let dest_raw: String = cache.chars[cb + 2..cp].iter().collect();
    let (url, title) = split_link_dest_and_title(dest_raw.trim());
    Some((open_bracket + 1, cb, url, title, cp + 1))
}

fn split_link_dest_and_title(raw: &str) -> (String, String) {
    if let Some(after) = raw.strip_prefix('<')
        && let Some(gt) = after.find('>')
    {
        let url = after[..gt].to_string();
        let rest = after[gt + 1..].trim();
        let title = rest.trim_matches(['"', '\'']).to_string();
        return (url, title);
    }
    if let Some(sp) = raw.find(char::is_whitespace) {
        let url = raw[..sp].to_string();
        let title = raw[sp..].trim().trim_matches(['"', '\'']).to_string();
        return (url, title);
    }
    (raw.to_string(), String::new())
}

fn is_likely_html_tag(inside: &str) -> bool {
    let mut chars = inside.chars();
    match chars.next() {
        Some('/') => chars.next().is_some_and(|c| c.is_ascii_alphabetic()),
        Some('!') => true,
        Some(c) => c.is_ascii_alphabetic(),
        None => false,
    }
}

fn find_closing_html_tag_upper(
    chars: &[char],
    start: usize,
    end: usize,
    tag_name: &str,
) -> Option<usize> {
    let needle: Vec<char> = format!("</{tag_name}>").chars().collect();
    if start + needle.len() > end {
        return None;
    }
    let mut j = start;
    while j + needle.len() <= end {
        if chars[j] == '<'
            && chars[j + 1] == '/'
            && chars[j + needle.len() - 1] == '>'
            && (2..needle.len() - 1)
                .all(|k| chars[j + k].is_ascii() && chars[j + k].to_ascii_lowercase() == needle[k])
        {
            return Some(j + needle.len());
        }
        j += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Safe HTML Renderer from AST
// ---------------------------------------------------------------------------

fn render_block_html<F>(block: &MarkdownBlock, out: &mut String, resolve_image: &mut F)
where
    F: FnMut(&str, &str) -> ResolvedImageSource,
{
    match block {
        MarkdownBlock::Heading {
            level,
            slug,
            inlines,
        } => {
            out.push_str(&format!("<h{level} id=\"{}\">", escape_html(slug)));
            render_inlines_html(inlines, out, resolve_image);
            out.push_str(&format!("</h{level}>\n"));
        }
        MarkdownBlock::Paragraph { inlines } => {
            out.push_str("<p>");
            render_inlines_html(inlines, out, resolve_image);
            out.push_str("</p>\n");
        }
        MarkdownBlock::FencedCode {
            language,
            code,
            highlighted_lines,
        } => {
            if language.is_empty() {
                out.push_str("<pre><code>");
            } else {
                out.push_str(&format!(
                    "<pre><code class=\"language-{}\">",
                    escape_html(language)
                ));
            }
            if highlighted_lines.is_empty() {
                out.push_str(&escape_html(code));
            } else {
                for (idx, line_tokens) in highlighted_lines.iter().enumerate() {
                    if idx > 0 {
                        out.push('\n');
                    }
                    for tok in line_tokens {
                        if let Some(cls) = tok.kind.css_class() {
                            out.push_str(&format!(
                                "<span class=\"{cls}\">{}</span>",
                                escape_html(&tok.text)
                            ));
                        } else {
                            out.push_str(&escape_html(&tok.text));
                        }
                    }
                }
            }
            out.push_str("</code></pre>\n");
        }
        MarkdownBlock::BlockQuote { blocks } => {
            out.push_str("<blockquote>");
            for b in blocks {
                render_block_html(b, out, resolve_image);
            }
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
                render_inlines_html(&item.inlines, out, resolve_image);
                for sub in &item.nested {
                    render_block_html(sub, out, resolve_image);
                }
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
                    render_inlines_html(cell, out, resolve_image);
                }
                out.push_str("</th>");
            }
            out.push_str("</tr></thead><tbody>");
            for row in rows {
                out.push_str("<tr>");
                for c in 0..col_count {
                    out.push_str(&format!("<td{}>", align_attr(c)));
                    if let Some(cell) = row.get(c) {
                        render_inlines_html(cell, out, resolve_image);
                    }
                    out.push_str("</td>");
                }
                out.push_str("</tr>");
            }
            out.push_str("</tbody></table></div>\n");
        }
        MarkdownBlock::ThematicBreak => out.push_str("<hr>\n"),
        MarkdownBlock::RawHtml { sanitized_html } => {
            out.push_str(sanitized_html);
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
                render_inlines_html(sum, out, resolve_image);
                out.push_str("</summary>\n");
            }
            for b in blocks {
                render_block_html(b, out, resolve_image);
            }
            out.push_str("</details>\n");
        }
    }
}

fn render_inlines_html<F>(inlines: &[MarkdownInline], out: &mut String, resolve_image: &mut F)
where
    F: FnMut(&str, &str) -> ResolvedImageSource,
{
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
                render_inlines_html(children, out, resolve_image);
                out.push_str("</em>");
            }
            MarkdownInline::Strong(children) => {
                out.push_str("<strong>");
                render_inlines_html(children, out, resolve_image);
                out.push_str("</strong>");
            }
            MarkdownInline::Strikethrough(children) => {
                out.push_str("<del>");
                render_inlines_html(children, out, resolve_image);
                out.push_str("</del>");
            }
            MarkdownInline::Link {
                href,
                title,
                children,
            } => {
                out.push_str("<a href=\"");
                out.push_str(&escape_html(href));
                out.push('"');
                if !title.is_empty() {
                    out.push_str(" title=\"");
                    out.push_str(&escape_html(title));
                    out.push('"');
                }
                out.push('>');
                render_inlines_html(children, out, resolve_image);
                out.push_str("</a>");
            }
            MarkdownInline::Image { alt, url, title } => match resolve_image(url, alt) {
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
                        remote_url
                            .split_once("://")
                            .and_then(|(_, r)| r.split(['/', '?', '#', ':']).next())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Image")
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
                        "Cloud image"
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
            MarkdownInline::RawHtml(h) => out.push_str(h),
        }
    }
}

// ---------------------------------------------------------------------------
// Linear O(N) Syntax Token Classifier for Fenced Code Blocks
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommentStyle {
    SlashAndBlock,
    Hash,
    DoubleDash,
    Semicolon,
    None,
}

fn comment_style_for_lang(language: &str) -> CommentStyle {
    match language.to_ascii_lowercase().as_str() {
        "rs" | "rust" | "swift" | "js" | "jsx" | "ts" | "tsx" | "javascript" | "typescript"
        | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "java" | "kt" | "kotlin" | "go" | "cs"
        | "csharp" | "css" | "scss" | "zig" | "jsonc" => CommentStyle::SlashAndBlock,
        "py" | "python" | "sh" | "bash" | "zsh" | "shell" | "rb" | "ruby" | "yaml" | "yml"
        | "toml" | "ps1" | "powershell" | "makefile" | "dockerfile" | "r" => CommentStyle::Hash,
        "sql" | "lua" | "hs" | "haskell" | "elm" => CommentStyle::DoubleDash,
        "clj" | "cljs" | "lisp" | "asm" | "ini" => CommentStyle::Semicolon,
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

/// Tokenizes a multi-line fenced code block into syntax-classified tokens per line in $O(N)$ time.
pub fn tokenize_code(code: &str, language: &str) -> Vec<Vec<SyntaxToken>> {
    if code.is_empty() {
        return Vec::new();
    }
    let style = comment_style_for_lang(language);
    let is_rust = matches!(language.to_ascii_lowercase().as_str(), "rs" | "rust");
    let mut in_block_comment = false;

    code.split('\n')
        .map(|line| tokenize_code_line(line, style, is_rust, &mut in_block_comment))
        .collect()
}

fn push_tok(tokens: &mut Vec<SyntaxToken>, kind: SyntaxTokenKind, text: &str) {
    if text.is_empty() {
        return;
    }
    if kind == SyntaxTokenKind::Plain
        && let Some(last) = tokens.last_mut()
        && last.kind == SyntaxTokenKind::Plain
    {
        last.text.push_str(text);
        return;
    }
    tokens.push(SyntaxToken {
        kind,
        text: text.to_string(),
    });
}

fn scan_quoted(line: &str, start: usize, quote: u8) -> usize {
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
) -> Vec<SyntaxToken> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if *in_block_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..end]);
                *in_block_comment = false;
                i = end;
                continue;
            }
            push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..]);
            break;
        }

        if style == CommentStyle::SlashAndBlock {
            if line[i..].starts_with("//") {
                push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..]);
                break;
            }
            if line[i..].starts_with("/*") {
                if let Some(rel) = line[i + 2..].find("*/") {
                    let end = i + 2 + rel + 2;
                    push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..end]);
                    i = end;
                } else {
                    push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..]);
                    *in_block_comment = true;
                    break;
                }
                continue;
            }
        } else if (style == CommentStyle::Hash && bytes[i] == b'#')
            || (style == CommentStyle::DoubleDash && line[i..].starts_with("--"))
            || (style == CommentStyle::Semicolon && bytes[i] == b';')
        {
            push_tok(&mut tokens, SyntaxTokenKind::Comment, &line[i..]);
            break;
        }

        if bytes[i] == b'"' || bytes[i] == b'`' {
            let end = scan_quoted(line, i, bytes[i]);
            push_tok(&mut tokens, SyntaxTokenKind::String, &line[i..end]);
            i = end;
            continue;
        }

        if bytes[i] == b'\'' {
            if is_rust {
                if let Some(end) = rust_char_literal_end(line, i) {
                    push_tok(&mut tokens, SyntaxTokenKind::String, &line[i..end]);
                    i = end;
                    continue;
                }
            } else {
                let end = scan_quoted(line, i, b'\'');
                push_tok(&mut tokens, SyntaxTokenKind::String, &line[i..end]);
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
            push_tok(&mut tokens, SyntaxTokenKind::Number, &line[i..end]);
            i = end;
            continue;
        }

        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let word = &line[i..end];
            if is_rust && bytes.get(end) == Some(&b'!') {
                push_tok(&mut tokens, SyntaxTokenKind::Macro, &line[i..end + 1]);
                i = end + 1;
                continue;
            }
            let kind = if is_syntax_keyword(word) {
                SyntaxTokenKind::Keyword
            } else if word.len() >= 2
                && word.as_bytes()[0].is_ascii_uppercase()
                && word.bytes().any(|b| b.is_ascii_lowercase())
            {
                SyntaxTokenKind::Type
            } else {
                SyntaxTokenKind::Plain
            };
            push_tok(&mut tokens, kind, word);
            i = end;
            continue;
        }

        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        push_tok(&mut tokens, SyntaxTokenKind::Plain, &line[i..i + ch_len]);
        i += ch_len;
    }

    tokens
}
