//! Single-source-of-truth cross-platform clipboard search engine for Lumen.
//!
//! Pure, deterministic, zero-I/O algorithms shared by macOS (`app/`) and Windows (`windows/`):
//! 1. Structured & bare filter query parsing (`parse_clipboard_query`).
//! 2. Multi-field lexical matching across text, OCR, alias, source app, and file paths
//!    (`search_clipboard_lexical`) with centered context excerpts for long bodies.
//! 3. Priority-preserving fusion of lexical hits with enriched file-body and dense semantic
//!    text/image hits (`fuse_clipboard_hits`).

use crate::search_fusion::SearchSort;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

/// Default maximum character count for centered clipboard match excerpts.
pub const DEFAULT_EXCERPT_MAX_CHARS: usize = 120;

/// Long-text threshold (in Unicode scalar values) above which body hits emit `Body` + excerpt.
const LONG_TEXT_EXCERPT_THRESHOLD: usize = 100;

/// User-facing clipboard type filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardKindFilter {
    #[default]
    All,
    Text,
    Image,
    File,
    Pinned,
}

/// Stored kind of a clipboard history item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardItemKind {
    Text,
    Image,
    File,
}

/// How a clipboard search result matched the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardMatchKind {
    Exact,
    Body,
    Ocr,
    FileBody,
    SemanticText,
    SemanticImage,
    Fuzzy,
}

impl ClipboardMatchKind {
    /// Returns `true` for strong lexical match kinds that always stay ranked above
    /// pure semantic or fuzzy fallback hits.
    #[inline]
    pub const fn is_strong_lexical(self) -> bool {
        matches!(self, Self::Exact | Self::Body | Self::Ocr)
    }

    /// Fusion priority rank for non-strong-lexical hits (`FileBody` >= `Semantic*` > `Fuzzy`).
    #[inline]
    const fn enriched_priority(self) -> u8 {
        match self {
            Self::Exact | Self::Body | Self::Ocr => 3,
            Self::FileBody => 2,
            Self::SemanticText | Self::SemanticImage => 1,
            Self::Fuzzy => 0,
        }
    }
}

/// Byte-size range filter (inclusive bounds) for clipboard search
/// (`size:>100kb`, `size:1kb..100kb`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardSizeRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

impl ClipboardSizeRange {
    #[inline]
    pub const fn intersect(self, other: Self) -> Self {
        let min_bytes = match (self.min_bytes, other.min_bytes) {
            (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let max_bytes = match (self.max_bytes, other.max_bytes) {
            (Some(a), Some(b)) => Some(if a <= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        Self {
            min_bytes,
            max_bytes,
        }
    }

    #[inline]
    pub const fn matches(self, bytes: u64) -> bool {
        let min_ok = match self.min_bytes {
            Some(lo) => bytes >= lo,
            None => true,
        };
        let max_ok = match self.max_bytes {
            Some(hi) => bytes <= hi,
            None => true,
        };
        min_ok && max_ok
    }
}

/// Timestamp range filter in Unix milliseconds (inclusive bounds) for clipboard search
/// (`time:today`, `time:7d`, `modified:2026-01-01..2026-02-01`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardTimeRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<u64>,
}

impl ClipboardTimeRange {
    #[inline]
    pub const fn intersect(self, other: Self) -> Self {
        let min_ms = match (self.min_ms, other.min_ms) {
            (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let max_ms = match (self.max_ms, other.max_ms) {
            (Some(a), Some(b)) => Some(if a <= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        Self { min_ms, max_ms }
    }

    #[inline]
    pub const fn matches(self, ts_ms: u64) -> bool {
        let min_ok = match self.min_ms {
            Some(lo) => ts_ms >= lo,
            None => true,
        };
        let max_ok = match self.max_ms {
            Some(hi) => ts_ms <= hi,
            None => true,
        };
        min_ok && max_ok
    }
}

/// Inline Tab-completion filter hint chip for clipboard search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFilterHint {
    pub code: String,
    pub desc: String,
    pub replacement: String,
    pub primary: bool,
}

/// Parsed clipboard query combining UI filter/sort state with any explicit inline tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveClipboardQuery {
    pub filter: ClipboardKindFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_filter: Option<ClipboardKindFilter>,
    pub text: String,
    pub terms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_filter: Option<ClipboardSizeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_filter: Option<ClipboardTimeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_filter: Option<String>,
    #[serde(default)]
    pub sort: SearchSort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_sort: Option<SearchSort>,
}

/// Borrowed view of a clipboard entry for zero-allocation lexical scoring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardLexicalItem<'a> {
    pub id: &'a str,
    pub kind: ClipboardItemKind,
    pub pinned: bool,
    pub text: Option<&'a str>,
    pub ocr_text: Option<&'a str>,
    pub alias: Option<&'a str>,
    pub source_app: Option<&'a str>,
    pub file_paths: &'a [String],
}

/// Owned, serde-ready clipboard entry for lexical search and FFI transport.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardLexicalCandidate {
    pub id: String,
    pub kind: ClipboardItemKind,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub ocr_text: Option<String>,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub file_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bundle_id: Option<String>,
}

impl ClipboardLexicalCandidate {
    #[inline]
    pub fn as_item(&self) -> ClipboardLexicalItem<'_> {
        ClipboardLexicalItem {
            id: &self.id,
            kind: self.kind,
            pinned: self.pinned,
            text: self.text.as_deref(),
            ocr_text: self.ocr_text.as_deref(),
            alias: self.alias.as_deref(),
            source_app: self.source_app.as_deref(),
            file_paths: &self.file_paths,
        }
    }
}

/// One ranked clipboard search result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipboardSearchHit {
    pub id: String,
    pub match_kind: ClipboardMatchKind,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// Case-fold and diacritic-fold text for cross-script lexical matching.
///
/// ASCII folds in O(N) without normalization overhead. Latin accented letters
/// (`é`, `ü`, `ñ`, pre-decomposed combining marks) fold to their ASCII base letters,
/// while CJK/Hangul/Kana preserve semantic distinctions under NFKC + lowercasing.
pub fn fold_search_text(input: &str) -> String {
    if input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        fold_char_into(ch, &mut out);
    }
    out
}

fn fold_char_into(ch: char, out: &mut String) {
    if ch.is_ascii() {
        out.push(ch.to_ascii_lowercase());
        return;
    }
    if matches!(ch, '\u{0300}'..='\u{036F}') {
        return;
    }
    for kc in std::iter::once(ch).nfkc() {
        if kc.is_ascii() {
            out.push(kc.to_ascii_lowercase());
        } else if matches!(kc, '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}') {
            for d in std::iter::once(kc).nfd() {
                if !unicode_normalization::char::is_combining_mark(d) {
                    for lo in d.to_lowercase() {
                        out.push(lo);
                    }
                }
            }
        } else {
            for lo in kc.to_lowercase() {
                out.push(lo);
            }
        }
    }
}

fn is_windows_drive_prefix(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn split_filter_colon(token: &str) -> Option<(&str, &str)> {
    if is_windows_drive_prefix(token) {
        return None;
    }
    let idx = token.find([':', '：'])?;
    if idx == 0 {
        return None;
    }
    let sep_len = token[idx..].chars().next()?.len_utf8();
    Some((&token[..idx], &token[idx + sep_len..]))
}

fn parse_bare_single_word_filter(token: &str) -> Option<ClipboardKindFilter> {
    match token.to_ascii_lowercase().as_str() {
        "图片" | "image" | "img" => Some(ClipboardKindFilter::Image),
        "文本" | "text" => Some(ClipboardKindFilter::Text),
        "文件" | "file" | "files" => Some(ClipboardKindFilter::File),
        "置顶" | "pinned" => Some(ClipboardKindFilter::Pinned),
        _ => None,
    }
}

fn parse_structured_kind_filter_token(token: &str) -> Option<(ClipboardKindFilter, Option<&str>)> {
    if let Some((raw_key, raw_val)) = split_filter_colon(token) {
        let key_lower = raw_key.to_ascii_lowercase();
        if matches!(key_lower.as_str(), "kind" | "k" | "type" | "t") {
            let kind = match raw_val.to_ascii_lowercase().as_str() {
                "all" | "全部" => Some(ClipboardKindFilter::All),
                "text" | "文本" | "文字" => Some(ClipboardKindFilter::Text),
                "img" | "image" | "图片" | "图" => Some(ClipboardKindFilter::Image),
                "file" | "files" | "文件" => Some(ClipboardKindFilter::File),
                "pin" | "pinned" | "置顶" => Some(ClipboardKindFilter::Pinned),
                _ => None,
            };
            if let Some(filter) = kind {
                return Some((filter, None));
            }
        }
    }

    // CJK prefix forms accept both ASCII `:` and fullwidth `：` and preserve any keyword
    // attached right after the colon (e.g. `文本:foo`, `图片:发票`).
    const CJK_PREFIXES: &[(&str, ClipboardKindFilter)] = &[
        ("文本:", ClipboardKindFilter::Text),
        ("文本：", ClipboardKindFilter::Text),
        ("文字:", ClipboardKindFilter::Text),
        ("文字：", ClipboardKindFilter::Text),
        ("图片:", ClipboardKindFilter::Image),
        ("图片：", ClipboardKindFilter::Image),
        ("图:", ClipboardKindFilter::Image),
        ("图：", ClipboardKindFilter::Image),
        ("文件:", ClipboardKindFilter::File),
        ("文件：", ClipboardKindFilter::File),
        ("置顶:", ClipboardKindFilter::Pinned),
        ("置顶：", ClipboardKindFilter::Pinned),
        ("全部:", ClipboardKindFilter::All),
        ("全部：", ClipboardKindFilter::All),
    ];

    for &(prefix, filter) in CJK_PREFIXES {
        if let Some(rest) = token.strip_prefix(prefix) {
            let trimmed_rest = rest.trim();
            let remainder = if trimmed_rest.is_empty() {
                None
            } else {
                Some(trimmed_rest)
            };
            return Some((filter, remainder));
        }
    }

    None
}

fn parse_byte_size(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let split = lower
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(lower.len());
    let num_str = &lower[..split];
    let unit_str = lower[split..].trim();
    if num_str.is_empty() || num_str == "." {
        return None;
    }
    let val: f64 = num_str.parse().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let mult: f64 = match unit_str {
        "" | "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let bytes = (val * mult).round();
    if !bytes.is_finite() || bytes < 0.0 || bytes > (u64::MAX as f64) {
        return None;
    }
    Some(bytes as u64)
}

fn parse_size_filter_token(token: &str) -> Option<ClipboardSizeRange> {
    let (raw_key, raw_val) = split_filter_colon(token)?;
    let key_lower = raw_key.to_ascii_lowercase();
    if !matches!(key_lower.as_str(), "size" | "sz" | "s") {
        return None;
    }
    let raw = raw_val.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some((left, right)) = raw.split_once("..") {
        let min_bytes = if left.is_empty() {
            None
        } else {
            Some(parse_byte_size(left)?)
        };
        let max_bytes = if right.is_empty() {
            None
        } else {
            Some(parse_byte_size(right)?)
        };
        if min_bytes.is_none() && max_bytes.is_none() {
            return None;
        }
        return Some(ClipboardSizeRange {
            min_bytes,
            max_bytes,
        });
    }
    if let Some(rest) = raw.strip_prefix(">=") {
        return Some(ClipboardSizeRange {
            min_bytes: Some(parse_byte_size(rest)?),
            max_bytes: None,
        });
    }
    if let Some(rest) = raw.strip_prefix("<=") {
        return Some(ClipboardSizeRange {
            min_bytes: None,
            max_bytes: Some(parse_byte_size(rest)?),
        });
    }
    if let Some(rest) = raw.strip_prefix('>') {
        return Some(ClipboardSizeRange {
            min_bytes: Some(parse_byte_size(rest)?.saturating_add(1)),
            max_bytes: None,
        });
    }
    if let Some(rest) = raw.strip_prefix('<') {
        let bound = parse_byte_size(rest)?;
        if bound == 0 {
            // Strictly less than 0 bytes is unsatisfiable.
            return Some(ClipboardSizeRange {
                min_bytes: Some(1),
                max_bytes: Some(0),
            });
        }
        return Some(ClipboardSizeRange {
            min_bytes: None,
            max_bytes: Some(bound - 1),
        });
    }
    let exact = parse_byte_size(raw.strip_prefix('=').unwrap_or(raw))?;
    Some(ClipboardSizeRange {
        min_bytes: Some(exact),
        max_bytes: Some(exact),
    })
}

const DAY_MS: u64 = 86_400_000;

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if is_leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days formula converted to local-day midnight in UTC milliseconds.
fn parse_iso_date_start_ms(raw: &str, tz_offset_secs: i32) -> Option<u64> {
    let mut parts = raw.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some()
        || !(1970..=2100).contains(&y)
        || !(1..=12).contains(&m)
        || d == 0
        || d > days_in_month(y, m)
    {
        return None;
    }
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u32;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + i64::from(doe) - 719_468;
    let tz_ms = i128::from(tz_offset_secs.clamp(-86_400, 86_400)) * 1_000;
    let utc_ms = i128::from(days) * i128::from(DAY_MS) - tz_ms;
    Some(utc_ms.max(0) as u64)
}

enum ParsedTimeToken {
    Range(ClipboardTimeRange),
    UnresolvedRelative,
}

fn start_of_local_day_utc_ms(now_ms: u64, tz_offset_secs: i32) -> u64 {
    let tz_ms = i128::from(tz_offset_secs.clamp(-86_400, 86_400)) * 1_000;
    let day_ms = i128::from(DAY_MS);
    let local_ms = i128::from(now_ms) + tz_ms;
    let local_day_start = local_ms.div_euclid(day_ms) * day_ms;
    (local_day_start - tz_ms).max(0) as u64
}

fn parse_time_filter_token(
    token: &str,
    now_ms: Option<u64>,
    tz_offset_secs: i32,
) -> Option<ParsedTimeToken> {
    let (raw_key, raw_val) = split_filter_colon(token)?;
    let key_lower = raw_key.to_ascii_lowercase();
    if !matches!(
        key_lower.as_str(),
        "modified" | "mtime" | "date" | "time" | "mod" | "m"
    ) {
        return None;
    }
    let raw = raw_val.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }

    match raw.as_str() {
        "today" => {
            return Some(match now_ms {
                Some(now) => ParsedTimeToken::Range(ClipboardTimeRange {
                    min_ms: Some(start_of_local_day_utc_ms(now, tz_offset_secs)),
                    max_ms: None,
                }),
                None => ParsedTimeToken::UnresolvedRelative,
            });
        }
        "yesterday" => {
            return Some(match now_ms {
                Some(now) => {
                    let start_today = start_of_local_day_utc_ms(now, tz_offset_secs);
                    ParsedTimeToken::Range(ClipboardTimeRange {
                        min_ms: Some(start_today.saturating_sub(DAY_MS)),
                        max_ms: Some(start_today.saturating_sub(1)),
                    })
                }
                None => ParsedTimeToken::UnresolvedRelative,
            });
        }
        "week" => {
            return Some(match now_ms {
                Some(now) => ParsedTimeToken::Range(ClipboardTimeRange {
                    min_ms: Some(now.saturating_sub(7 * DAY_MS)),
                    max_ms: None,
                }),
                None => ParsedTimeToken::UnresolvedRelative,
            });
        }
        "month" => {
            return Some(match now_ms {
                Some(now) => ParsedTimeToken::Range(ClipboardTimeRange {
                    min_ms: Some(now.saturating_sub(30 * DAY_MS)),
                    max_ms: None,
                }),
                None => ParsedTimeToken::UnresolvedRelative,
            });
        }
        _ => {}
    }

    if let Some((left, right)) = raw.split_once("..") {
        let min_ms = if left.is_empty() {
            None
        } else {
            Some(parse_iso_date_start_ms(left, tz_offset_secs)?)
        };
        let max_ms = if right.is_empty() {
            None
        } else {
            Some(parse_iso_date_start_ms(right, tz_offset_secs)?.saturating_add(DAY_MS - 1))
        };
        if min_ms.is_none() && max_ms.is_none() {
            return None;
        }
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms,
            max_ms,
        }));
    }
    if let Some(rest) = raw.strip_prefix(">=") {
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: Some(parse_iso_date_start_ms(rest, tz_offset_secs)?),
            max_ms: None,
        }));
    }
    if let Some(rest) = raw.strip_prefix("<=") {
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: None,
            max_ms: Some(parse_iso_date_start_ms(rest, tz_offset_secs)?.saturating_add(DAY_MS - 1)),
        }));
    }
    if let Some(rest) = raw.strip_prefix('>') {
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: Some(parse_iso_date_start_ms(rest, tz_offset_secs)?.saturating_add(DAY_MS)),
            max_ms: None,
        }));
    }
    if let Some(rest) = raw.strip_prefix('<') {
        let day_start = parse_iso_date_start_ms(rest, tz_offset_secs)?;
        if day_start == 0 {
            return Some(ParsedTimeToken::Range(ClipboardTimeRange {
                min_ms: Some(1),
                max_ms: Some(0),
            }));
        }
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: None,
            max_ms: Some(day_start - 1),
        }));
    }
    if let Some(day_start) = parse_iso_date_start_ms(&raw, tz_offset_secs) {
        return Some(ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: Some(day_start),
            max_ms: Some(day_start.saturating_add(DAY_MS - 1)),
        }));
    }

    // Relative window: e.g. 24h, 7d, 2w, 3m, 1y
    let unit = raw.as_bytes().last().copied()?;
    let count: u64 = raw[..raw.len() - 1].parse().ok()?;
    if count == 0 || count > 10_000 {
        return None;
    }
    let unit_ms: u64 = match unit {
        b'h' => 3_600_000,
        b'd' => DAY_MS,
        b'w' => 7 * DAY_MS,
        b'm' => 30 * DAY_MS,
        b'y' => 365 * DAY_MS,
        _ => return None,
    };
    Some(match now_ms {
        Some(now) => ParsedTimeToken::Range(ClipboardTimeRange {
            min_ms: Some(now.saturating_sub(count.saturating_mul(unit_ms))),
            max_ms: None,
        }),
        None => ParsedTimeToken::UnresolvedRelative,
    })
}

fn parse_app_filter_token(token: &str) -> Option<String> {
    let (raw_key, raw_val) = split_filter_colon(token)?;
    let key_lower = raw_key.to_ascii_lowercase();
    if key_lower != "app" && raw_key != "应用" {
        return None;
    }
    let folded = fold_search_text(raw_val.trim());
    (!folded.is_empty()).then_some(folded)
}

/// Parse a raw clipboard query string together with the active UI filter pill, active UI sort,
/// and optional reference clock (`now_ms` in Unix milliseconds, `tz_offset_secs` local UTC offset).
///
/// Explicit inline tokens (`kind:`, `size:`, `time:`/`modified:`, `app:`, `sort:`, CJK prefixes,
/// bare single-word shortcuts, and leading `img <query>` / `图片 <query>` under `All`) override
/// `ui_filter` / `ui_sort` or populate structured filter constraints.
pub fn parse_clipboard_query_at_with_sort(
    raw: &str,
    ui_filter: ClipboardKindFilter,
    ui_sort: SearchSort,
    now_ms: Option<u64>,
    tz_offset_secs: i32,
) -> EffectiveClipboardQuery {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return EffectiveClipboardQuery {
            filter: ui_filter,
            explicit_filter: None,
            text: String::new(),
            terms: Vec::new(),
            size_filter: None,
            time_filter: None,
            app_filter: None,
            sort: ui_sort,
            explicit_sort: None,
        };
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() == 1
        && let Some(bare) = parse_bare_single_word_filter(tokens[0])
    {
        return EffectiveClipboardQuery {
            filter: bare,
            explicit_filter: Some(bare),
            text: String::new(),
            terms: Vec::new(),
            size_filter: None,
            time_filter: None,
            app_filter: None,
            sort: ui_sort,
            explicit_sort: None,
        };
    }

    let mut explicit_filter: Option<ClipboardKindFilter> = None;
    let mut size_filter: Option<ClipboardSizeRange> = None;
    let mut time_filter: Option<ClipboardTimeRange> = None;
    let mut app_filter: Option<String> = None;
    let mut explicit_sort: Option<SearchSort> = None;
    let mut kept_tokens: Vec<&str> = Vec::with_capacity(tokens.len());

    for token in &tokens {
        if let Some((filter, remainder)) = parse_structured_kind_filter_token(token) {
            explicit_filter = Some(filter);
            if let Some(rest) = remainder {
                kept_tokens.push(rest);
            }
            continue;
        }
        if let Some(range) = parse_size_filter_token(token) {
            size_filter = Some(match size_filter {
                Some(prev) => prev.intersect(range),
                None => range,
            });
            continue;
        }
        if let Some(parsed_time) = parse_time_filter_token(token, now_ms, tz_offset_secs) {
            if let ParsedTimeToken::Range(range) = parsed_time {
                time_filter = Some(match time_filter {
                    Some(prev) => prev.intersect(range),
                    None => range,
                });
            }
            continue;
        }
        if let Some(app) = parse_app_filter_token(token) {
            app_filter = Some(app);
            continue;
        }
        if let Some(sort) = SearchSort::parse_token(token) {
            explicit_sort = Some(sort);
            continue;
        }
        kept_tokens.push(token);
    }

    // Natural shorthand `img <query>` / `图片 <query>` when browsing `All` or `Image` without
    // another explicit kind filter. Preserves literal `img` when narrowed to Text/File/Pinned.
    if tokens.len() >= 2
        && matches!(
            ui_filter,
            ClipboardKindFilter::All | ClipboardKindFilter::Image
        )
        && explicit_filter.is_none()
        && (tokens[0].eq_ignore_ascii_case("img") || tokens[0] == "图片")
        && kept_tokens.first().copied() == Some(tokens[0])
    {
        kept_tokens.remove(0);
        explicit_filter = Some(ClipboardKindFilter::Image);
    }

    let text = kept_tokens.join(" ");
    let terms: Vec<String> = kept_tokens
        .iter()
        .map(|tok| fold_search_text(tok))
        .filter(|tok| !tok.is_empty())
        .collect();
    let sort = explicit_sort.unwrap_or(ui_sort);

    EffectiveClipboardQuery {
        filter: explicit_filter.unwrap_or(ui_filter),
        explicit_filter,
        text,
        terms,
        size_filter,
        time_filter,
        app_filter,
        sort,
        explicit_sort,
    }
}

/// Apply UI sort fallback onto an already-parsed [`EffectiveClipboardQuery`], keeping any
/// explicit inline `sort:` token authoritative.
#[inline]
pub fn resolve_clipboard_query_with_sort(
    parsed: &EffectiveClipboardQuery,
    ui_filter: ClipboardKindFilter,
    ui_sort: SearchSort,
) -> EffectiveClipboardQuery {
    let mut out = parsed.clone();
    out.filter = parsed.explicit_filter.unwrap_or(ui_filter);
    out.sort = parsed.explicit_sort.unwrap_or(ui_sort);
    out
}

/// Parse a raw clipboard query string together with the active UI filter pill and optional
/// reference clock (`now_ms` in Unix milliseconds, `tz_offset_secs` local UTC offset).
///
/// Explicit inline filter tokens (`kind:`, `size:`, `time:`/`modified:`, `app:`, `sort:`, CJK prefixes,
/// bare single-word shortcuts, and leading `img <query>` / `图片 <query>` under `All`) override
/// `ui_filter` or populate structured filter constraints.
pub fn parse_clipboard_query_at(
    raw: &str,
    ui_filter: ClipboardKindFilter,
    now_ms: Option<u64>,
    tz_offset_secs: i32,
) -> EffectiveClipboardQuery {
    parse_clipboard_query_at_with_sort(
        raw,
        ui_filter,
        SearchSort::Relevance,
        now_ms,
        tz_offset_secs,
    )
}

/// Parse a raw clipboard query string together with the active UI filter pill.
///
/// Explicit inline filter tokens override `ui_filter`; otherwise `ui_filter` applies.
pub fn parse_clipboard_query(raw: &str, ui_filter: ClipboardKindFilter) -> EffectiveClipboardQuery {
    parse_clipboard_query_at(raw, ui_filter, None, 0)
}

/// Returns `true` when `text` contains at least one CJK / Kana / Hangul character.
pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch,
            '\u{3400}'..='\u{4DBF}' // CJK Unified Ideographs Extension A
                | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs
                | '\u{F900}'..='\u{FAFF}' // CJK Compatibility Ideographs
                | '\u{3040}'..='\u{309F}' // Hiragana
                | '\u{30A0}'..='\u{30FF}' // Katakana
                | '\u{AC00}'..='\u{D7AF}' // Hangul Syllables
                | '\u{20000}'..='\u{2A6DF}' // CJK Unified Ideographs Extension B
        )
    })
}

/// Returns `true` when `query` is eligible for enriched search (file-body lookup and/or
/// text/image semantic scoring).
///
/// Single CJK characters (e.g. `"人"`, `"猫"`, `"车"`) trigger enriched search immediately,
/// while single ASCII letters wait for a second character.
pub fn query_eligible_for_enriched_search(
    query: &EffectiveClipboardQuery,
    allow_file_body: bool,
    allow_text_semantic: bool,
    allow_image_semantic: bool,
) -> bool {
    if !(allow_file_body || allow_text_semantic || allow_image_semantic) {
        return false;
    }
    let trimmed = query.text.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.chars().count() >= 2 || contains_cjk(trimmed)
}

/// Returns `true` when a clipboard item matches the requested [`ClipboardKindFilter`].
#[inline]
pub const fn item_matches_filter(
    kind: ClipboardItemKind,
    pinned: bool,
    filter: ClipboardKindFilter,
) -> bool {
    match filter {
        ClipboardKindFilter::All => true,
        ClipboardKindFilter::Text => matches!(kind, ClipboardItemKind::Text),
        ClipboardKindFilter::Image => matches!(kind, ClipboardItemKind::Image),
        ClipboardKindFilter::File => matches!(kind, ClipboardItemKind::File),
        ClipboardKindFilter::Pinned => pinned,
    }
}

/// Returns `true` when a clipboard item satisfies all structured filters in `query`
/// (`kind`/`pinned`, `size:`, `time:`/`modified:`, and `app:`).
pub fn item_matches_effective_filters(
    kind: ClipboardItemKind,
    pinned: bool,
    captured_at_ms: Option<u64>,
    byte_size: Option<u64>,
    source_app: Option<&str>,
    source_bundle_id: Option<&str>,
    query: &EffectiveClipboardQuery,
) -> bool {
    if !item_matches_filter(kind, pinned, query.filter) {
        return false;
    }
    if let Some(size_range) = query.size_filter {
        let Some(bytes) = byte_size else {
            return false;
        };
        if !size_range.matches(bytes) {
            return false;
        }
    }
    if let Some(time_range) = query.time_filter {
        let Some(ts_ms) = captured_at_ms else {
            return false;
        };
        if !time_range.matches(ts_ms) {
            return false;
        }
    }
    if let Some(app_needle) = query.app_filter.as_deref() {
        let matched_app = source_app.is_some_and(|s| fold_search_text(s).contains(app_needle))
            || source_bundle_id.is_some_and(|s| fold_search_text(s).contains(app_needle));
        if !matched_app {
            return false;
        }
    }
    true
}

fn clean_recent_app_tokens(recent_apps: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for raw in recent_apps {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|c| c.is_whitespace() || c == ':' || c == '：')
        {
            continue;
        }
        let folded = fold_search_text(trimmed);
        if !folded.is_empty() && seen.insert(folded) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Generate shared inline Tab-completion filter hints for clipboard search, mirroring
/// `QueryFilterHints.suggestions` in the main file launcher.
pub fn suggest_clipboard_filter_hints(
    raw: &str,
    recent_apps: &[String],
    is_zh: bool,
) -> Vec<ClipboardFilterHint> {
    if raw.is_empty() || raw.chars().last().is_some_and(char::is_whitespace) {
        return Vec::new();
    }
    let (prefix_base, token) = match raw.rfind(char::is_whitespace) {
        Some(idx) => {
            let ws_len = raw[idx..].chars().next().map_or(1, char::len_utf8);
            let split_at = idx + ws_len;
            (&raw[..split_at], &raw[split_at..])
        }
        None => ("", raw),
    };
    let lower = token.to_lowercase();
    if lower.is_empty() {
        return Vec::new();
    }

    let mk = |code: String, desc: &str, replacement: String, primary: bool| ClipboardFilterHint {
        code,
        desc: desc.to_owned(),
        replacement,
        primary,
    };

    match lower.as_str() {
        "k" | "ki" | "kin" | "kind" | "t" | "ty" | "typ" | "type" => {
            let label = if is_zh { "类型" } else { "Type" };
            return vec![
                mk("kind:".into(), label, format!("{prefix_base}kind:"), true),
                mk(
                    "kind:image".into(),
                    "",
                    format!("{prefix_base}kind:image "),
                    false,
                ),
                mk(
                    "kind:text".into(),
                    "",
                    format!("{prefix_base}kind:text "),
                    false,
                ),
                mk(
                    "kind:file".into(),
                    "",
                    format!("{prefix_base}kind:file "),
                    false,
                ),
                mk(
                    "kind:pin".into(),
                    "",
                    format!("{prefix_base}kind:pin "),
                    false,
                ),
            ];
        }
        "s" | "si" | "siz" | "size" | "sz" => {
            let label = if is_zh { "大小" } else { "Size" };
            return vec![
                mk("size:".into(), label, format!("{prefix_base}size:"), true),
                mk(
                    "size:>100kb".into(),
                    "",
                    format!("{prefix_base}size:>100kb "),
                    false,
                ),
                mk(
                    "size:>1mb".into(),
                    "",
                    format!("{prefix_base}size:>1mb "),
                    false,
                ),
                mk(
                    "size:<10kb".into(),
                    "",
                    format!("{prefix_base}size:<10kb "),
                    false,
                ),
            ];
        }
        "m" | "mo" | "mod" | "modi" | "modif" | "modifi" | "modifie" | "modified" | "mt"
        | "mti" | "mtim" | "mtime" | "ti" | "tim" | "time" | "da" | "dat" | "date" => {
            let label = if is_zh { "时间" } else { "Time" };
            let newest = if is_zh { "最新" } else { "Newest" };
            let oldest = if is_zh { "最早" } else { "Oldest" };
            return vec![
                mk("time:".into(), label, format!("{prefix_base}time:"), true),
                mk(
                    "time:today".into(),
                    "",
                    format!("{prefix_base}time:today "),
                    false,
                ),
                mk(
                    "time:7d".into(),
                    "",
                    format!("{prefix_base}time:7d "),
                    false,
                ),
                mk(
                    "time:30d".into(),
                    "",
                    format!("{prefix_base}time:30d "),
                    false,
                ),
                mk(
                    "time:desc".into(),
                    newest,
                    format!("{prefix_base}time:desc "),
                    false,
                ),
                mk(
                    "time:asc".into(),
                    oldest,
                    format!("{prefix_base}time:asc "),
                    false,
                ),
            ];
        }
        "a" | "ap" | "app" => {
            let label = if is_zh { "来源应用" } else { "App" };
            let mut hints = vec![mk("app:".into(), label, format!("{prefix_base}app:"), true)];
            for app in clean_recent_app_tokens(recent_apps).into_iter().take(3) {
                hints.push(mk(
                    format!("app:{app}"),
                    "",
                    format!("{prefix_base}app:{app} "),
                    false,
                ));
            }
            return hints;
        }
        "img" => {
            let label = if is_zh { "图片" } else { "Image" };
            return vec![mk(
                "kind:image".into(),
                label,
                format!("{prefix_base}kind:image "),
                true,
            )];
        }
        "new" | "newest" => {
            let label = if is_zh { "最新" } else { "Newest" };
            return vec![mk(
                "time:new".into(),
                label,
                format!("{prefix_base}time:new "),
                true,
            )];
        }
        "old" | "oldest" => {
            let label = if is_zh { "最早" } else { "Oldest" };
            return vec![mk(
                "time:old".into(),
                label,
                format!("{prefix_base}time:old "),
                true,
            )];
        }
        _ => {}
    }

    let normalized = lower.replace('：', ":");
    let Some((key, val)) = normalized.split_once(':') else {
        return Vec::new();
    };
    if key.is_empty() {
        return Vec::new();
    }

    // CJK colon prefixes let the user type their search term directly after the colon.
    if matches!(
        key,
        "图片" | "图" | "文本" | "文字" | "文件" | "置顶" | "全部"
    ) {
        return Vec::new();
    }

    let raw_prefix = format!("{key}:");
    if key == "app" {
        let val_folded = fold_search_text(val);
        let matches: Vec<String> = clean_recent_app_tokens(recent_apps)
            .into_iter()
            .filter(|app| {
                let app_folded = fold_search_text(app);
                app_folded.starts_with(&val_folded) && app_folded != val_folded
            })
            .take(5)
            .collect();
        return matches
            .into_iter()
            .enumerate()
            .map(|(idx, app)| {
                mk(
                    format!("{raw_prefix}{app}"),
                    "",
                    format!("{prefix_base}{raw_prefix}{app} "),
                    idx == 0,
                )
            })
            .collect();
    }

    if key == "sort" {
        let presets: &[(&str, &str)] = &[
            ("time", if is_zh { "最新优先" } else { "Newest" }),
            ("time-asc", if is_zh { "最早优先" } else { "Oldest" }),
        ];
        let matches: Vec<(&str, &str)> = presets
            .iter()
            .copied()
            .filter(|(preset, _)| preset.starts_with(val) && *preset != val)
            .collect();
        return matches
            .into_iter()
            .enumerate()
            .map(|(idx, (preset, desc))| {
                mk(
                    format!("{raw_prefix}{preset}"),
                    desc,
                    format!("{prefix_base}{raw_prefix}{preset} "),
                    idx == 0,
                )
            })
            .collect();
    }

    if matches!(key, "time" | "modified" | "mtime" | "date" | "mod" | "m") {
        if matches!(
            val,
            "today"
                | "yesterday"
                | "week"
                | "month"
                | "7d"
                | "30d"
                | "desc"
                | "asc"
                | "new"
                | "old"
                | "newest"
                | "oldest"
                | "latest"
                | "recent"
        ) {
            return Vec::new();
        }
        let newest = if is_zh { "最新" } else { "Newest" };
        let oldest = if is_zh { "最早" } else { "Oldest" };
        let base_presets: &[(&str, &str)] = &[
            ("today", ""),
            ("yesterday", ""),
            ("week", ""),
            ("7d", ""),
            ("30d", ""),
            ("desc", newest),
            ("asc", oldest),
        ];
        let alias_presets: &[(&str, &str)] = &[
            ("new", newest),
            ("old", oldest),
            ("newest", newest),
            ("oldest", oldest),
            ("latest", newest),
            ("recent", newest),
        ];
        let mut matches: Vec<(&str, &str)> = base_presets
            .iter()
            .copied()
            .filter(|(preset, _)| preset.starts_with(val) && *preset != val)
            .collect();
        if !val.is_empty() {
            for &(preset, desc) in alias_presets {
                if preset.starts_with(val) && preset != val {
                    matches.push((preset, desc));
                }
            }
        }
        return matches
            .into_iter()
            .enumerate()
            .map(|(idx, (preset, desc))| {
                mk(
                    format!("{raw_prefix}{preset}"),
                    desc,
                    format!("{prefix_base}{raw_prefix}{preset} "),
                    idx == 0,
                )
            })
            .collect();
    }

    let presets: &[&str] = match key {
        "kind" | "type" | "k" | "t" => &["image", "text", "file", "pin"],
        "size" | "sz" | "s" => &[">100kb", ">1mb", "<10kb", "1kb..100kb"],
        _ => return Vec::new(),
    };

    let matches: Vec<&str> = presets
        .iter()
        .copied()
        .filter(|preset| preset.starts_with(val) && *preset != val)
        .collect();
    matches
        .into_iter()
        .enumerate()
        .map(|(idx, preset)| {
            mk(
                format!("{raw_prefix}{preset}"),
                "",
                format!("{prefix_base}{raw_prefix}{preset} "),
                idx == 0,
            )
        })
        .collect()
}

/// Returns `true` if `haystack` contains every folded term in `terms` (case/diacritic-insensitive).
pub fn matches_all_terms(haystack: &str, terms: &[String]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let folded = fold_search_text(haystack);
    terms.iter().all(|term| folded.contains(term.as_str()))
}

/// Build a compact single-line excerpt (at most `max_chars` characters, plus optional `…`
/// ellipses) centered around the first matching phrase or term in `raw`.
pub fn build_match_excerpt(raw: &str, terms: &[String], max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let compact = collapse_whitespace(raw);
    if compact.is_empty() {
        return None;
    }
    let chars: Vec<char> = compact.chars().collect();
    if chars.len() <= max_chars {
        return Some(compact);
    }

    // Build parallel folded buffer + source char index per folded byte so Unicode case/diacritic
    // expansion maps back to exact character boundaries.
    let mut folded = String::with_capacity(compact.len());
    let mut byte_to_char: Vec<usize> = Vec::with_capacity(compact.len());
    let mut scratch = String::with_capacity(8);
    for (ci, &ch) in chars.iter().enumerate() {
        scratch.clear();
        fold_char_into(ch, &mut scratch);
        folded.push_str(&scratch);
        byte_to_char.resize(folded.len(), ci);
    }

    let phrase = terms.join(" ");
    let match_span = if !phrase.is_empty() {
        folded
            .find(&phrase)
            .map(|start| (start, start + phrase.len()))
    } else {
        None
    }
    .or_else(|| {
        terms
            .iter()
            .filter(|t| !t.is_empty())
            .filter_map(|t| {
                folded
                    .find(t.as_str())
                    .map(|start| (start, start + t.len()))
            })
            .min_by_key(|&(start, _)| start)
    });

    let (match_char_start, match_char_end) = match match_span {
        Some((b_start, b_end)) if b_start < byte_to_char.len() => {
            let cs = byte_to_char[b_start];
            let ce = byte_to_char[b_end.saturating_sub(1).min(byte_to_char.len() - 1)] + 1;
            (cs, ce)
        }
        _ => (0, 0),
    };

    let match_len = match_char_end.saturating_sub(match_char_start);
    let mut win_start = if match_len >= max_chars {
        match_char_start
    } else {
        let context_before = (max_chars - match_len) / 3;
        match_char_start.saturating_sub(context_before)
    };
    let mut win_end = (win_start + max_chars).min(chars.len());
    if win_end == chars.len() {
        win_start = chars.len().saturating_sub(max_chars);
    }
    if win_start > 0 {
        // Snap lightly to a nearby word boundary if within 12 chars of window start.
        if let Some(rel) = chars[win_start..win_end.min(win_start + 12)]
            .iter()
            .position(|c| c.is_whitespace())
            && win_start + rel < match_char_start
        {
            win_start += rel + 1;
            win_end = (win_start + max_chars).min(chars.len());
        }
    }

    let mut out = String::with_capacity(max_chars + 8);
    if win_start > 0 {
        out.push('…');
    }
    let slice: String = chars[win_start..win_end].iter().collect();
    out.push_str(slice.trim());
    if win_end < chars.len() {
        out.push('…');
    }
    Some(out)
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(4096));
    let mut prev_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn extract_filename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
}

fn is_subsequence(haystack: &str, needle: &str) -> bool {
    let mut needle_chars = needle.chars();
    let Some(mut target) = needle_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            match needle_chars.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

/// Score a single clipboard item against a non-empty parsed query.
fn score_lexical_item(
    item: &ClipboardLexicalItem<'_>,
    phrase: &str,
    terms: &[String],
) -> Option<ClipboardSearchHit> {
    let alias_folded = item.alias.map(fold_search_text);
    let source_folded = item.source_app.map(fold_search_text);
    let text_folded = item.text.map(fold_search_text);
    let ocr_folded = item.ocr_text.map(fold_search_text);
    let file_names_folded: Vec<String> = item
        .file_paths
        .iter()
        .map(|p| fold_search_text(extract_filename(p)))
        .collect();
    let file_paths_folded: Vec<String> = item
        .file_paths
        .iter()
        .map(|p| fold_search_text(p))
        .collect();

    // Tier 1: Exact contiguous phrase hit.
    let alias_hit = alias_folded.as_deref().is_some_and(|s| s.contains(phrase));
    let filename_hit = file_names_folded.iter().any(|s| s.contains(phrase));
    if alias_hit || filename_hit {
        return Some(ClipboardSearchHit {
            id: item.id.to_owned(),
            match_kind: ClipboardMatchKind::Exact,
            score: 1.0,
            excerpt: None,
        });
    }

    if let (Some(raw_text), Some(folded_text)) = (item.text, text_folded.as_deref())
        && folded_text.contains(phrase)
    {
        let is_long = raw_text.chars().count() > LONG_TEXT_EXCERPT_THRESHOLD;
        return Some(ClipboardSearchHit {
            id: item.id.to_owned(),
            match_kind: if is_long {
                ClipboardMatchKind::Body
            } else {
                ClipboardMatchKind::Exact
            },
            score: if is_long { 0.90 } else { 0.95 },
            excerpt: if is_long {
                build_match_excerpt(raw_text, terms, DEFAULT_EXCERPT_MAX_CHARS)
            } else {
                None
            },
        });
    }

    let source_hit = source_folded.as_deref().is_some_and(|s| s.contains(phrase));
    let path_hit = file_paths_folded.iter().any(|s| s.contains(phrase));
    if source_hit || path_hit {
        return Some(ClipboardSearchHit {
            id: item.id.to_owned(),
            match_kind: ClipboardMatchKind::Exact,
            score: 0.88,
            excerpt: None,
        });
    }

    if let (Some(raw_ocr), Some(folded_ocr)) = (item.ocr_text, ocr_folded.as_deref())
        && folded_ocr.contains(phrase)
    {
        return Some(ClipboardSearchHit {
            id: item.id.to_owned(),
            match_kind: ClipboardMatchKind::Ocr,
            score: 0.85,
            excerpt: build_match_excerpt(raw_ocr, terms, DEFAULT_EXCERPT_MAX_CHARS),
        });
    }

    // Tier 2: Multi-token AND match across the union of searchable fields.
    if terms.len() > 1 {
        let mut all_matched = true;
        let mut needed_ocr = false;
        let mut matched_text = false;

        for term in terms {
            let t = term.as_str();
            let in_alias = alias_folded.as_deref().is_some_and(|s| s.contains(t));
            let in_file = file_names_folded.iter().any(|s| s.contains(t))
                || file_paths_folded.iter().any(|s| s.contains(t));
            let in_source = source_folded.as_deref().is_some_and(|s| s.contains(t));
            let in_text = text_folded.as_deref().is_some_and(|s| s.contains(t));
            let in_ocr = ocr_folded.as_deref().is_some_and(|s| s.contains(t));

            if !(in_alias || in_file || in_source || in_text || in_ocr) {
                all_matched = false;
                break;
            }
            if in_text {
                matched_text = true;
            }
            if !(in_alias || in_file || in_source || in_text) && in_ocr {
                needed_ocr = true;
            }
        }

        if all_matched {
            if needed_ocr {
                return Some(ClipboardSearchHit {
                    id: item.id.to_owned(),
                    match_kind: ClipboardMatchKind::Ocr,
                    score: 0.72,
                    excerpt: item
                        .ocr_text
                        .and_then(|raw| build_match_excerpt(raw, terms, DEFAULT_EXCERPT_MAX_CHARS)),
                });
            }
            if matched_text
                && let Some(raw_text) = item.text
                && raw_text.chars().count() > LONG_TEXT_EXCERPT_THRESHOLD
            {
                return Some(ClipboardSearchHit {
                    id: item.id.to_owned(),
                    match_kind: ClipboardMatchKind::Body,
                    score: 0.75,
                    excerpt: build_match_excerpt(raw_text, terms, DEFAULT_EXCERPT_MAX_CHARS),
                });
            }
            return Some(ClipboardSearchHit {
                id: item.id.to_owned(),
                match_kind: ClipboardMatchKind::Exact,
                score: 0.78,
                excerpt: None,
            });
        }
    }

    // Tier 3: Single-token subsequence fuzzy fallback (char len >= 2).
    if terms.len() == 1 && terms[0].chars().count() >= 2 {
        let needle = terms[0].as_str();
        let fuzzy_hit = alias_folded
            .as_deref()
            .is_some_and(|s| is_subsequence(s, needle))
            || file_names_folded.iter().any(|s| is_subsequence(s, needle))
            || source_folded
                .as_deref()
                .is_some_and(|s| is_subsequence(s, needle))
            || text_folded
                .as_deref()
                .is_some_and(|s| is_subsequence(s, needle))
            || ocr_folded
                .as_deref()
                .is_some_and(|s| is_subsequence(s, needle));
        if fuzzy_hit {
            return Some(ClipboardSearchHit {
                id: item.id.to_owned(),
                match_kind: ClipboardMatchKind::Fuzzy,
                score: 0.40,
                excerpt: None,
            });
        }
    }

    None
}

#[inline]
fn compare_clipboard_sort_meta(
    sort: SearchSort,
    a_time: Option<u64>,
    a_size: Option<u64>,
    b_time: Option<u64>,
    b_size: Option<u64>,
) -> Ordering {
    let a_t = a_time.filter(|&t| t > 0);
    let b_t = b_time.filter(|&t| t > 0);
    match sort {
        SearchSort::Relevance => Ordering::Equal,
        SearchSort::TimeDesc => a_t
            .is_none()
            .cmp(&b_t.is_none())
            .then_with(|| b_t.cmp(&a_t)),
        SearchSort::TimeAsc => a_t
            .is_none()
            .cmp(&b_t.is_none())
            .then_with(|| a_t.cmp(&b_t)),
        SearchSort::SizeDesc => a_size
            .is_none()
            .cmp(&b_size.is_none())
            .then_with(|| b_size.cmp(&a_size))
            .then_with(|| a_t.is_none().cmp(&b_t.is_none()))
            .then_with(|| b_t.cmp(&a_t)),
        SearchSort::SizeAsc => a_size
            .is_none()
            .cmp(&b_size.is_none())
            .then_with(|| a_size.cmp(&b_size))
            .then_with(|| a_t.is_none().cmp(&b_t.is_none()))
            .then_with(|| b_t.cmp(&a_t)),
    }
}

/// Search clipboard candidates lexically, preserving original recency order within equal score tiers
/// or sorting strictly by `query.sort` when an explicit sort order is active.
pub fn search_clipboard_lexical(
    items: &[ClipboardLexicalCandidate],
    query: &EffectiveClipboardQuery,
    limit: usize,
) -> Vec<ClipboardSearchHit> {
    if limit == 0 || items.is_empty() {
        return Vec::new();
    }

    if query.terms.is_empty() {
        if !query.sort.is_explicit() {
            return items
                .iter()
                .filter(|item| {
                    item_matches_effective_filters(
                        item.kind,
                        item.pinned,
                        item.captured_at_ms,
                        item.byte_size,
                        item.source_app.as_deref(),
                        item.source_bundle_id.as_deref(),
                        query,
                    )
                })
                .take(limit)
                .map(|item| ClipboardSearchHit {
                    id: item.id.clone(),
                    match_kind: ClipboardMatchKind::Exact,
                    score: 1.0,
                    excerpt: None,
                })
                .collect();
        }

        let mut matched: Vec<(usize, &ClipboardLexicalCandidate)> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item_matches_effective_filters(
                    item.kind,
                    item.pinned,
                    item.captured_at_ms,
                    item.byte_size,
                    item.source_app.as_deref(),
                    item.source_bundle_id.as_deref(),
                    query,
                )
            })
            .collect();
        matched.sort_by(|(idx_a, a), (idx_b, b)| {
            compare_clipboard_sort_meta(
                query.sort,
                a.captured_at_ms,
                a.byte_size,
                b.captured_at_ms,
                b.byte_size,
            )
            .then_with(|| idx_a.cmp(idx_b))
        });
        return matched
            .into_iter()
            .take(limit)
            .map(|(_, item)| ClipboardSearchHit {
                id: item.id.clone(),
                match_kind: ClipboardMatchKind::Exact,
                score: 1.0,
                excerpt: None,
            })
            .collect();
    }

    let phrase = query.terms.join(" ");
    let mut scored: Vec<(usize, Option<u64>, Option<u64>, ClipboardSearchHit)> = Vec::new();

    for (recency_idx, candidate) in items.iter().enumerate() {
        if !item_matches_effective_filters(
            candidate.kind,
            candidate.pinned,
            candidate.captured_at_ms,
            candidate.byte_size,
            candidate.source_app.as_deref(),
            candidate.source_bundle_id.as_deref(),
            query,
        ) {
            continue;
        }
        let view = candidate.as_item();
        if let Some(hit) = score_lexical_item(&view, &phrase, &query.terms) {
            scored.push((
                recency_idx,
                candidate.captured_at_ms,
                candidate.byte_size,
                hit,
            ));
        }
    }

    if query.sort.is_explicit() {
        scored.sort_by(|(idx_a, t_a, s_a, _), (idx_b, t_b, s_b, _)| {
            compare_clipboard_sort_meta(query.sort, *t_a, *s_a, *t_b, *s_b)
                .then_with(|| idx_a.cmp(idx_b))
        });
    } else {
        scored.sort_by(|(idx_a, _, _, hit_a), (idx_b, _, _, hit_b)| {
            hit_b
                .score
                .total_cmp(&hit_a.score)
                .then_with(|| idx_a.cmp(idx_b))
        });
    }

    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, _, hit)| hit)
        .collect()
}

/// Fuse lexical clipboard hits with enriched (`FileBody`, `SemanticText`, `SemanticImage`) hits.
///
/// Guarantees:
/// - Strong lexical hits (`Exact`, `Body`, `Ocr`) ALWAYS stay ranked first in their lexical order.
/// - Non-strong enriched hits (`FileBody`, `SemanticText`, `SemanticImage`) are deduplicated by
///   `id`, ordered by priority (`FileBody` >= `SemanticText`/`SemanticImage` by score desc >
///   `Fuzzy`), and appended up to `limit`.
/// - If an `id` appears in both `Fuzzy` (lexical) and `FileBody`/`Semantic*` (enriched), it is
///   upgraded to the enriched hit (with its excerpt and score) rather than kept as `Fuzzy`.
pub fn fuse_clipboard_hits(
    lexical: Vec<ClipboardSearchHit>,
    enriched: Vec<ClipboardSearchHit>,
    limit: usize,
) -> Vec<ClipboardSearchHit> {
    if limit == 0 || (lexical.is_empty() && enriched.is_empty()) {
        return Vec::new();
    }

    let mut strong_lexical: Vec<ClipboardSearchHit> = Vec::new();
    let mut strong_ids: HashSet<String> = HashSet::new();
    let mut weak_lexical: Vec<ClipboardSearchHit> = Vec::new();
    let mut seen_weak: HashSet<String> = HashSet::new();

    for hit in lexical {
        if hit.match_kind.is_strong_lexical() {
            if strong_ids.insert(hit.id.clone()) {
                strong_lexical.push(hit);
            }
        } else if !strong_ids.contains(&hit.id) && seen_weak.insert(hit.id.clone()) {
            weak_lexical.push(hit);
        }
    }

    // Deduplicate enriched hits not already present in strong lexical, keeping the highest
    // priority / highest score per `id`.
    let mut enriched_by_id: HashMap<String, (usize, ClipboardSearchHit)> = HashMap::new();
    for (order, hit) in enriched.into_iter().enumerate() {
        if strong_ids.contains(&hit.id) {
            continue;
        }
        match enriched_by_id.get(&hit.id) {
            Some((_, existing)) => {
                let better = hit
                    .match_kind
                    .enriched_priority()
                    .cmp(&existing.match_kind.enriched_priority())
                    .then_with(|| hit.score.total_cmp(&existing.score))
                    .is_gt();
                if better {
                    enriched_by_id.insert(hit.id.clone(), (order, hit));
                }
            }
            None => {
                enriched_by_id.insert(hit.id.clone(), (order, hit));
            }
        }
    }

    let mut enriched_ranked: Vec<(usize, ClipboardSearchHit)> =
        enriched_by_id.values().cloned().collect();
    enriched_ranked.sort_by(|(ord_a, hit_a), (ord_b, hit_b)| {
        hit_b
            .match_kind
            .enriched_priority()
            .cmp(&hit_a.match_kind.enriched_priority())
            .then_with(|| hit_b.score.total_cmp(&hit_a.score))
            .then_with(|| ord_a.cmp(ord_b))
    });

    let mut out: Vec<ClipboardSearchHit> = Vec::with_capacity(
        limit.min(
            strong_lexical
                .len()
                .saturating_add(enriched_ranked.len())
                .saturating_add(weak_lexical.len()),
        ),
    );

    for hit in strong_lexical {
        if out.len() >= limit {
            return out;
        }
        out.push(hit);
    }

    for (_, hit) in enriched_ranked {
        if out.len() >= limit {
            return out;
        }
        out.push(hit);
    }

    for hit in weak_lexical {
        if out.len() >= limit {
            break;
        }
        if !enriched_by_id.contains_key(&hit.id) {
            out.push(hit);
        }
    }

    out
}

/// Fuse lexical and enriched clipboard hits, optionally sorting all deduplicated hits
/// monotonically by `sort` using `meta_by_id` (`(captured_at_ms, byte_size)`).
///
/// - When `sort == SearchSort::Relevance`, delegates directly to [`fuse_clipboard_hits`].
/// - When `sort.is_explicit()`, deduplicates `lexical` + `enriched` (preferring strong lexical >
///   `FileBody` > `Semantic*` > `Fuzzy` for `match_kind`/excerpt on the same `id`), then sorts all
///   deduplicated hits monotonically by `sort` (`0` timestamp / `None` size last), tie-breaking by
///   match priority, score, and arrival order, and truncates to `limit`.
pub fn fuse_clipboard_hits_sorted(
    lexical: Vec<ClipboardSearchHit>,
    enriched: Vec<ClipboardSearchHit>,
    meta_by_id: &HashMap<String, (u64, Option<u64>)>,
    sort: SearchSort,
    limit: usize,
) -> Vec<ClipboardSearchHit> {
    if !sort.is_explicit() {
        return fuse_clipboard_hits(lexical, enriched, limit);
    }
    if limit == 0 || (lexical.is_empty() && enriched.is_empty()) {
        return Vec::new();
    }

    let mut by_id: HashMap<String, (usize, ClipboardSearchHit)> =
        HashMap::with_capacity(lexical.len().saturating_add(enriched.len()));

    for (order, hit) in lexical.into_iter().chain(enriched).enumerate() {
        match by_id.get(&hit.id) {
            Some((_, existing)) => {
                let better = hit
                    .match_kind
                    .enriched_priority()
                    .cmp(&existing.match_kind.enriched_priority())
                    .then_with(|| hit.score.total_cmp(&existing.score))
                    .is_gt();
                if better {
                    by_id.insert(hit.id.clone(), (order, hit));
                }
            }
            None => {
                by_id.insert(hit.id.clone(), (order, hit));
            }
        }
    }

    let mut combined: Vec<(usize, ClipboardSearchHit)> = by_id.into_values().collect();
    combined.sort_by(|(ord_a, hit_a), (ord_b, hit_b)| {
        let (a_t, a_s) = meta_by_id
            .get(&hit_a.id)
            .copied()
            .map_or((None, None), |(t, s)| (Some(t), s));
        let (b_t, b_s) = meta_by_id
            .get(&hit_b.id)
            .copied()
            .map_or((None, None), |(t, s)| (Some(t), s));
        compare_clipboard_sort_meta(sort, a_t, a_s, b_t, b_s)
            .then_with(|| {
                hit_b
                    .match_kind
                    .enriched_priority()
                    .cmp(&hit_a.match_kind.enriched_priority())
            })
            .then_with(|| hit_b.score.total_cmp(&hit_a.score))
            .then_with(|| ord_a.cmp(ord_b))
    });

    combined
        .into_iter()
        .take(limit)
        .map(|(_, hit)| hit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_text(id: &str, text: &str, pinned: bool) -> ClipboardLexicalCandidate {
        ClipboardLexicalCandidate {
            id: id.to_string(),
            kind: ClipboardItemKind::Text,
            pinned,
            text: Some(text.to_string()),
            ocr_text: None,
            alias: None,
            source_app: None,
            file_paths: Vec::new(),
            captured_at_ms: None,
            byte_size: None,
            source_bundle_id: None,
        }
    }

    #[test]
    fn parses_structured_and_bare_filter_tokens_with_ui_override() {
        let q1 = parse_clipboard_query("type:img 发票", ClipboardKindFilter::Text);
        assert_eq!(q1.filter, ClipboardKindFilter::Image);
        assert_eq!(q1.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(q1.text, "发票");
        assert_eq!(q1.terms, vec!["发票"]);

        let q2 = parse_clipboard_query("图片:发票 2026", ClipboardKindFilter::All);
        assert_eq!(q2.filter, ClipboardKindFilter::Image);
        assert_eq!(q2.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(q2.text, "发票 2026");
        assert_eq!(q2.terms, vec!["发票", "2026"]);

        let q3 = parse_clipboard_query("文本:hello", ClipboardKindFilter::Image);
        assert_eq!(q3.filter, ClipboardKindFilter::Text);
        assert_eq!(q3.text, "hello");
        assert_eq!(q3.terms, vec!["hello"]);

        let q4 = parse_clipboard_query("文件", ClipboardKindFilter::All);
        assert_eq!(q4.filter, ClipboardKindFilter::File);
        assert_eq!(q4.explicit_filter, Some(ClipboardKindFilter::File));
        assert!(q4.text.is_empty());
        assert!(q4.terms.is_empty());

        // Bare shortcut does NOT trigger when there are multiple words.
        let q5 = parse_clipboard_query("文件 报告", ClipboardKindFilter::Text);
        assert_eq!(q5.filter, ClipboardKindFilter::Text);
        assert_eq!(q5.explicit_filter, None);
        assert_eq!(q5.terms, vec!["文件", "报告"]);

        // Explicit `type:all` overrides a narrowed UI filter.
        let q6 = parse_clipboard_query("budget type:all", ClipboardKindFilter::Pinned);
        assert_eq!(q6.filter, ClipboardKindFilter::All);
        assert_eq!(q6.explicit_filter, Some(ClipboardKindFilter::All));
        assert_eq!(q6.terms, vec!["budget"]);

        // Pinned tokens
        let q7 = parse_clipboard_query("置顶:会议", ClipboardKindFilter::All);
        assert_eq!(q7.filter, ClipboardKindFilter::Pinned);
        assert_eq!(q7.terms, vec!["会议"]);

        let q8 = parse_clipboard_query("  ", ClipboardKindFilter::File);
        assert_eq!(q8.filter, ClipboardKindFilter::File);
        assert_eq!(q8.explicit_filter, None);
        assert!(q8.terms.is_empty());
    }

    #[test]
    fn lexical_search_handles_filters_multi_field_and_diacritics_and_excerpts() {
        let long_body = format!(
            "{} quarterly café budget approval details {}",
            "prefix filler words ".repeat(10),
            "trailing notes ".repeat(10)
        );
        let items = vec![
            ClipboardLexicalCandidate {
                id: "c_alias".into(),
                kind: ClipboardItemKind::Text,
                pinned: true,
                text: Some("unrelated snippet".into()),
                ocr_text: None,
                alias: Some("Cafe Budget".into()),
                source_app: Some("Notes".into()),
                file_paths: Vec::new(),
                captured_at_ms: None,
                byte_size: None,
                source_bundle_id: None,
            },
            ClipboardLexicalCandidate {
                id: "c_long".into(),
                kind: ClipboardItemKind::Text,
                pinned: false,
                text: Some(long_body),
                ocr_text: None,
                alias: None,
                source_app: Some("Safari".into()),
                file_paths: Vec::new(),
                captured_at_ms: None,
                byte_size: None,
                source_bundle_id: None,
            },
            ClipboardLexicalCandidate {
                id: "c_img_ocr".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                text: None,
                ocr_text: Some("Receipt Total: $42.00 Café Espresso".into()),
                alias: None,
                source_app: Some("Preview".into()),
                file_paths: Vec::new(),
                captured_at_ms: None,
                byte_size: None,
                source_bundle_id: None,
            },
            ClipboardLexicalCandidate {
                id: "c_file".into(),
                kind: ClipboardItemKind::File,
                pinned: false,
                text: None,
                ocr_text: None,
                alias: None,
                source_app: Some("Finder".into()),
                file_paths: vec!["/Users/alice/Documents/cafe_budget_2026.pdf".into()],
                captured_at_ms: None,
                byte_size: None,
                source_bundle_id: None,
            },
        ];

        // Query with diacritic-free "cafe budget" matches alias (Exact), long body (Body+excerpt),
        // and cross-field/filename.
        let q = parse_clipboard_query("cafe budget", ClipboardKindFilter::All);
        let hits = search_clipboard_lexical(&items, &q, 10);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].id, "c_alias");
        assert_eq!(hits[0].match_kind, ClipboardMatchKind::Exact);
        assert_eq!(hits[1].id, "c_long");
        assert_eq!(hits[1].match_kind, ClipboardMatchKind::Body);
        let excerpt = hits[1].excerpt.as_deref().expect("long body excerpt");
        assert!(excerpt.contains("café budget"));
        assert!(excerpt.chars().count() <= DEFAULT_EXCERPT_MAX_CHARS + 2);
        assert_eq!(hits[2].id, "c_file");
        assert_eq!(hits[2].match_kind, ClipboardMatchKind::Exact);

        // Multi-token AND across source_app + ocr_text emits Ocr with excerpt.
        let q_ocr = parse_clipboard_query("Preview Espresso", ClipboardKindFilter::All);
        let ocr_hits = search_clipboard_lexical(&items, &q_ocr, 10);
        assert_eq!(ocr_hits.len(), 1);
        assert_eq!(ocr_hits[0].id, "c_img_ocr");
        assert_eq!(ocr_hits[0].match_kind, ClipboardMatchKind::Ocr);
        assert!(ocr_hits[0].excerpt.as_deref().unwrap().contains("Espresso"));

        // Filter `type:img` isolates images only.
        let q_img = parse_clipboard_query("type:img", ClipboardKindFilter::All);
        let img_hits = search_clipboard_lexical(&items, &q_img, 10);
        assert_eq!(img_hits.len(), 1);
        assert_eq!(img_hits[0].id, "c_img_ocr");
    }

    #[test]
    fn lexical_search_preserves_recency_within_equal_tiers_and_supports_fuzzy() {
        let items = vec![
            mk_text("newest", "meeting agenda", false),
            mk_text("older", "meeting agenda", false),
            mk_text("fuzzy_only", "quarterly_report_final", false),
        ];

        let q_exact = parse_clipboard_query("meeting", ClipboardKindFilter::All);
        let exact_hits = search_clipboard_lexical(&items, &q_exact, 10);
        assert_eq!(
            exact_hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["newest", "older"]
        );

        let q_fuzzy = parse_clipboard_query("qrf", ClipboardKindFilter::All);
        let fuzzy_hits = search_clipboard_lexical(&items, &q_fuzzy, 10);
        assert_eq!(fuzzy_hits.len(), 1);
        assert_eq!(fuzzy_hits[0].id, "fuzzy_only");
        assert_eq!(fuzzy_hits[0].match_kind, ClipboardMatchKind::Fuzzy);
    }

    #[test]
    fn fuse_keeps_strong_lexical_first_and_upgrades_fuzzy_to_enriched() {
        let lexical = vec![
            ClipboardSearchHit {
                id: "exact_1".into(),
                match_kind: ClipboardMatchKind::Exact,
                score: 1.0,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "ocr_1".into(),
                match_kind: ClipboardMatchKind::Ocr,
                score: 0.85,
                excerpt: Some("ocr text".into()),
            },
            ClipboardSearchHit {
                id: "fuzzy_upgraded".into(),
                match_kind: ClipboardMatchKind::Fuzzy,
                score: 0.40,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "fuzzy_kept".into(),
                match_kind: ClipboardMatchKind::Fuzzy,
                score: 0.40,
                excerpt: None,
            },
        ];

        let enriched = vec![
            // Duplicate of strong lexical: must not duplicate or demote exact_1.
            ClipboardSearchHit {
                id: "exact_1".into(),
                match_kind: ClipboardMatchKind::SemanticText,
                score: 0.99,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "sem_img".into(),
                match_kind: ClipboardMatchKind::SemanticImage,
                score: 0.78,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "fuzzy_upgraded".into(),
                match_kind: ClipboardMatchKind::FileBody,
                score: 0.82,
                excerpt: Some("matched file body excerpt".into()),
            },
            ClipboardSearchHit {
                id: "sem_text".into(),
                match_kind: ClipboardMatchKind::SemanticText,
                score: 0.84,
                excerpt: None,
            },
        ];

        let fused = fuse_clipboard_hits(lexical, enriched, 10);
        let ids: Vec<&str> = fused.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "exact_1",
                "ocr_1",
                "fuzzy_upgraded",
                "sem_text",
                "sem_img",
                "fuzzy_kept"
            ]
        );
        assert_eq!(fused[2].match_kind, ClipboardMatchKind::FileBody);
        assert_eq!(
            fused[2].excerpt.as_deref(),
            Some("matched file body excerpt")
        );
        assert_eq!(fused[5].match_kind, ClipboardMatchKind::Fuzzy);
    }

    #[test]
    fn parse_clipboard_query_at_handles_leading_img_and_all_structured_filters() {
        // 2026-04-01T12:00:00Z
        let now_ms: u64 = 1_775_044_800_000;

        // Leading `img <query>` under All consumes `img` as Image filter.
        let q_img_han =
            parse_clipboard_query_at("img 人", ClipboardKindFilter::All, Some(now_ms), 0);
        assert_eq!(q_img_han.filter, ClipboardKindFilter::Image);
        assert_eq!(q_img_han.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(q_img_han.text, "人");
        assert_eq!(q_img_han.terms, vec!["人"]);

        // Leading `图片 <query>` under All also consumes `图片` as Image filter.
        let q_zh_img =
            parse_clipboard_query_at("图片 人", ClipboardKindFilter::All, Some(now_ms), 0);
        assert_eq!(q_zh_img.filter, ClipboardKindFilter::Image);
        assert_eq!(q_zh_img.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(q_zh_img.text, "人");
        assert_eq!(q_zh_img.terms, vec!["人"]);

        // Under Text tab, `img src` must NOT hijack code search.
        let q_code =
            parse_clipboard_query_at("img src", ClipboardKindFilter::Text, Some(now_ms), 0);
        assert_eq!(q_code.filter, ClipboardKindFilter::Text);
        assert_eq!(q_code.explicit_filter, None);
        assert_eq!(q_code.text, "img src");
        assert_eq!(q_code.terms, vec!["img", "src"]);

        // Combined kind + size + time + app + search keyword.
        let q_all = parse_clipboard_query_at(
            "kind:image size:>100kb time:7d app:wechat 发票",
            ClipboardKindFilter::All,
            Some(now_ms),
            0,
        );
        assert_eq!(q_all.filter, ClipboardKindFilter::Image);
        assert_eq!(q_all.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(
            q_all.size_filter,
            Some(ClipboardSizeRange {
                min_bytes: Some(100 * 1024 + 1),
                max_bytes: None,
            })
        );
        assert_eq!(
            q_all.time_filter,
            Some(ClipboardTimeRange {
                min_ms: Some(now_ms - 7 * DAY_MS),
                max_ms: None,
            })
        );
        assert_eq!(q_all.app_filter.as_deref(), Some("wechat"));
        assert_eq!(q_all.text, "发票");
        assert_eq!(q_all.terms, vec!["发票"]);

        // Fullwidth colons, intersecting size ranges, local timezone `today`, and ISO date range.
        // 2026-03-31T17:00:00Z is 2026-04-01T01:00:00+08:00.
        let utc_17_ms: u64 = 1_774_976_400_000;
        let q_tz = parse_clipboard_query_at(
            "kind：file size：>=1kb size:<=100kb time：today 应用：微信",
            ClipboardKindFilter::All,
            Some(utc_17_ms),
            8 * 3600,
        );
        assert_eq!(q_tz.filter, ClipboardKindFilter::File);
        assert_eq!(
            q_tz.size_filter,
            Some(ClipboardSizeRange {
                min_bytes: Some(1024),
                max_bytes: Some(100 * 1024),
            })
        );
        // 2026-04-01T00:00:00+08:00 == 2026-03-31T16:00:00Z == utc_17_ms - 3_600_000.
        assert_eq!(
            q_tz.time_filter,
            Some(ClipboardTimeRange {
                min_ms: Some(utc_17_ms - 3_600_000),
                max_ms: None,
            })
        );
        assert_eq!(q_tz.app_filter.as_deref(), Some("微信"));

        // Invalid filter values and Windows drive paths stay literal search terms.
        let q_literal = parse_clipboard_query_at(
            "size:bogus time:never s:\\notes\\a.txt https://example.com",
            ClipboardKindFilter::All,
            Some(now_ms),
            0,
        );
        assert_eq!(q_literal.size_filter, None);
        assert_eq!(q_literal.time_filter, None);
        assert_eq!(q_literal.terms.len(), 4);

        // ISO dates resolve even when now_ms is None; relative `time:7d` still strips cleanly.
        let q_iso = parse_clipboard_query(
            "modified:2026-03-01..2026-03-02 time:7d budget",
            ClipboardKindFilter::All,
        );
        assert_eq!(q_iso.text, "budget");
        let range = q_iso.time_filter.expect("ISO date range");
        assert_eq!(
            range.max_ms.unwrap() - range.min_ms.unwrap(),
            2 * DAY_MS - 1
        );
    }

    #[test]
    fn lexical_search_applies_size_time_and_app_filters() {
        let now_ms: u64 = 1_775_044_800_000;
        let items = vec![
            ClipboardLexicalCandidate {
                id: "match_all".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                text: None,
                ocr_text: Some("增值税电子普通发票".into()),
                alias: None,
                source_app: Some("WeChat".into()),
                file_paths: Vec::new(),
                captured_at_ms: Some(now_ms - 2 * DAY_MS),
                byte_size: Some(250 * 1024),
                source_bundle_id: Some("com.tencent.xinWeChat".into()),
            },
            ClipboardLexicalCandidate {
                id: "too_small".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                text: None,
                ocr_text: Some("增值税电子普通发票".into()),
                alias: None,
                source_app: Some("WeChat".into()),
                file_paths: Vec::new(),
                captured_at_ms: Some(now_ms - DAY_MS),
                byte_size: Some(50 * 1024),
                source_bundle_id: Some("com.tencent.xinWeChat".into()),
            },
            ClipboardLexicalCandidate {
                id: "too_old".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                text: None,
                ocr_text: Some("增值税电子普通发票".into()),
                alias: None,
                source_app: Some("WeChat".into()),
                file_paths: Vec::new(),
                captured_at_ms: Some(now_ms - 15 * DAY_MS),
                byte_size: Some(300 * 1024),
                source_bundle_id: Some("com.tencent.xinWeChat".into()),
            },
            ClipboardLexicalCandidate {
                id: "wrong_app".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                text: None,
                ocr_text: Some("增值税电子普通发票".into()),
                alias: None,
                source_app: Some("Safari".into()),
                file_paths: Vec::new(),
                captured_at_ms: Some(now_ms - DAY_MS),
                byte_size: Some(300 * 1024),
                source_bundle_id: Some("com.apple.Safari".into()),
            },
            ClipboardLexicalCandidate {
                id: "bundle_only".into(),
                kind: ClipboardItemKind::Text,
                pinned: false,
                text: Some("bundle id test".into()),
                ocr_text: None,
                alias: None,
                source_app: None,
                file_paths: Vec::new(),
                captured_at_ms: Some(now_ms - 1000),
                byte_size: Some(2048),
                source_bundle_id: Some("com.tencent.xinWeChat".into()),
            },
        ];

        let q = parse_clipboard_query_at(
            "kind:image size:>100kb time:7d app:wechat 发票",
            ClipboardKindFilter::All,
            Some(now_ms),
            0,
        );
        let hits = search_clipboard_lexical(&items, &q, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "match_all");
        assert_eq!(hits[0].match_kind, ClipboardMatchKind::Ocr);

        // Filter-only query matches bundle ID as well as source_app.
        let q_bundle = parse_clipboard_query_at(
            "app:xinwechat size:1kb..5kb",
            ClipboardKindFilter::All,
            Some(now_ms),
            0,
        );
        let bundle_hits = search_clipboard_lexical(&items, &q_bundle, 10);
        assert_eq!(bundle_hits.len(), 1);
        assert_eq!(bundle_hits[0].id, "bundle_only");
    }

    #[test]
    fn suggest_clipboard_filter_hints_matches_prefixes_colons_and_hides_when_complete() {
        let apps = vec![
            "WeChat".to_string(),
            "Safari".to_string(),
            "wechat".to_string(),
            "Google Chrome".to_string(),
            "Notes".to_string(),
        ];

        let h_k = suggest_clipboard_filter_hints("k", &apps, true);
        assert_eq!(h_k[0].code, "kind:");
        assert_eq!(h_k[0].desc, "类型");
        assert!(h_k[0].primary);
        assert_eq!(h_k[1].replacement, "kind:image ");

        let h_kind_colon = suggest_clipboard_filter_hints("cb kind:", &apps, false);
        assert_eq!(h_kind_colon.len(), 4);
        assert_eq!(h_kind_colon[0].code, "kind:image");
        assert_eq!(h_kind_colon[0].replacement, "cb kind:image ");
        assert!(h_kind_colon[0].primary);

        let h_kind_im = suggest_clipboard_filter_hints("kind:im", &apps, false);
        assert_eq!(h_kind_im.len(), 1);
        assert_eq!(h_kind_im[0].code, "kind:image");
        assert_eq!(h_kind_im[0].replacement, "kind:image ");

        let h_s = suggest_clipboard_filter_hints("s", &apps, false);
        assert_eq!(h_s[0].code, "size:");
        assert_eq!(h_s[0].desc, "Size");

        let h_size_colon = suggest_clipboard_filter_hints("size:", &apps, false);
        assert_eq!(h_size_colon.len(), 4);
        assert_eq!(h_size_colon[0].code, "size:>100kb");

        let h_m = suggest_clipboard_filter_hints("m", &apps, true);
        assert_eq!(h_m[0].code, "time:");
        assert_eq!(h_m[0].desc, "时间");

        let h_time_colon = suggest_clipboard_filter_hints("time:", &apps, false);
        assert_eq!(h_time_colon.len(), 7);
        assert_eq!(h_time_colon[0].code, "time:today");
        assert_eq!(h_time_colon[5].code, "time:desc");
        assert_eq!(h_time_colon[6].code, "time:asc");

        let h_a = suggest_clipboard_filter_hints("a", &apps, true);
        assert_eq!(h_a[0].code, "app:");
        assert_eq!(h_a[0].desc, "来源应用");
        // Deduplicated and excludes whitespace-containing `"Google Chrome"`.
        let app_codes: Vec<&str> = h_a.iter().skip(1).map(|h| h.code.as_str()).collect();
        assert_eq!(app_codes, vec!["app:WeChat", "app:Safari", "app:Notes"]);

        let h_app_colon = suggest_clipboard_filter_hints("app:", &apps, false);
        assert_eq!(h_app_colon.len(), 3);
        assert_eq!(h_app_colon[0].code, "app:WeChat");

        let h_app_we = suggest_clipboard_filter_hints("app:we", &apps, false);
        assert_eq!(h_app_we.len(), 1);
        assert_eq!(h_app_we[0].code, "app:WeChat");
        assert_eq!(h_app_we[0].replacement, "app:WeChat ");

        let h_img = suggest_clipboard_filter_hints("img", &apps, true);
        assert_eq!(h_img.len(), 1);
        assert_eq!(h_img[0].code, "kind:image");
        assert_eq!(h_img[0].desc, "图片");
        assert_eq!(h_img[0].replacement, "kind:image ");
        assert!(h_img[0].primary);

        // Completed tokens, trailing space, and CJK colon prefixes return empty.
        assert!(suggest_clipboard_filter_hints("kind:image", &apps, false).is_empty());
        assert!(suggest_clipboard_filter_hints("size:>100kb", &apps, false).is_empty());
        assert!(suggest_clipboard_filter_hints("time:today", &apps, false).is_empty());
        assert!(suggest_clipboard_filter_hints("app:wechat", &apps, false).is_empty());
        assert!(suggest_clipboard_filter_hints("kind: ", &apps, false).is_empty());
        assert!(suggest_clipboard_filter_hints("图片:人", &apps, true).is_empty());
    }

    #[test]
    fn single_cjk_query_is_eligible_for_enriched_search_while_single_ascii_is_not() {
        let q_han = parse_clipboard_query("img 人", ClipboardKindFilter::All);
        assert!(contains_cjk(&q_han.text));
        assert!(query_eligible_for_enriched_search(
            &q_han, false, false, true
        ));
        assert!(!query_eligible_for_enriched_search(
            &q_han, false, false, false
        ));

        let q_ascii_one = parse_clipboard_query("a", ClipboardKindFilter::All);
        assert!(!contains_cjk(&q_ascii_one.text));
        assert!(!query_eligible_for_enriched_search(
            &q_ascii_one,
            true,
            true,
            true
        ));

        let q_ascii_two = parse_clipboard_query("ab", ClipboardKindFilter::All);
        assert!(query_eligible_for_enriched_search(
            &q_ascii_two,
            true,
            true,
            true
        ));

        let q_filter_only = parse_clipboard_query("kind:image", ClipboardKindFilter::All);
        assert!(!query_eligible_for_enriched_search(
            &q_filter_only,
            true,
            true,
            true
        ));
    }

    #[test]
    fn leading_img_shorthand_strips_when_image_pill_already_active_but_preserves_on_text_file_pinned()
     {
        let q_img_pill = parse_clipboard_query("img 人", ClipboardKindFilter::Image);
        assert_eq!(q_img_pill.filter, ClipboardKindFilter::Image);
        assert_eq!(q_img_pill.explicit_filter, Some(ClipboardKindFilter::Image));
        assert_eq!(q_img_pill.text, "人");

        let q_zh_img_pill = parse_clipboard_query("图片 猫", ClipboardKindFilter::Image);
        assert_eq!(q_zh_img_pill.filter, ClipboardKindFilter::Image);
        assert_eq!(q_zh_img_pill.text, "猫");

        // Text / File / Pinned filters keep literal "img" so searching code/docs for "img tag" still works.
        for non_image in [
            ClipboardKindFilter::Text,
            ClipboardKindFilter::File,
            ClipboardKindFilter::Pinned,
        ] {
            let q = parse_clipboard_query("img tag", non_image);
            assert_eq!(q.filter, non_image);
            assert_eq!(q.explicit_filter, None);
            assert_eq!(q.text, "img tag");
        }
    }

    #[test]
    fn clipboard_sort_tokens_ui_fallback_lexical_fusion_and_hints() {
        // Inline sort parsing (last-wins, does not pollute terms, overrides ui_sort).
        let q_inline = parse_clipboard_query_at_with_sort(
            "invoice sort:time sort:time-asc",
            ClipboardKindFilter::All,
            SearchSort::TimeDesc,
            None,
            0,
        );
        assert_eq!(q_inline.sort, SearchSort::TimeAsc);
        assert_eq!(q_inline.explicit_sort, Some(SearchSort::TimeAsc));
        assert_eq!(q_inline.terms, vec!["invoice"]);

        let q_ui = parse_clipboard_query_at_with_sort(
            "invoice",
            ClipboardKindFilter::All,
            SearchSort::TimeAsc,
            None,
            0,
        );
        assert_eq!(q_ui.sort, SearchSort::TimeAsc);
        assert_eq!(q_ui.explicit_sort, None);

        let q_bare = parse_clipboard_query("sort:size-asc", ClipboardKindFilter::All);
        assert_eq!(q_bare.sort, SearchSort::SizeAsc);
        assert!(q_bare.terms.is_empty());

        // Lexical sorting works for BOTH empty terms and keyword queries, with 0/None LAST.
        let mut c1 = mk_text("c1", "invoice alpha", false);
        c1.captured_at_ms = Some(3000);
        c1.byte_size = Some(500);
        let mut c2 = mk_text("c2", "invoice beta", false);
        c2.captured_at_ms = Some(1000);
        c2.byte_size = Some(2000);
        let mut c3 = mk_text("c3", "invoice gamma", false);
        c3.captured_at_ms = Some(0);
        c3.byte_size = None;
        let mut c4 = mk_text("c4", "invoice delta", false);
        c4.captured_at_ms = Some(2000);
        c4.byte_size = Some(100);
        let items = vec![c1, c2, c3, c4];

        let empty_oldest = search_clipboard_lexical(
            &items,
            &parse_clipboard_query("sort:time-asc", ClipboardKindFilter::All),
            4,
        );
        assert_eq!(
            empty_oldest
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            vec!["c2", "c4", "c1", "c3"]
        );

        let kw_newest = search_clipboard_lexical(
            &items,
            &parse_clipboard_query("invoice sort:time", ClipboardKindFilter::All),
            4,
        );
        assert_eq!(
            kw_newest.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["c1", "c4", "c2", "c3"]
        );

        let kw_size_desc = search_clipboard_lexical(
            &items,
            &parse_clipboard_query("invoice sort:size", ClipboardKindFilter::All),
            4,
        );
        assert_eq!(
            kw_size_desc
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            vec!["c2", "c1", "c4", "c3"]
        );

        let kw_size_asc = search_clipboard_lexical(
            &items,
            &parse_clipboard_query("invoice sort:size-asc", ClipboardKindFilter::All),
            4,
        );
        assert_eq!(
            kw_size_asc
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            vec!["c4", "c1", "c2", "c3"]
        );

        // fuse_clipboard_hits_sorted merges lexical + enriched monotonically and upgrades Fuzzy.
        let lexical = vec![
            ClipboardSearchHit {
                id: "c1".into(),
                match_kind: ClipboardMatchKind::Exact,
                score: 1.0,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "c2".into(),
                match_kind: ClipboardMatchKind::Fuzzy,
                score: 0.4,
                excerpt: None,
            },
        ];
        let enriched = vec![
            ClipboardSearchHit {
                id: "c2".into(),
                match_kind: ClipboardMatchKind::FileBody,
                score: 0.9,
                excerpt: Some("file body excerpt".into()),
            },
            ClipboardSearchHit {
                id: "c4".into(),
                match_kind: ClipboardMatchKind::SemanticText,
                score: 0.85,
                excerpt: None,
            },
            ClipboardSearchHit {
                id: "c3".into(),
                match_kind: ClipboardMatchKind::SemanticText,
                score: 0.95,
                excerpt: None,
            },
        ];
        let mut meta = HashMap::new();
        meta.insert("c1".into(), (3000, Some(500)));
        meta.insert("c2".into(), (1000, Some(2000)));
        meta.insert("c3".into(), (0, None));
        meta.insert("c4".into(), (2000, Some(100)));

        let fused = fuse_clipboard_hits_sorted(lexical, enriched, &meta, SearchSort::TimeAsc, 10);
        assert_eq!(
            fused.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["c2", "c4", "c1", "c3"]
        );
        assert_eq!(fused[0].match_kind, ClipboardMatchKind::FileBody);
        assert_eq!(fused[0].excerpt.as_deref(), Some("file body excerpt"));

        // Reused `time:`/`m:` sort hints live alongside filter presets; bare `so` stays quiet,
        // while explicit `sort:` remains silently supported for Everything/GitHub users.
        assert!(suggest_clipboard_filter_hints("so", &[], true).is_empty());

        let hints_time = suggest_clipboard_filter_hints("time", &[], true);
        let codes_time: Vec<&str> = hints_time.iter().map(|h| h.code.as_str()).collect();
        assert_eq!(
            codes_time,
            vec![
                "time:",
                "time:today",
                "time:7d",
                "time:30d",
                "time:desc",
                "time:asc"
            ]
        );
        assert_eq!(hints_time[4].desc, "最新");
        assert_eq!(hints_time[5].desc, "最早");

        let hints_time_d = suggest_clipboard_filter_hints("invoice time:d", &[], false);
        assert_eq!(hints_time_d.len(), 1);
        assert_eq!(hints_time_d[0].code, "time:desc");
        assert_eq!(hints_time_d[0].desc, "Newest");
        assert_eq!(hints_time_d[0].replacement, "invoice time:desc ");

        // Natural alias Tab completions: `time:n` -> `time:new`, `time:o` -> `time:old`,
        // bare `new`/`old`, and complete `time:new`/`time:old` hide cleanly.
        let hints_time_n = suggest_clipboard_filter_hints("invoice time:n", &[], true);
        assert_eq!(hints_time_n[0].code, "time:new");
        assert_eq!(hints_time_n[0].replacement, "invoice time:new ");
        assert!(suggest_clipboard_filter_hints("invoice time:new", &[], true).is_empty());

        let hints_time_o = suggest_clipboard_filter_hints("m:o", &[], false);
        assert_eq!(hints_time_o[0].code, "m:old");
        assert_eq!(hints_time_o[0].replacement, "m:old ");
        assert!(suggest_clipboard_filter_hints("m:old", &[], false).is_empty());

        let hints_bare_new = suggest_clipboard_filter_hints("invoice new", &[], true);
        assert_eq!(hints_bare_new.len(), 1);
        assert_eq!(hints_bare_new[0].code, "time:new");
        assert_eq!(hints_bare_new[0].replacement, "invoice time:new ");

        let hints_bare_old = suggest_clipboard_filter_hints("old", &[], false);
        assert_eq!(hints_bare_old.len(), 1);
        assert_eq!(hints_bare_old[0].code, "time:old");
        assert_eq!(hints_bare_old[0].replacement, "time:old ");

        // Reused `time:7d time:asc` composes filter + sort cleanly on the same prefix.
        let q_combo = parse_clipboard_query("invoice time:7d time:asc", ClipboardKindFilter::All);
        assert_eq!(q_combo.sort, SearchSort::TimeAsc);
        assert_eq!(q_combo.terms, vec!["invoice"]);

        // Silent `sort:` colon completion still works if explicitly typed.
        let hints_colon = suggest_clipboard_filter_hints("invoice sort:", &[], false);
        let codes_colon: Vec<&str> = hints_colon.iter().map(|h| h.code.as_str()).collect();
        assert_eq!(codes_colon, vec!["sort:time", "sort:time-asc"]);
        assert_eq!(hints_colon[0].desc, "Newest");
        assert_eq!(hints_colon[1].desc, "Oldest");

        let hints_fw = suggest_clipboard_filter_hints("sort：", &[], true);
        let codes_fw: Vec<&str> = hints_fw.iter().map(|h| h.code.as_str()).collect();
        assert_eq!(codes_fw, vec!["sort:time", "sort:time-asc"]);
        assert_eq!(hints_fw[0].desc, "最新优先");
        assert_eq!(hints_fw[1].desc, "最早优先");
    }
}
