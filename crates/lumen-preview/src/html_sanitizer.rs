//! Strict allowlist HTML sanitizer (`INV-79` $O(N)$) and quote/comment/RCDATA-aware
//! offline CSP `<meta>` injector + `refresh` stripper (`INV-78`).

use std::collections::{HashMap, HashSet};

/// Maximum HTML input size accepted by standalone preview sanitization (`4 MiB`).
pub const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;

/// Default strict offline Content-Security-Policy blocking all network & script execution.
pub const DEFAULT_OFFLINE_CSP: &str = "default-src 'none'; img-src lumen-local: data:; style-src 'unsafe-inline' lumen-local:; font-src lumen-local: data:; media-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';";

/// Result of resolving an image source reference during Markdown or embedded HTML rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedImageSource {
    Local(String),
    Remote(String),
    BlockedCloud,
    Invalid,
}

/// Escapes `&`, `<`, `>`, `"`, and `'` for safe HTML text and attribute emission.
pub fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Void elements whose tag itself is dropped completely by [`HTMLSanitizer`] without
/// scanning for a matching closing tag (so unclosed void tags never swallow sibling HTML).
pub const DROPPED_VOID_TAGS: &[&str] = &["embed", "input", "meta", "link", "base", "frame"];

/// Container tags whose opening tag AND inner contents are dropped completely by [`HTMLSanitizer`].
pub const DROPPED_CONTAINER_TAGS: &[&str] = &[
    "script", "style", "iframe", "frameset", "object", "applet", "svg", "math", "noscript",
    "template", "form", "button", "textarea", "select", "option", "title", "head",
];

const ALLOWED_TAGS: &[&str] = &[
    "p",
    "div",
    "span",
    "br",
    "hr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "del",
    "ins",
    "sub",
    "sup",
    "small",
    "code",
    "pre",
    "kbd",
    "blockquote",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "colgroup",
    "col",
    "caption",
    "details",
    "summary",
    "picture",
    "source",
    "img",
    "a",
    "figure",
    "figcaption",
    "mark",
    "abbr",
    "q",
    "cite",
    "font",
];

const VOID_TAGS: &[&str] = &["br", "hr", "img", "source", "col"];

/// Strict allowlist HTML sanitizer running in guaranteed linear $O(N)$ time (`INV-79`).
pub struct HTMLSanitizer;

impl HTMLSanitizer {
    pub fn is_dropped_container_tag(lower_tag: &str) -> bool {
        DROPPED_CONTAINER_TAGS.contains(&lower_tag)
    }

    pub fn is_dropped_void_tag(lower_tag: &str) -> bool {
        DROPPED_VOID_TAGS.contains(&lower_tag)
    }

    /// Sanitizes embedded HTML using a strict tag/attribute allowlist and lazy 3-state
    /// `dead_mask` memoization so pathological unclosed `<` or quotes remain strictly $O(N)$ (`INV-79`).
    pub fn sanitize<F>(html: &str, allow_classes: bool, mut resolve_image: F) -> String
    where
        F: FnMut(&str, &str) -> Option<ResolvedImageSource>,
    {
        let chars: Vec<char> = html.chars().collect();
        let mut out = String::with_capacity(html.len());
        let mut i = 0usize;
        let mut dead_mask: Vec<u8> = Vec::new();
        let mut failed_close_tags: HashSet<String> = HashSet::new();

        while i < chars.len() {
            if chars[i] != '<' {
                out.push(chars[i]);
                i += 1;
                continue;
            }

            // HTML comment <!-- ... -->
            if i + 3 < chars.len()
                && chars[i + 1] == '!'
                && chars[i + 2] == '-'
                && chars[i + 3] == '-'
            {
                if let Some(end) = find_comment_end_chars(&chars, i + 4) {
                    i = end;
                } else {
                    break;
                }
                continue;
            }

            // Find closing '>' outside quotes in amortized O(1) via 3-state dead_mask (INV-79).
            let Some(gt) = find_tag_end_chars(&chars, i + 1, &mut dead_mask) else {
                out.push_str("&lt;");
                i += 1;
                continue;
            };

            let raw_inside: String = chars[i + 1..gt].iter().collect();
            let trimmed_inside = raw_inside.trim();
            i = gt + 1;

            if trimmed_inside.is_empty()
                || trimmed_inside.starts_with('!')
                || trimmed_inside.starts_with('?')
            {
                continue;
            }

            let is_closing = trimmed_inside.starts_with('/');
            let body = if is_closing {
                trimmed_inside[1..].trim_start()
            } else {
                trimmed_inside
            };
            let (tag_name, attr_slice) = split_tag_name_and_attrs(body);
            let lower_tag = tag_name.to_ascii_lowercase();
            if lower_tag.is_empty() {
                continue;
            }

            if Self::is_dropped_void_tag(&lower_tag) {
                continue;
            }

            if Self::is_dropped_container_tag(&lower_tag) {
                if !is_closing && !trimmed_inside.ends_with('/') {
                    if failed_close_tags.contains(&lower_tag) {
                        // Already proved no closing tag exists anywhere to EOF -> skip remainder.
                        break;
                    }
                    if let Some(close_pos) = find_closing_tag_chars(&chars, i, &lower_tag) {
                        i = close_pos;
                    } else {
                        failed_close_tags.insert(lower_tag);
                        break;
                    }
                }
                continue;
            }

            if !ALLOWED_TAGS.contains(&lower_tag.as_str()) {
                continue;
            }

            if is_closing {
                if !VOID_TAGS.contains(&lower_tag.as_str()) {
                    out.push_str("</");
                    out.push_str(&lower_tag);
                    out.push('>');
                }
                continue;
            }

            let attrs = parse_attributes(attr_slice);

            if lower_tag == "img" {
                let raw_src = attrs.get("src").map(String::as_str).unwrap_or("");
                let alt = attrs.get("alt").map(String::as_str).unwrap_or("");
                let Some(resolved) = resolve_image(raw_src, alt) else {
                    continue;
                };
                match resolved {
                    ResolvedImageSource::Local(safe_url) => {
                        out.push_str("<img src=\"");
                        out.push_str(&escape_html(&safe_url));
                        out.push('"');
                        if !alt.is_empty() {
                            out.push_str(" alt=\"");
                            out.push_str(&escape_html(alt));
                            out.push('"');
                        }
                        if let Some(w) = attrs.get("width").and_then(|v| sanitize_dimension(v)) {
                            out.push_str(" width=\"");
                            out.push_str(&w);
                            out.push('"');
                        }
                        if let Some(h) = attrs.get("height").and_then(|v| sanitize_dimension(v)) {
                            out.push_str(" height=\"");
                            out.push_str(&h);
                            out.push('"');
                        }
                        if let Some(title) = attrs.get("title").filter(|s| !s.is_empty()) {
                            out.push_str(" title=\"");
                            out.push_str(&escape_html(title));
                            out.push('"');
                        }
                        out.push('>');
                    }
                    ResolvedImageSource::Remote(remote_url) => {
                        let trimmed_alt = alt.trim();
                        let label = if trimmed_alt.is_empty() {
                            extract_host_fallback(&remote_url).unwrap_or("Image")
                        } else {
                            trimmed_alt
                        };
                        out.push_str("<span class=\"lumen-remote-badge\">");
                        out.push_str(&escape_html(label));
                        out.push_str("</span>");
                    }
                    ResolvedImageSource::BlockedCloud => {
                        let trimmed_alt = alt.trim();
                        let label = if trimmed_alt.is_empty() {
                            "Cloud image"
                        } else {
                            trimmed_alt
                        };
                        out.push_str("<span class=\"lumen-img-fallback\">");
                        out.push_str(&escape_html(label));
                        out.push_str("</span>");
                    }
                    ResolvedImageSource::Invalid => {}
                }
                continue;
            }

            if lower_tag == "source" {
                let Some(raw_srcset) = attrs.get("srcset").filter(|s| !s.is_empty()) else {
                    continue;
                };
                let mut safe_entries = Vec::new();
                let mut has_invalid = false;
                for raw_entry in raw_srcset.split(',') {
                    let parts: Vec<&str> = raw_entry.split_whitespace().collect();
                    let Some(&first) = parts.first() else {
                        continue;
                    };
                    if let Some(ResolvedImageSource::Local(safe_url)) = resolve_image(first, "") {
                        if let Some(&desc) = parts.get(1)
                            && is_safe_srcset_descriptor(desc)
                        {
                            safe_entries.push(format!("{safe_url} {desc}"));
                        } else {
                            safe_entries.push(safe_url);
                        }
                    } else {
                        has_invalid = true;
                    }
                }
                if safe_entries.is_empty() || has_invalid {
                    continue;
                }
                out.push_str("<source srcset=\"");
                out.push_str(&escape_html(&safe_entries.join(", ")));
                out.push('"');
                if let Some(media) = attrs.get("media").filter(|m| is_safe_media_query(m)) {
                    out.push_str(" media=\"");
                    out.push_str(&escape_html(media));
                    out.push('"');
                }
                if let Some(mime) = attrs.get("type").filter(|m| is_safe_image_mime(m)) {
                    out.push_str(" type=\"");
                    out.push_str(&escape_html(mime));
                    out.push('"');
                }
                out.push('>');
                continue;
            }

            out.push('<');
            out.push_str(&lower_tag);
            if let Some(align) = attrs.get("align") {
                let a = align.to_ascii_lowercase();
                if matches!(a.as_str(), "left" | "center" | "right" | "justify") {
                    out.push_str(" align=\"");
                    out.push_str(&a);
                    out.push('"');
                }
            }
            if let Some(dir) = attrs.get("dir") {
                let d = dir.to_ascii_lowercase();
                if matches!(d.as_str(), "ltr" | "rtl" | "auto") {
                    out.push_str(" dir=\"");
                    out.push_str(&d);
                    out.push('"');
                }
            }
            if let Some(title) = attrs.get("title").filter(|s| !s.is_empty()) {
                out.push_str(" title=\"");
                out.push_str(&escape_html(title));
                out.push('"');
            }
            if let Some(id) = attrs.get("id").filter(|id| is_safe_identifier(id)) {
                out.push_str(" id=\"");
                out.push_str(&escape_html(id));
                out.push('"');
            }
            if allow_classes && let Some(cls) = attrs.get("class").filter(|c| is_safe_class_list(c))
            {
                out.push_str(" class=\"");
                out.push_str(&escape_html(cls));
                out.push('"');
            }
            if lower_tag == "a"
                && let Some(raw_href) = attrs.get("href")
                && let Some(safe_href) = Self::sanitize_href(raw_href)
            {
                out.push_str(" href=\"");
                out.push_str(&escape_html(&safe_href));
                out.push('"');
            }
            if matches!(lower_tag.as_str(), "td" | "th") {
                if let Some(cs) = attrs
                    .get("colspan")
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&n| n > 0 && n <= 100)
                {
                    out.push_str(&format!(" colspan=\"{cs}\""));
                }
                if let Some(rs) = attrs
                    .get("rowspan")
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&n| n > 0 && n <= 100)
                {
                    out.push_str(&format!(" rowspan=\"{rs}\""));
                }
                if let Some(valign) = attrs.get("valign") {
                    let v = valign.to_ascii_lowercase();
                    if matches!(v.as_str(), "top" | "middle" | "bottom" | "baseline") {
                        out.push_str(" valign=\"");
                        out.push_str(&v);
                        out.push('"');
                    }
                }
            }
            if lower_tag == "ol"
                && let Some(start) = attrs.get("start").and_then(|s| s.parse::<i64>().ok())
            {
                out.push_str(&format!(" start=\"{start}\""));
            }
            if lower_tag == "details" && attrs.contains_key("open") {
                out.push_str(" open");
            }
            out.push('>');
        }

        out
    }

    /// Validates an `<a href>` target, rejecting `javascript:`, `vbscript:`, `data:`,
    /// `file:`, and `blob:` schemes while permitting `http://`, `https://`, `mailto:`, `#`, and relative paths.
    pub fn sanitize_href(raw: &str) -> Option<String> {
        let decoded = decode_meta_attribute_value(raw);
        let trimmed = decoded.trim();
        if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || lower.starts_with("data:")
            || lower.starts_with("file:")
            || lower.starts_with("blob:")
        {
            return None;
        }
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:")
            || trimmed.starts_with('#')
            || !trimmed.contains(':')
        {
            return Some(trimmed.to_string());
        }
        None
    }
}

fn find_tag_end_chars(chars: &[char], start: usize, dead_mask: &mut Vec<u8>) -> Option<usize> {
    if start >= chars.len() {
        return None;
    }
    let state_bit = |q: Option<char>| -> u8 {
        match q {
            None => 1,
            Some('"') => 2,
            Some(_) => 4,
        }
    };
    let mut i = start;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let bit = state_bit(quote);
        if !dead_mask.is_empty() && (dead_mask[i] & bit) != 0 {
            break;
        }
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(i);
        }
        i += 1;
    }
    if dead_mask.is_empty() {
        dead_mask.resize(chars.len(), 0);
    }
    let mut j = start;
    let mut q_replay: Option<char> = None;
    while j < i {
        let bit = state_bit(q_replay);
        dead_mask[j] |= bit;
        let ch = chars[j];
        if let Some(q) = q_replay {
            if ch == q {
                q_replay = None;
            }
        } else if ch == '"' || ch == '\'' {
            q_replay = Some(ch);
        }
        j += 1;
    }
    None
}

fn find_comment_end_chars(chars: &[char], start: usize) -> Option<usize> {
    if start < chars.len() && chars[start] == '>' {
        return Some(start + 1);
    }
    if start + 1 < chars.len() && chars[start] == '-' && chars[start + 1] == '>' {
        return Some(start + 2);
    }
    let mut i = start;
    while i + 2 < chars.len() {
        if chars[i] == '-' && chars[i + 1] == '-' {
            if chars[i + 2] == '>' {
                return Some(i + 3);
            }
            if i + 3 < chars.len() && chars[i + 2] == '!' && chars[i + 3] == '>' {
                return Some(i + 4);
            }
        }
        i += 1;
    }
    None
}

fn find_closing_tag_chars(chars: &[char], start: usize, lower_tag: &str) -> Option<usize> {
    let target: Vec<char> = format!("</{lower_tag}").chars().collect();
    let mut i = start;
    while i + target.len() <= chars.len() {
        if chars[i] == '<' && chars[i + 1] == '/' {
            let mut matched = true;
            for k in 2..target.len() {
                if !chars[i + k].is_ascii() || chars[i + k].to_ascii_lowercase() != target[k] {
                    matched = false;
                    break;
                }
            }
            if matched {
                let after = i + target.len();
                if after == chars.len()
                    || chars[after] == '>'
                    || chars[after].is_ascii_whitespace()
                    || chars[after] == '/'
                {
                    let mut j = after;
                    while j < chars.len() && chars[j] != '>' {
                        j += 1;
                    }
                    return Some(if j < chars.len() { j + 1 } else { chars.len() });
                }
            }
        }
        i += 1;
    }
    None
}

fn split_tag_name_and_attrs(raw: &str) -> (&str, &str) {
    let idx = raw
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(raw.len());
    (&raw[..idx], &raw[idx..])
}

fn parse_attributes(slice: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let chars: Vec<char> = slice.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut name = String::new();
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            name.push(chars[i]);
            i += 1;
        }
        let lower_name = name.to_ascii_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let mut val = String::new();
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let q = chars[i];
                i += 1;
                while i < chars.len() && chars[i] != q {
                    val.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() && chars[i] == q {
                    i += 1;
                }
            } else {
                while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '/' {
                    val.push(chars[i]);
                    i += 1;
                }
            }
            if !lower_name.is_empty() {
                result.insert(lower_name, decode_meta_attribute_value(&val));
            }
        } else if !lower_name.is_empty() {
            result.insert(lower_name, String::new());
        }
    }
    result
}

fn sanitize_dimension(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8 {
        return None;
    }
    let body = trimmed.strip_suffix('%').unwrap_or(trimmed);
    if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn is_safe_srcset_descriptor(desc: &str) -> bool {
    let b = desc.as_bytes();
    b.len() >= 2
        && b.len() <= 8
        && matches!(b[b.len() - 1], b'x' | b'w')
        && b[..b.len() - 1]
            .iter()
            .all(|&c| c.is_ascii_digit() || c == b'.')
}

fn is_safe_media_query(media: &str) -> bool {
    !media.is_empty()
        && media.len() <= 128
        && media.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b' ' | b'-' | b':' | b'(' | b')' | b',' | b'.' | b'/')
        })
}

fn is_safe_image_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif"
    )
}

fn is_safe_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn is_safe_class_list(cls: &str) -> bool {
    !cls.is_empty()
        && cls.len() <= 256
        && cls
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_'))
}

fn extract_host_fallback(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#', ':']).next()?;
    (!host.is_empty()).then_some(host)
}

// ---------------------------------------------------------------------------
// INV-78: Quote / Comment / RCDATA-aware Meta Stripper & Strict CSP Injector
// ---------------------------------------------------------------------------

/// Strips `<meta>` tags whose `http-equiv` is `content-security-policy` or `refresh`
/// (including entity-encoded values) using quote-, comment-, and RCDATA/raw-text-aware
/// scanning (`INV-78`).
pub fn strip_blocked_meta_tags(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut copy_cursor = 0usize;
    let mut scan_cursor = 0usize;

    while scan_cursor < bytes.len() {
        let Some(rel_lt) = bytes[scan_cursor..].iter().position(|&b| b == b'<') else {
            break;
        };
        let lt = scan_cursor + rel_lt;
        if has_comment_prefix(bytes, lt) {
            let Some(after_comment) = find_comment_end_bytes(bytes, lt + 4) else {
                break;
            };
            scan_cursor = after_comment;
            continue;
        }
        let next = lt + 1;
        if next >= bytes.len() {
            break;
        }
        if bytes[next] == b'!' || bytes[next] == b'?' {
            let Some(rel_gt) = bytes[next..].iter().position(|&b| b == b'>') else {
                break;
            };
            scan_cursor = next + rel_gt + 1;
            continue;
        }
        let Some((name_lower, after_name, is_closing)) = extract_ascii_tag_name(bytes, next) else {
            scan_cursor = next;
            continue;
        };
        let Some(tag_end) = html_tag_end_bytes(bytes, after_name) else {
            scan_cursor = next;
            continue;
        };

        if !is_closing && name_lower == "meta" {
            if meta_has_blocked_http_equiv(bytes, after_name, tag_end) {
                out.push_str(&html[copy_cursor..lt]);
                copy_cursor = tag_end;
            }
        } else if !is_closing && is_html_raw_text_element(&name_lower) {
            scan_cursor = skip_raw_text_element(&name_lower, bytes, tag_end);
            continue;
        }
        scan_cursor = tag_end;
    }

    if copy_cursor == 0 {
        return html.to_string();
    }
    out.push_str(&html[copy_cursor..]);
    out
}

/// Strips active dangerous tags (`<script>`, `<iframe>`, `<object>`, `<embed>`, `<applet>`, `<base>`)
/// outside comments using quote-aware tag scanning so attributes containing `>` never break stripping.
fn strip_active_tags_for_standalone_html(html: &str) -> String {
    const ACTIVE_CONTAINERS: &[&str] = &["script", "iframe", "object", "applet"];
    const ACTIVE_VOID: &[&str] = &["embed", "base"];

    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut copy_cursor = 0usize;
    let mut scan_cursor = 0usize;

    while scan_cursor < bytes.len() {
        let Some(rel_lt) = bytes[scan_cursor..].iter().position(|&b| b == b'<') else {
            break;
        };
        let lt = scan_cursor + rel_lt;
        if has_comment_prefix(bytes, lt) {
            let Some(after_comment) = find_comment_end_bytes(bytes, lt + 4) else {
                break;
            };
            scan_cursor = after_comment;
            continue;
        }
        let next = lt + 1;
        if next >= bytes.len() {
            break;
        }
        if bytes[next] == b'!' || bytes[next] == b'?' {
            let Some(rel_gt) = bytes[next..].iter().position(|&b| b == b'>') else {
                break;
            };
            scan_cursor = next + rel_gt + 1;
            continue;
        }
        let Some((name_lower, after_name, is_closing)) = extract_ascii_tag_name(bytes, next) else {
            scan_cursor = next;
            continue;
        };
        let Some(tag_end) = html_tag_end_bytes(bytes, after_name) else {
            scan_cursor = next;
            continue;
        };

        if !is_closing && ACTIVE_CONTAINERS.contains(&name_lower.as_str()) {
            let end_pos = skip_raw_text_element(&name_lower, bytes, tag_end);
            out.push_str(&html[copy_cursor..lt]);
            copy_cursor = end_pos;
            scan_cursor = end_pos;
            continue;
        }
        if !is_closing && ACTIVE_VOID.contains(&name_lower.as_str()) {
            out.push_str(&html[copy_cursor..lt]);
            copy_cursor = tag_end;
            scan_cursor = tag_end;
            continue;
        }
        if !is_closing && is_html_raw_text_element(&name_lower) {
            scan_cursor = skip_raw_text_element(&name_lower, bytes, tag_end);
            continue;
        }
        scan_cursor = tag_end;
    }

    if copy_cursor == 0 {
        return html.to_string();
    }
    out.push_str(&html[copy_cursor..]);
    out
}

/// Finds the byte range `(start, end)` of the first active `<tag_name ...>` in the HTML prologue
/// outside comments, quoted attributes, declarations, and RCDATA/raw-text elements (`INV-78`).
pub fn first_uncommented_tag_range(tag_name: &str, html: &str) -> Option<(usize, usize)> {
    if tag_name.is_empty() {
        return None;
    }
    let target_lower = tag_name.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut cursor = 0usize;
    let mut seen_html = false;

    while cursor < bytes.len() {
        let rel_lt = bytes[cursor..].iter().position(|&b| b == b'<')?;
        let lt = cursor + rel_lt;
        if bytes[cursor..lt].iter().any(|&b| !is_html_whitespace(b)) {
            return None;
        }
        if has_comment_prefix(bytes, lt) {
            let after_comment = find_comment_end_bytes(bytes, lt + 4)?;
            cursor = after_comment;
            continue;
        }
        let next = lt + 1;
        if next >= bytes.len() {
            return None;
        }
        if bytes[next] == b'!' || bytes[next] == b'?' {
            let rel_gt = bytes[next..].iter().position(|&b| b == b'>')?;
            cursor = next + rel_gt + 1;
            continue;
        }
        let (name_lower, after_name, is_closing) = extract_ascii_tag_name(bytes, next)?;
        let tag_end = html_tag_end_bytes(bytes, after_name)?;
        if is_closing {
            return None;
        }
        if name_lower == target_lower {
            return Some((lt, tag_end));
        }
        if target_lower == "head" && name_lower == "html" && !seen_html {
            seen_html = true;
            cursor = tag_end;
            continue;
        }
        return None;
    }
    None
}

/// Injects `head_snippet` into the first active `<head>` outside comments, quoted attributes,
/// and RCDATA/raw-text elements (`INV-78`).
pub fn inject_head_snippet(head_snippet: &str, html: &str) -> String {
    if let Some((_, end)) = first_uncommented_tag_range("head", html) {
        let mut out = String::with_capacity(html.len() + head_snippet.len());
        out.push_str(&html[..end]);
        out.push_str(head_snippet);
        out.push_str(&html[end..]);
        return out;
    }
    if let Some((_, end)) = first_uncommented_tag_range("html", html) {
        let mut out = String::with_capacity(html.len() + head_snippet.len() + 13);
        out.push_str(&html[..end]);
        out.push_str("<head>");
        out.push_str(head_snippet);
        out.push_str("</head>");
        out.push_str(&html[end..]);
        return out;
    }
    format!("<!DOCTYPE html><html><head>{head_snippet}</head><body>{html}</body></html>")
}

/// Sanitizes standalone HTML for offline preview by stripping active script/embed/frame/base
/// tags and `content-security-policy`/`refresh` `<meta>` tags, then injecting a strict
/// offline CSP `<meta>` into an active `<head>` (`INV-78`).
pub fn inject_strict_offline_csp(html: &str, csp: &str) -> String {
    let stripped_active = strip_active_tags_for_standalone_html(html);
    let stripped_meta = strip_blocked_meta_tags(&stripped_active);
    let head_snippet = format!(
        "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
        escape_html(csp)
    );
    inject_head_snippet(&head_snippet, &stripped_meta)
}

fn meta_has_blocked_http_equiv(bytes: &[u8], after_name: usize, tag_end: usize) -> bool {
    if after_name >= tag_end {
        return false;
    }
    let limit = tag_end.saturating_sub(1);
    let mut idx = after_name;
    while idx < limit {
        while idx < limit && (bytes[idx] <= 0x20 || bytes[idx] == b'/') {
            idx += 1;
        }
        if idx >= limit {
            break;
        }
        let name_start = idx;
        while idx < limit && bytes[idx] > 0x20 && bytes[idx] != b'=' && bytes[idx] != b'/' {
            idx += 1;
        }
        let attr_name = String::from_utf8_lossy(&bytes[name_start..idx]).to_ascii_lowercase();

        while idx < limit && bytes[idx] <= 0x20 {
            idx += 1;
        }
        if idx >= limit || bytes[idx] != b'=' {
            continue;
        }
        idx += 1;
        while idx < limit && bytes[idx] <= 0x20 {
            idx += 1;
        }
        let raw_value = if idx < limit && (bytes[idx] == b'"' || bytes[idx] == b'\'') {
            let quote = bytes[idx];
            idx += 1;
            let val_start = idx;
            while idx < limit && bytes[idx] != quote {
                idx += 1;
            }
            let val_end = idx;
            if idx < limit && bytes[idx] == quote {
                idx += 1;
            }
            String::from_utf8_lossy(&bytes[val_start..val_end]).into_owned()
        } else {
            let val_start = idx;
            while idx < limit && bytes[idx] > 0x20 {
                idx += 1;
            }
            String::from_utf8_lossy(&bytes[val_start..idx]).into_owned()
        };

        if attr_name == "http-equiv" {
            let normalized = decode_meta_attribute_value(&raw_value)
                .trim()
                .to_ascii_lowercase();
            if normalized == "content-security-policy" || normalized == "refresh" {
                return true;
            }
        }
    }
    false
}

fn decode_meta_attribute_value(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let after_amp = i + 1;
            if after_amp < bytes.len() && bytes[after_amp] == b'#' {
                let after_hash = after_amp + 1;
                let is_hex = after_hash < bytes.len() && matches!(bytes[after_hash], b'x' | b'X');
                let mut cursor = if is_hex { after_hash + 1 } else { after_hash };
                let digits_start = cursor;
                while cursor < bytes.len() {
                    let valid = if is_hex {
                        bytes[cursor].is_ascii_hexdigit()
                    } else {
                        bytes[cursor].is_ascii_digit()
                    };
                    if !valid {
                        break;
                    }
                    cursor += 1;
                }
                if cursor > digits_start
                    && let Ok(num_str) = std::str::from_utf8(&bytes[digits_start..cursor])
                    && let Ok(code) = u32::from_str_radix(num_str, if is_hex { 16 } else { 10 })
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                    i = if cursor < bytes.len() && bytes[cursor] == b';' {
                        cursor + 1
                    } else {
                        cursor
                    };
                    continue;
                }
            }
            let rest = &value[after_amp..];
            if rest.starts_with("amp;") {
                out.push('&');
                i = after_amp + 4;
                continue;
            } else if rest.starts_with("quot;") {
                out.push('"');
                i = after_amp + 5;
                continue;
            } else if rest.starts_with("apos;") {
                out.push('\'');
                i = after_amp + 5;
                continue;
            } else if rest.starts_with("lt;") {
                out.push('<');
                i = after_amp + 3;
                continue;
            } else if rest.starts_with("gt;") {
                out.push('>');
                i = after_amp + 3;
                continue;
            }
        }
        let ch = value[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_html_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0C | b'\r')
}

fn is_html_raw_text_element(lower_tag: &str) -> bool {
    matches!(
        lower_tag,
        "title" | "style" | "textarea" | "xmp" | "noscript" | "script" | "iframe"
    )
}

fn is_ascii_tag_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

fn is_ascii_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b':'
}

fn extract_ascii_tag_name(bytes: &[u8], start: usize) -> Option<(String, usize, bool)> {
    let mut idx = start;
    let mut is_closing = false;
    if idx < bytes.len() && bytes[idx] == b'/' {
        is_closing = true;
        idx += 1;
    }
    if idx >= bytes.len() || !is_ascii_tag_name_start(bytes[idx]) {
        return None;
    }
    let mut name = Vec::new();
    while idx < bytes.len() && is_ascii_tag_name_byte(bytes[idx]) {
        name.push(bytes[idx].to_ascii_lowercase());
        idx += 1;
    }
    if idx < bytes.len() {
        let sep = bytes[idx];
        if !(sep <= 0x20 || sep == b'/' || sep == b'>') {
            return None;
        }
    }
    Some((String::from_utf8(name).ok()?, idx, is_closing))
}

fn html_tag_end_bytes(bytes: &[u8], start: usize) -> Option<usize> {
    let mut idx = start;
    let mut quote: Option<u8> = None;
    while idx < bytes.len() {
        let b = bytes[idx];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(idx + 1);
        }
        idx += 1;
    }
    None
}

fn skip_raw_text_element(lower_tag: &str, bytes: &[u8], start: usize) -> usize {
    let mut idx = start;
    while idx < bytes.len() {
        let Some(rel_lt) = bytes[idx..].iter().position(|&b| b == b'<') else {
            return bytes.len();
        };
        let slash = idx + rel_lt + 1;
        if slash >= bytes.len() {
            return bytes.len();
        }
        if bytes[slash] == b'/'
            && let Some((name, after_name, is_closing)) = extract_ascii_tag_name(bytes, slash)
            && is_closing
            && name == lower_tag
            && let Some(rel_gt) = bytes[after_name..].iter().position(|&b| b == b'>')
        {
            return after_name + rel_gt + 1;
        }
        idx = slash;
    }
    bytes.len()
}

fn has_comment_prefix(bytes: &[u8], lt: usize) -> bool {
    bytes.get(lt..lt + 4) == Some(b"<!--")
}

fn find_comment_end_bytes(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) == Some(&b'>') {
        return Some(start + 1);
    }
    if bytes.get(start..start + 2) == Some(b"->") {
        return Some(start + 2);
    }
    let mut idx = start;
    while idx + 2 < bytes.len() {
        if bytes[idx] == b'-' && bytes[idx + 1] == b'-' {
            if bytes[idx + 2] == b'>' {
                return Some(idx + 3);
            }
            if bytes.get(idx + 2..idx + 4) == Some(b"!>") {
                return Some(idx + 4);
            }
        }
        idx += 1;
    }
    None
}
