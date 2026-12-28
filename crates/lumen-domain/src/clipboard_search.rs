//! Single-source-of-truth cross-platform clipboard search engine for Lumen.
//!
//! Pure, deterministic, zero-I/O algorithms shared by macOS (`app/`) and Windows (`windows/`):
//! 1. Structured & bare filter query parsing (`parse_clipboard_query`).
//! 2. Multi-field lexical matching across text, OCR, alias, source app, and file paths
//!    (`search_clipboard_lexical`) with centered context excerpts for long bodies.
//! 3. Priority-preserving fusion of lexical hits with enriched file-body and dense semantic
//!    text/image hits (`fuse_clipboard_hits`).

use serde::{Deserialize, Serialize};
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

/// Parsed clipboard query combining UI filter state with any explicit inline filter token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveClipboardQuery {
    pub filter: ClipboardKindFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_filter: Option<ClipboardKindFilter>,
    pub text: String,
    pub terms: Vec<String>,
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

fn parse_bare_single_word_filter(token: &str) -> Option<ClipboardKindFilter> {
    match token.to_ascii_lowercase().as_str() {
        "图片" | "image" | "img" => Some(ClipboardKindFilter::Image),
        "文本" | "text" => Some(ClipboardKindFilter::Text),
        "文件" | "file" | "files" => Some(ClipboardKindFilter::File),
        "置顶" | "pinned" => Some(ClipboardKindFilter::Pinned),
        _ => None,
    }
}

fn parse_structured_filter_token(token: &str) -> Option<(ClipboardKindFilter, Option<&str>)> {
    let lower_ascii = token.to_ascii_lowercase();
    match lower_ascii.as_str() {
        "type:text" | "t:text" => return Some((ClipboardKindFilter::Text, None)),
        "type:img" | "type:image" | "t:img" | "t:image" => {
            return Some((ClipboardKindFilter::Image, None));
        }
        "type:file" | "type:files" | "t:file" => return Some((ClipboardKindFilter::File, None)),
        "type:pin" | "type:pinned" | "t:pin" => return Some((ClipboardKindFilter::Pinned, None)),
        "type:all" | "t:all" => return Some((ClipboardKindFilter::All, None)),
        _ => {}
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

/// Parse a raw clipboard query string together with the active UI filter pill.
///
/// Explicit inline filter tokens override `ui_filter`; otherwise `ui_filter` applies.
pub fn parse_clipboard_query(raw: &str, ui_filter: ClipboardKindFilter) -> EffectiveClipboardQuery {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return EffectiveClipboardQuery {
            filter: ui_filter,
            explicit_filter: None,
            text: String::new(),
            terms: Vec::new(),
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
        };
    }

    let mut explicit_filter: Option<ClipboardKindFilter> = None;
    let mut kept_tokens: Vec<&str> = Vec::with_capacity(tokens.len());

    for token in tokens {
        if let Some((filter, remainder)) = parse_structured_filter_token(token) {
            explicit_filter = Some(filter);
            if let Some(rest) = remainder {
                kept_tokens.push(rest);
            }
        } else {
            kept_tokens.push(token);
        }
    }

    let text = kept_tokens.join(" ");
    let terms: Vec<String> = kept_tokens
        .iter()
        .map(|tok| fold_search_text(tok))
        .filter(|tok| !tok.is_empty())
        .collect();

    EffectiveClipboardQuery {
        filter: explicit_filter.unwrap_or(ui_filter),
        explicit_filter,
        text,
        terms,
    }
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

/// Search clipboard candidates lexically, preserving original recency order within equal score tiers.
pub fn search_clipboard_lexical(
    items: &[ClipboardLexicalCandidate],
    query: &EffectiveClipboardQuery,
    limit: usize,
) -> Vec<ClipboardSearchHit> {
    if limit == 0 || items.is_empty() {
        return Vec::new();
    }

    if query.terms.is_empty() {
        return items
            .iter()
            .filter(|item| item_matches_filter(item.kind, item.pinned, query.filter))
            .take(limit)
            .map(|item| ClipboardSearchHit {
                id: item.id.clone(),
                match_kind: ClipboardMatchKind::Exact,
                score: 1.0,
                excerpt: None,
            })
            .collect();
    }

    let phrase = query.terms.join(" ");
    let mut scored: Vec<(usize, ClipboardSearchHit)> = Vec::new();

    for (recency_idx, candidate) in items.iter().enumerate() {
        if !item_matches_filter(candidate.kind, candidate.pinned, query.filter) {
            continue;
        }
        let view = candidate.as_item();
        if let Some(hit) = score_lexical_item(&view, &phrase, &query.terms) {
            scored.push((recency_idx, hit));
        }
    }

    scored.sort_by(|(idx_a, hit_a), (idx_b, hit_b)| {
        hit_b
            .score
            .total_cmp(&hit_a.score)
            .then_with(|| idx_a.cmp(idx_b))
    });

    scored.into_iter().take(limit).map(|(_, hit)| hit).collect()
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
}
