//! Single-source-of-truth search result fusion for Lumen (CLI/serve, Windows, and macOS).
//!
//! Pure, deterministic, zero-I/O algorithms for:
//! 1. Lexical lane fusion (`strong name/pinyin` -> `body text` -> optional `weak path` filler)
//!    with deduplication, cross-lane evidence merging, and strong-hit counting.
//! 2. Weighted Reciprocal Rank Fusion (`fuse_rrf_keys`) shared by hybrid lexical+semantic
//!    and RAG retrieval paths.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// Default Reciprocal Rank Fusion smoothing constant (`1 / (k + rank)`).
pub const DEFAULT_RRF_K: f64 = 60.0;

/// User-selectable search result sort order shared across file search, clipboard search,
/// external volumes, and cross-platform FFI boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    #[default]
    Relevance,
    TimeDesc,
    TimeAsc,
    SizeDesc,
    SizeAsc,
}

impl SearchSort {
    /// Parse a single whitespace-delimited sort token (accepting ASCII `:` and full-width `：`).
    ///
    /// Reuses existing `size:` (`s:`/`sz:`) and `modified:`/`time:` (`m:`/`mtime:`/`date:`/`mod:`)
    /// prefixes with disjoint sort values (`desc`/`asc`/`big`/`small`/`new`/`old`), and keeps
    /// `sort:...` as a silent backwards-compatible alias.
    pub fn parse_token(word: &str) -> Option<Self> {
        let lower = word.to_ascii_lowercase();
        let normalized = lower.replace('：', ":");
        let (key, rest) = normalized.split_once(':')?;
        if rest.is_empty() {
            return None;
        }
        match key {
            "size" | "sz" | "s" => match rest {
                "desc" | "big" | "large" | "largest" | "max" | "down" => Some(Self::SizeDesc),
                "asc" | "small" | "smallest" | "min" | "up" => Some(Self::SizeAsc),
                _ => None,
            },
            "time" | "modified" | "mtime" | "date" | "mod" | "m" => match rest {
                "desc" | "new" | "newest" | "latest" | "recent" | "down" => Some(Self::TimeDesc),
                "asc" | "old" | "oldest" | "earliest" | "up" => Some(Self::TimeAsc),
                _ => None,
            },
            "sort" => match rest {
                "relevance" | "default" | "rel" => Some(Self::Relevance),
                "time" | "mtime" | "date" | "new" | "newest" | "recent" | "time-desc"
                | "mtime-desc" | "date-desc" => Some(Self::TimeDesc),
                "time-asc" | "mtime-asc" | "date-asc" | "old" | "oldest" => Some(Self::TimeAsc),
                "size" | "big" | "large" | "largest" | "size-desc" => Some(Self::SizeDesc),
                "size-asc" | "small" | "smallest" => Some(Self::SizeAsc),
                _ => None,
            },
            _ => None,
        }
    }

    /// Canonical inline query token for an explicit sort mode (`None` for `Relevance`).
    #[inline]
    pub const fn canonical_token(self) -> Option<&'static str> {
        match self {
            Self::Relevance => None,
            Self::TimeDesc => Some("time:desc"),
            Self::TimeAsc => Some("time:asc"),
            Self::SizeDesc => Some("size:desc"),
            Self::SizeAsc => Some("size:asc"),
        }
    }

    /// Returns `true` when an explicit time or size sort overrides relevance ranking.
    #[inline]
    pub const fn is_explicit(self) -> bool {
        !matches!(self, Self::Relevance)
    }
}

/// Compare two file search candidates by an explicit [`SearchSort`] with strict `NULLS LAST`
/// semantics for BOTH ascending and descending orders.
///
/// - `TimeDesc` / `TimeAsc`: missing or non-positive `mtime` (`None` or `<= 0`) always sorts last.
/// - `SizeDesc` / `SizeAsc`: directories (`is_dir == true`) and unknown sizes (`size == None`)
///   always sort last; equal sizes tie-break by `mtime` descending.
/// - `Relevance`: returns `Ordering::Equal` so callers preserve relevance order.
#[inline]
pub fn compare_file_sort_meta(
    sort: SearchSort,
    a_mtime: Option<i64>,
    a_size: Option<u64>,
    a_is_dir: bool,
    b_mtime: Option<i64>,
    b_size: Option<u64>,
    b_is_dir: bool,
) -> Ordering {
    match sort {
        SearchSort::Relevance => Ordering::Equal,
        SearchSort::TimeDesc => {
            let a_t = a_mtime.filter(|&t| t > 0);
            let b_t = b_mtime.filter(|&t| t > 0);
            a_t.is_none()
                .cmp(&b_t.is_none())
                .then_with(|| b_t.cmp(&a_t))
        }
        SearchSort::TimeAsc => {
            let a_t = a_mtime.filter(|&t| t > 0);
            let b_t = b_mtime.filter(|&t| t > 0);
            a_t.is_none()
                .cmp(&b_t.is_none())
                .then_with(|| a_t.cmp(&b_t))
        }
        SearchSort::SizeDesc => {
            let a_s = (!a_is_dir).then_some(a_size).flatten();
            let b_s = (!b_is_dir).then_some(b_size).flatten();
            let a_t = a_mtime.unwrap_or(0).max(0);
            let b_t = b_mtime.unwrap_or(0).max(0);
            a_s.is_none()
                .cmp(&b_s.is_none())
                .then_with(|| b_s.cmp(&a_s))
                .then_with(|| b_t.cmp(&a_t))
        }
        SearchSort::SizeAsc => {
            let a_s = (!a_is_dir).then_some(a_size).flatten();
            let b_s = (!b_is_dir).then_some(b_size).flatten();
            let a_t = a_mtime.unwrap_or(0).max(0);
            let b_t = b_mtime.unwrap_or(0).max(0);
            a_s.is_none()
                .cmp(&b_s.is_none())
                .then_with(|| a_s.cmp(&b_s))
                .then_with(|| b_t.cmp(&a_t))
        }
    }
}

/// Sort metadata extracted from a lexical search item for [`fuse_lexical_lanes_sorted`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexicalSortMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub is_dir: bool,
}

/// Returns `true` when `matched_by` represents a weak parent-directory path match
/// that must rank below body-text matches and never suppress semantic recall.
#[inline]
pub fn is_weak_path_match(matched_by: &str) -> bool {
    matched_by == "path"
}

/// Input item for [`fuse_lexical_lanes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexicalItem<T> {
    /// Canonical deduplication key (e.g. exact path on Unix, normalized lowercased path on Windows).
    pub key: String,
    /// `true` when the item matched only via a weak parent-path hit (`matched_by == "path"`).
    pub is_weak_path: bool,
    /// Caller-owned payload.
    pub value: T,
}

/// Options governing [`fuse_lexical_lanes`], [`fuse_lexical_lanes_sorted`], and [`fuse_lexical_order`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LexicalFusionOptions {
    /// Whether weak parent-path matches may fill remaining slots after strong names and body text.
    /// Set to `false` for provisional pre-text UI updates so weak path filler never flashes first.
    pub include_weak_paths: bool,
    /// Maximum number of fused items to return.
    pub limit: usize,
    /// Sort mode applied across deduplicated lexical buckets (`Relevance` preserves lane order).
    pub sort: SearchSort,
}

impl LexicalFusionOptions {
    #[inline]
    pub const fn new(include_weak_paths: bool, limit: usize) -> Self {
        Self {
            include_weak_paths,
            limit,
            sort: SearchSort::Relevance,
        }
    }

    #[inline]
    pub const fn with_sort(mut self, sort: SearchSort) -> Self {
        self.sort = sort;
        self
    }
}

/// Fuse lexical name-lane items and body-text-lane items into canonical tier order:
///
/// 1. Strong name/pinyin hits (`!is_weak_path`), preserving input order, deduplicated by `key`.
///    When a strong-name hit also appears in `text_hits`, `merge_evidence` enriches it in place
///    (e.g. attaching body snippet, `pdf_page`, and `document_stamp`).
/// 2. Body text hits (`text_hits` whose `key` is not already in strong names), preserving input
///    order and deduplicated by `key` — strictly ahead of weak path matches.
/// 3. Weak parent-path hits (`is_weak_path`), included only when `options.include_weak_paths` is
///    `true`, deduplicated against strong names and body hits, filling remaining slots up to
///    `options.limit`.
pub fn fuse_lexical_lanes<T, F>(
    name_hits: Vec<LexicalItem<T>>,
    text_hits: Vec<LexicalItem<T>>,
    options: LexicalFusionOptions,
    mut merge_evidence: F,
) -> Vec<T>
where
    F: FnMut(&mut T, T),
{
    if options.limit == 0 || (name_hits.is_empty() && text_hits.is_empty()) {
        return Vec::new();
    }

    let mut strong_names: Vec<T> = Vec::with_capacity(name_hits.len());
    let mut strong_index: HashMap<String, usize> = HashMap::with_capacity(name_hits.len());
    let mut raw_weak_paths: Vec<(String, T)> = Vec::new();

    for item in name_hits {
        if item.is_weak_path {
            raw_weak_paths.push((item.key, item.value));
        } else if let std::collections::hash_map::Entry::Vacant(entry) =
            strong_index.entry(item.key)
        {
            let idx = strong_names.len();
            entry.insert(idx);
            strong_names.push(item.value);
        }
    }

    let mut seen_text: HashSet<String> = HashSet::with_capacity(text_hits.len());
    let mut body_hits: Vec<T> = Vec::with_capacity(text_hits.len());

    for item in text_hits {
        if !seen_text.insert(item.key.clone()) {
            continue;
        }
        if let Some(&idx) = strong_index.get(&item.key) {
            merge_evidence(&mut strong_names[idx], item.value);
        } else {
            body_hits.push(item.value);
        }
    }

    let capacity = options.limit.min(
        strong_names
            .len()
            .saturating_add(body_hits.len())
            .saturating_add(if options.include_weak_paths {
                raw_weak_paths.len()
            } else {
                0
            }),
    );
    let mut out = Vec::with_capacity(capacity);

    for item in strong_names.into_iter().take(options.limit) {
        out.push(item);
    }

    if out.len() < options.limit {
        let remaining = options.limit - out.len();
        for item in body_hits.into_iter().take(remaining) {
            out.push(item);
        }
    }

    if options.include_weak_paths && out.len() < options.limit {
        let mut seen_weak: HashSet<String> = HashSet::new();
        for (key, value) in raw_weak_paths {
            if out.len() >= options.limit {
                break;
            }
            if !strong_index.contains_key(&key)
                && !seen_text.contains(&key)
                && seen_weak.insert(key)
            {
                out.push(value);
            }
        }
    }

    out
}

/// Fuse lexical name-lane and body-text-lane items with optional explicit sorting.
///
/// - When `options.sort == SearchSort::Relevance`, delegates directly to [`fuse_lexical_lanes`].
/// - When `options.sort.is_explicit()`, deduplicates `name_hits` + `text_hits` by `key`, promotes
///   any weak parent-path name hit that also matches in `text_hits` to direct (`!is_weak_path`)
///   while merging evidence via `merge_evidence`, keeps direct matches ahead of optional weak-path
///   matches, sorts each bucket stably by [`compare_file_sort_meta`] (tie-break by `key`), and
///   truncates to `options.limit`.
pub fn fuse_lexical_lanes_sorted<T, F, M>(
    name_hits: Vec<LexicalItem<T>>,
    text_hits: Vec<LexicalItem<T>>,
    options: LexicalFusionOptions,
    mut merge_evidence: F,
    meta: M,
) -> Vec<T>
where
    F: FnMut(&mut T, T),
    M: Fn(&T) -> LexicalSortMeta,
{
    if !options.sort.is_explicit() {
        return fuse_lexical_lanes(name_hits, text_hits, options, merge_evidence);
    }
    if options.limit == 0 || (name_hits.is_empty() && text_hits.is_empty()) {
        return Vec::new();
    }

    struct Entry<T> {
        key: String,
        is_weak_path: bool,
        value: T,
    }

    let mut entries: Vec<Entry<T>> =
        Vec::with_capacity(name_hits.len().saturating_add(text_hits.len()));
    let mut index_by_key: HashMap<String, usize> =
        HashMap::with_capacity(name_hits.len().saturating_add(text_hits.len()));

    for item in name_hits {
        if let Some(&idx) = index_by_key.get(&item.key) {
            if entries[idx].is_weak_path && !item.is_weak_path {
                entries[idx].is_weak_path = false;
                entries[idx].value = item.value;
            }
        } else {
            let idx = entries.len();
            index_by_key.insert(item.key.clone(), idx);
            entries.push(Entry {
                key: item.key,
                is_weak_path: item.is_weak_path,
                value: item.value,
            });
        }
    }

    let mut seen_text: HashSet<String> = HashSet::with_capacity(text_hits.len());
    for item in text_hits {
        if !seen_text.insert(item.key.clone()) {
            continue;
        }
        if let Some(&idx) = index_by_key.get(&item.key) {
            entries[idx].is_weak_path = false;
            merge_evidence(&mut entries[idx].value, item.value);
        } else {
            let idx = entries.len();
            index_by_key.insert(item.key.clone(), idx);
            entries.push(Entry {
                key: item.key,
                is_weak_path: false,
                value: item.value,
            });
        }
    }

    let mut direct: Vec<(String, LexicalSortMeta, T)> = Vec::with_capacity(entries.len());
    let mut weak: Vec<(String, LexicalSortMeta, T)> = Vec::new();
    for entry in entries {
        let sort_meta = meta(&entry.value);
        if entry.is_weak_path {
            if options.include_weak_paths {
                weak.push((entry.key, sort_meta, entry.value));
            }
        } else {
            direct.push((entry.key, sort_meta, entry.value));
        }
    }

    let sort = options.sort;
    let cmp_bucket = |a: &(String, LexicalSortMeta, T), b: &(String, LexicalSortMeta, T)| {
        compare_file_sort_meta(
            sort,
            a.1.mtime,
            a.1.size_bytes,
            a.1.is_dir,
            b.1.mtime,
            b.1.size_bytes,
            b.1.is_dir,
        )
        .then_with(|| a.0.cmp(&b.0))
    };
    direct.sort_by(cmp_bucket);
    if !weak.is_empty() {
        weak.sort_by(cmp_bucket);
    }

    let capacity = options.limit.min(direct.len().saturating_add(weak.len()));
    let mut out = Vec::with_capacity(capacity);
    for (_, _, value) in direct.into_iter().take(options.limit) {
        out.push(value);
    }
    if out.len() < options.limit {
        let remaining = options.limit - out.len();
        for (_, _, value) in weak.into_iter().take(remaining) {
            out.push(value);
        }
    }
    out
}

/// Count strong lexical hits (excluding weak parent-path filler) for semantic fallback gating.
#[inline]
pub fn strong_lexical_count<T>(items: &[T], is_weak_path: impl Fn(&T) -> bool) -> usize {
    items.iter().filter(|item| !is_weak_path(item)).count()
}

/// Lightweight key descriptor for index-based lexical fusion across FFI boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexicalKeyInput {
    pub key: String,
    #[serde(default)]
    pub is_weak_path: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub is_dir: bool,
}

/// Source lane identifier returned by [`fuse_lexical_order`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LexicalLaneSource {
    Name,
    Text,
}

/// One fused entry referencing the winning input index (and optional merged text hit index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FusedLexicalRef {
    pub source: LexicalLaneSource,
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_text_index: Option<usize>,
}

/// Output of [`fuse_lexical_order`]: ordered source references plus strong-lexical hit count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexicalOrderResult {
    pub items: Vec<FusedLexicalRef>,
    pub strong_count: usize,
}

/// Compute the canonical fused ordering over key-only name and text slices (for FFI / Swift).
pub fn fuse_lexical_order(
    name_hits: &[LexicalKeyInput],
    text_hits: &[LexicalKeyInput],
    options: LexicalFusionOptions,
) -> LexicalOrderResult {
    let name_items = name_hits
        .iter()
        .enumerate()
        .map(|(index, entry)| LexicalItem {
            key: entry.key.clone(),
            is_weak_path: entry.is_weak_path,
            value: (
                FusedLexicalRef {
                    source: LexicalLaneSource::Name,
                    index,
                    merged_text_index: None,
                },
                LexicalSortMeta {
                    mtime: entry.mtime,
                    size_bytes: entry.size_bytes,
                    is_dir: entry.is_dir,
                },
            ),
        })
        .collect();
    let text_items = text_hits
        .iter()
        .enumerate()
        .map(|(index, entry)| LexicalItem {
            key: entry.key.clone(),
            is_weak_path: false,
            value: (
                FusedLexicalRef {
                    source: LexicalLaneSource::Text,
                    index,
                    merged_text_index: None,
                },
                LexicalSortMeta {
                    mtime: entry.mtime,
                    size_bytes: entry.size_bytes,
                    is_dir: entry.is_dir,
                },
            ),
        })
        .collect();

    let items: Vec<FusedLexicalRef> = fuse_lexical_lanes_sorted(
        name_items,
        text_items,
        options,
        |existing, text_item| {
            existing.1.mtime = existing.1.mtime.or(text_item.1.mtime);
            existing.1.size_bytes = existing.1.size_bytes.or(text_item.1.size_bytes);
            existing.1.is_dir = existing.1.is_dir && text_item.1.is_dir;
            if matches!(existing.0.source, LexicalLaneSource::Name)
                && name_hits[existing.0.index].is_weak_path
            {
                existing.0 = text_item.0;
            } else if existing.0.merged_text_index.is_none() {
                existing.0.merged_text_index = Some(text_item.0.index);
            }
        },
        |entry| entry.1,
    )
    .into_iter()
    .map(|(item, _)| item)
    .collect();
    let strong_count = strong_lexical_count(&items, |entry| {
        matches!(entry.source, LexicalLaneSource::Name) && name_hits[entry.index].is_weak_path
    });

    LexicalOrderResult {
        items,
        strong_count,
    }
}

/// Fuse two ranked key lists (lexical + dense semantic) via weighted Reciprocal Rank Fusion:
/// `score(key) = lex_weight / (k + lex_rank) + vec_weight / (k + vec_rank)` (1-based ranks).
/// Returns `(key, fused_score)` sorted by score DESC, preferring lexical matches on exact ties.
pub fn fuse_rrf_keys<K: Eq + Hash + Ord + Clone>(
    lexical: &[K],
    semantic: &[K],
    k: f64,
    lex_weight: f64,
    vec_weight: f64,
) -> Vec<(K, f64)> {
    let k = k.max(1.0);
    let mut scores: HashMap<K, (f64, bool, usize)> =
        HashMap::with_capacity(lexical.len().saturating_add(semantic.len()));
    for (idx, key) in lexical.iter().enumerate() {
        let contrib = lex_weight / (k + (idx + 1) as f64);
        let entry = scores.entry(key.clone()).or_insert((0.0, false, idx));
        entry.0 += contrib;
        entry.1 = true;
    }
    for (idx, key) in semantic.iter().enumerate() {
        let contrib = vec_weight / (k + (idx + 1) as f64);
        let entry = scores
            .entry(key.clone())
            .or_insert((0.0, false, lexical.len() + idx));
        entry.0 += contrib;
    }
    let mut ranked: Vec<(K, f64, bool, usize)> = scores
        .into_iter()
        .map(|(key, (score, in_lex, first_rank))| (key, score, in_lex, first_rank))
        .collect();
    ranked.sort_unstable_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.into_iter().map(|(k, s, _, _)| (k, s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct MockHit {
        path: String,
        matched_by: String,
        snippet: Option<String>,
        pdf_page: Option<u32>,
        document_stamp: Option<String>,
    }

    fn mk_hit(path: &str, matched_by: &str, snippet: Option<&str>) -> LexicalItem<MockHit> {
        LexicalItem {
            key: path.to_string(),
            is_weak_path: is_weak_path_match(matched_by),
            value: MockHit {
                path: path.to_string(),
                matched_by: matched_by.to_string(),
                snippet: snippet.map(str::to_string),
                pdf_page: None,
                document_stamp: None,
            },
        }
    }

    fn merge_mock(existing: &mut MockHit, text: MockHit) {
        if existing.snippet.is_none() {
            existing.snippet = text.snippet;
        }
        if existing.pdf_page.is_none() {
            existing.pdf_page = text.pdf_page;
        }
        if existing.document_stamp.is_none() {
            existing.document_stamp = text.document_stamp;
        }
    }

    #[test]
    fn crowded_weak_paths_never_starve_body_hit() {
        let mut names = vec![mk_hit("/root/青松月报清单.txt", "name", None)];
        for i in 0..70 {
            names.push(mk_hit(
                &format!("/root/青松月报/file_{i:02}.txt"),
                "path",
                None,
            ));
        }
        let texts = vec![mk_hit(
            "/root/会议纪要.md",
            "text",
            Some("讨论青松月报安排"),
        )];

        let fused = fuse_lexical_lanes(
            names,
            texts,
            LexicalFusionOptions::new(true, 24),
            merge_mock,
        );

        assert_eq!(fused.len(), 24);
        assert_eq!(fused[0].path, "/root/青松月报清单.txt");
        assert_eq!(fused[1].path, "/root/会议纪要.md");
        assert_eq!(fused[1].matched_by, "text");
        assert!(fused[2..].iter().all(|h| h.matched_by == "path"));
        assert_eq!(
            strong_lexical_count(&fused, |h| is_weak_path_match(&h.matched_by)),
            2
        );
    }

    #[test]
    fn strong_name_and_text_same_file_merges_evidence_without_duplicating() {
        let names = vec![
            mk_hit("/docs/report.pdf", "name", None),
            mk_hit("/docs/report/child.txt", "path", None),
        ];
        let mut text_report = mk_hit("/docs/report.pdf", "text", Some("quarterly report summary"));
        text_report.value.pdf_page = Some(3);
        text_report.value.document_stamp = Some("1:2:3:4:5".to_string());
        let texts = vec![
            text_report,
            mk_hit("/docs/report/child.txt", "text", Some("child body hit")),
            mk_hit("/docs/other.md", "text", Some("other body hit")),
        ];

        let fused = fuse_lexical_lanes(
            names,
            texts,
            LexicalFusionOptions::new(true, 10),
            merge_mock,
        );

        // report.pdf stays strong-name with merged snippet/page/stamp;
        // child.txt matched weak path + text so it is promoted to body tier and not duplicated.
        assert_eq!(fused.len(), 3);
        assert_eq!(fused[0].path, "/docs/report.pdf");
        assert_eq!(fused[0].matched_by, "name");
        assert_eq!(
            fused[0].snippet.as_deref(),
            Some("quarterly report summary")
        );
        assert_eq!(fused[0].pdf_page, Some(3));
        assert_eq!(fused[0].document_stamp.as_deref(), Some("1:2:3:4:5"));
        assert_eq!(fused[1].path, "/docs/report/child.txt");
        assert_eq!(fused[1].matched_by, "text");
        assert_eq!(fused[2].path, "/docs/other.md");
    }

    #[test]
    fn include_weak_paths_false_hides_provisional_path_filler() {
        let names = vec![
            mk_hit("/root/strong.txt", "name", None),
            mk_hit("/root/dir/weak1.txt", "path", None),
            mk_hit("/root/dir/weak2.txt", "path", None),
        ];
        let texts = vec![mk_hit("/root/body.md", "text", Some("hit"))];

        let fused = fuse_lexical_lanes(
            names,
            texts,
            LexicalFusionOptions::new(false, 10),
            merge_mock,
        );
        assert_eq!(fused.len(), 2);
        assert_eq!(fused[0].path, "/root/strong.txt");
        assert_eq!(fused[1].path, "/root/body.md");
    }

    #[test]
    fn dedup_duplicates_empty_and_zero_limit_edge_cases() {
        let names = vec![
            mk_hit("/a.txt", "name", None),
            mk_hit("/a.txt", "name", None),
            mk_hit("/a.txt", "path", None),
            mk_hit("/w.txt", "path", None),
            mk_hit("/w.txt", "path", None),
        ];
        let texts = vec![
            mk_hit("/b.txt", "text", Some("s1")),
            mk_hit("/b.txt", "text", Some("s2")),
        ];

        assert!(
            fuse_lexical_lanes(
                names.clone(),
                texts.clone(),
                LexicalFusionOptions::new(true, 0),
                merge_mock
            )
            .is_empty()
        );
        assert!(
            fuse_lexical_lanes::<MockHit, _>(
                Vec::new(),
                Vec::new(),
                LexicalFusionOptions::new(true, 10),
                merge_mock
            )
            .is_empty()
        );

        let fused = fuse_lexical_lanes(
            names,
            texts,
            LexicalFusionOptions::new(true, 10),
            merge_mock,
        );
        let paths: Vec<&str> = fused.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths, vec!["/a.txt", "/b.txt", "/w.txt"]);
        assert_eq!(fused[1].snippet.as_deref(), Some("s1"));
    }

    #[test]
    fn lexical_order_reports_merged_indices_and_strong_count() {
        let names = vec![
            LexicalKeyInput {
                key: "/a.txt".into(),
                is_weak_path: false,
                mtime: None,
                size_bytes: None,
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/dir/weak1.txt".into(),
                is_weak_path: true,
                mtime: None,
                size_bytes: None,
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/dir/weak2.txt".into(),
                is_weak_path: true,
                mtime: None,
                size_bytes: None,
                is_dir: false,
            },
        ];
        let texts = vec![
            LexicalKeyInput {
                key: "/a.txt".into(),
                is_weak_path: false,
                mtime: None,
                size_bytes: None,
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/body.md".into(),
                is_weak_path: false,
                mtime: None,
                size_bytes: None,
                is_dir: false,
            },
        ];

        let order = fuse_lexical_order(&names, &texts, LexicalFusionOptions::new(true, 3));
        assert_eq!(order.strong_count, 2);
        assert_eq!(
            order.items,
            vec![
                FusedLexicalRef {
                    source: LexicalLaneSource::Name,
                    index: 0,
                    merged_text_index: Some(0),
                },
                FusedLexicalRef {
                    source: LexicalLaneSource::Text,
                    index: 1,
                    merged_text_index: None,
                },
                FusedLexicalRef {
                    source: LexicalLaneSource::Name,
                    index: 1,
                    merged_text_index: None,
                },
            ]
        );
    }

    #[test]
    fn search_sort_token_parsing_and_nulls_last_comparator() {
        assert_eq!(
            SearchSort::parse_token("sort:relevance"),
            Some(SearchSort::Relevance)
        );
        assert_eq!(
            SearchSort::parse_token("SORT:DEFAULT"),
            Some(SearchSort::Relevance)
        );
        assert_eq!(
            SearchSort::parse_token("sort：rel"),
            Some(SearchSort::Relevance)
        );
        for tok in [
            "sort:time",
            "sort:mtime",
            "sort:date",
            "sort:new",
            "sort:newest",
            "sort:recent",
            "sort:time-desc",
            "sort:mtime-desc",
            "sort:date-desc",
            "SORT：TIME",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::TimeDesc),
                "{tok}"
            );
        }
        for tok in [
            "sort:time-asc",
            "sort:mtime-asc",
            "sort:date-asc",
            "sort:old",
            "sort:oldest",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::TimeAsc),
                "{tok}"
            );
        }
        for tok in [
            "sort:size",
            "sort:big",
            "sort:large",
            "sort:largest",
            "sort:size-desc",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::SizeDesc),
                "{tok}"
            );
        }
        for tok in [
            "sort:size-asc",
            "sort:small",
            "sort:smallest",
            "size:asc",
            "s:asc",
            "s:small",
            "sz:min",
            "size：asc",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::SizeAsc),
                "{tok}"
            );
        }
        for tok in ["size:desc", "s:desc", "s:big", "sz:max", "size：desc"] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::SizeDesc),
                "{tok}"
            );
        }
        for tok in [
            "time:desc",
            "time:new",
            "modified:desc",
            "m:desc",
            "m:new",
            "date:latest",
            "time：desc",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::TimeDesc),
                "{tok}"
            );
        }
        for tok in [
            "time:asc",
            "time:old",
            "modified:asc",
            "m:asc",
            "m:old",
            "date:oldest",
            "m：asc",
        ] {
            assert_eq!(
                SearchSort::parse_token(tok),
                Some(SearchSort::TimeAsc),
                "{tok}"
            );
        }
        // Filter values on size:/modified:/time: must NOT parse as sort tokens.
        for non_sort in [
            "sort:unknown",
            "time",
            "size:>10mb",
            "s:<1mb",
            "modified:7d",
            "m:today",
            "time:2026-01-01",
            "c:\\users\\foo",
        ] {
            assert_eq!(SearchSort::parse_token(non_sort), None, "{non_sort}");
        }

        assert_eq!(SearchSort::Relevance.canonical_token(), None);
        assert_eq!(SearchSort::TimeDesc.canonical_token(), Some("time:desc"));
        assert_eq!(SearchSort::TimeAsc.canonical_token(), Some("time:asc"));
        assert_eq!(SearchSort::SizeDesc.canonical_token(), Some("size:desc"));
        assert_eq!(SearchSort::SizeAsc.canonical_token(), Some("size:asc"));

        // NULLS LAST in BOTH Asc and Desc for time and size (including dirs and mtime<=0).
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::TimeDesc,
                Some(100),
                None,
                false,
                Some(0),
                None,
                false
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::TimeAsc,
                Some(100),
                None,
                false,
                None,
                None,
                false
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::TimeAsc,
                Some(100),
                None,
                false,
                Some(200),
                None,
                false
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::SizeDesc,
                Some(50),
                Some(100),
                false,
                Some(999),
                Some(500),
                true
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::SizeAsc,
                Some(50),
                Some(100),
                false,
                Some(999),
                None,
                false
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::SizeAsc,
                Some(50),
                Some(100),
                false,
                Some(999),
                Some(200),
                false
            ),
            Ordering::Less
        );
        // Tie-break equal size by newer mtime first.
        assert_eq!(
            compare_file_sort_meta(
                SearchSort::SizeAsc,
                Some(200),
                Some(100),
                false,
                Some(100),
                Some(100),
                false
            ),
            Ordering::Less
        );
    }

    #[test]
    fn fuse_lexical_order_sorted_merges_monotonically_and_promotes_weak_path_body_hit() {
        let names = vec![
            LexicalKeyInput {
                key: "/small-name.txt".into(),
                is_weak_path: false,
                mtime: Some(100),
                size_bytes: Some(100),
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/dir/promoted.txt".into(),
                is_weak_path: true,
                mtime: Some(500),
                size_bytes: Some(5000),
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/dir/weak-huge.bin".into(),
                is_weak_path: true,
                mtime: Some(900),
                size_bytes: Some(9_000_000),
                is_dir: false,
            },
        ];
        let texts = vec![
            LexicalKeyInput {
                key: "/dir/promoted.txt".into(),
                is_weak_path: false,
                mtime: Some(500),
                size_bytes: None,
                is_dir: false,
            },
            LexicalKeyInput {
                key: "/big-body.md".into(),
                is_weak_path: false,
                mtime: Some(200),
                size_bytes: Some(10_000),
                is_dir: false,
            },
        ];

        let order = fuse_lexical_order(
            &names,
            &texts,
            LexicalFusionOptions::new(true, 10).with_sort(SearchSort::SizeDesc),
        );
        // Direct bucket sorted by size DESC: /big-body.md (10k) -> /dir/promoted.txt (5k, promoted!) -> /small-name.txt (100),
        // then weak bucket: /dir/weak-huge.bin (9M stays behind direct matches!).
        assert_eq!(order.strong_count, 3);
        assert_eq!(
            order.items,
            vec![
                FusedLexicalRef {
                    source: LexicalLaneSource::Text,
                    index: 1,
                    merged_text_index: None,
                },
                FusedLexicalRef {
                    source: LexicalLaneSource::Text,
                    index: 0,
                    merged_text_index: None,
                },
                FusedLexicalRef {
                    source: LexicalLaneSource::Name,
                    index: 0,
                    merged_text_index: None,
                },
                FusedLexicalRef {
                    source: LexicalLaneSource::Name,
                    index: 2,
                    merged_text_index: None,
                },
            ]
        );
    }

    #[test]
    fn fuse_rrf_keys_boosts_dual_evidence_and_breaks_ties_for_lexical() {
        let lex = vec!["a", "b", "c"];
        let sem = vec!["c", "d", "a"];
        let fused = fuse_rrf_keys(&lex, &sem, DEFAULT_RRF_K, 1.0, 1.0);
        // "a" (lex #1 + sem #3) and "c" (lex #3 + sem #1) have identical dual RRF score;
        // both outrank single-lane "b" and "d", and "a" beats "c" on earlier lexical rank.
        assert_eq!(fused[0].0, "a");
        assert_eq!(fused[1].0, "c");
        assert_eq!(fused[2].0, "b");
        assert_eq!(fused[3].0, "d");
        assert!(fused[0].1 > fused[2].1);
        assert!((fused[2].1 - fused[3].1).abs() < 1e-12);
    }
}
