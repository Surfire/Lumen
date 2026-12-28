//! Unified search query orchestration across calculator, FX, apps, commands, and files.

use crate::apps::{AppCatalog, normalize_text, score_candidate};
use crate::bookmarks::{BookmarkLibrary, IndexedBookmark};
use crate::browser_tabs::{BrowserTabCache, RankedPlatformTab};
use crate::calc;
use crate::clipboard::ClipboardHistoryStore;
use crate::currency::CurrencyRateSnapshot;
use crate::dictionary::{self, DictionaryEntry};
use crate::engine::EngineHandle;
use crate::frecency::FrecencyStore;
use crate::icons::FileIconCache;
use crate::protocol::{
    ClipboardItemView, IndexStatusView, ResultKind, ResultRow, ScopeBreadcrumb, ScriptEntryView,
    SearchDiagnostic, SearchDiagnosticKind, SnippetItemView,
};
use crate::scripts::ScriptCatalog;
use crate::selection::CapturedContext;
use crate::settings::WinSettings;
use crate::snippets::SnippetLibrary;
use crate::translation;
use crate::window_mgmt;
use lumen::{Hit, Mode};
use lumen_domain::SearchSort;
use lumen_domain::search_fusion::{
    LexicalFusionOptions, LexicalItem, LexicalSortMeta, fuse_lexical_lanes,
    fuse_lexical_lanes_sorted, is_weak_path_match, strong_lexical_count,
};
use std::collections::{HashMap, HashSet};

const MAX_RESULTS: usize = 24;

/// Progressive relevance-driven page tiers for explicit `img` / `图` image search.
pub const IMAGE_SEARCH_LIMITS: &[usize] = &[48, 96, 160, 240];

/// Initial limit requested for explicit `img` / `图` image search (`48`).
pub const INITIAL_IMAGE_SEARCH_LIMIT: usize = IMAGE_SEARCH_LIMITS[0];

/// Returns the next progressive image search tier strictly above `current`, or `None` at `240`.
pub fn next_image_search_limit(current: usize) -> Option<usize> {
    IMAGE_SEARCH_LIMITS
        .iter()
        .copied()
        .find(|&tier| tier > current)
}

/// Returns `true` when `raw_hit_count` filled `requested_limit` and a higher tier remains.
pub fn has_more_image_results(raw_hit_count: usize, requested_limit: usize) -> bool {
    requested_limit > 0
        && raw_hit_count >= requested_limit
        && next_image_search_limit(requested_limit).is_some()
}

/// Current query text, folder scope breadcrumbs, and optional explicit search mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryState {
    pub query: String,
    pub scope_stack: Vec<ScopeBreadcrumb>,
    pub mode: Option<String>,
}

/// Borrowed runtime services evaluated during unified launcher search.
pub struct SearchServices<'a> {
    pub engine: &'a EngineHandle,
    pub apps: &'a AppCatalog,
    pub file_icons: &'a FileIconCache,
    pub settings: &'a WinSettings,
    pub currency_rates: &'a CurrencyRateSnapshot,
    pub snippets: &'a SnippetLibrary,
    pub clipboard: &'a ClipboardHistoryStore,
    pub bookmarks: &'a BookmarkLibrary,
    pub scripts: &'a ScriptCatalog,
    pub captured_context: Option<&'a CapturedContext>,
    pub resolved_locale: Option<&'a str>,
}

/// Evaluation options controlling fast-lane execution, icon caching, and frecency ranking.
#[derive(Clone, Copy, Debug, Default)]
pub struct SearchEvalOptions<'a> {
    pub cached_icons_only: bool,
    pub fast_lane_only: bool,
    pub include_semantic: bool,
    pub frecency: Option<&'a FrecencyStore>,
    pub browser_tabs: Option<&'a BrowserTabCache>,
    pub now_ms: u64,
    pub image_limit: usize,
    pub file_sort: SearchSort,
}

struct SearchServicesOpt<'a> {
    engine: &'a EngineHandle,
    apps: &'a AppCatalog,
    file_icons: &'a FileIconCache,
    settings: &'a WinSettings,
    currency_rates: &'a CurrencyRateSnapshot,
    snippets: Option<&'a SnippetLibrary>,
    clipboard: Option<&'a ClipboardHistoryStore>,
    bookmarks: Option<&'a BookmarkLibrary>,
    scripts: Option<&'a ScriptCatalog>,
    captured_context: Option<&'a CapturedContext>,
    resolved_locale: Option<&'a str>,
}

/// Evaluates `state` against the engine, app catalog, and settings to produce ranked `ResultRow`s.
pub fn evaluate_search(
    state: &QueryState,
    engine: &EngineHandle,
    apps: &AppCatalog,
    settings: &WinSettings,
) -> Vec<ResultRow> {
    let file_icons = FileIconCache::new();
    let currency_rates = CurrencyRateSnapshot::fallback();
    let services = SearchServicesOpt {
        engine,
        apps,
        file_icons: &file_icons,
        settings,
        currency_rates: &currency_rates,
        snippets: None,
        clipboard: None,
        bookmarks: None,
        scripts: None,
        captured_context: None,
        resolved_locale: settings.locale.as_deref(),
    };
    evaluate_search_core(state, &services, SearchEvalOptions::default()).0
}

/// Evaluates `state` against all Phase 3 launcher services (`file_icons`, FX, snippets,
/// clipboard, bookmarks, scripts, window commands, dictionary, AI triggers, and files).
pub fn evaluate_search_with_services(
    state: &QueryState,
    services: &SearchServices<'_>,
) -> Vec<ResultRow> {
    evaluate_search_with_options(state, services, SearchEvalOptions::default())
}

/// Evaluates `state` against all launcher services with explicit [`SearchEvalOptions`].
pub fn evaluate_search_with_options(
    state: &QueryState,
    services: &SearchServices<'_>,
    options: SearchEvalOptions<'_>,
) -> Vec<ResultRow> {
    evaluate_search_with_diagnostics(state, services, options).0
}

/// Evaluates `state` against all launcher services and returns both ranked rows and any
/// structured [`SearchDiagnostic`] derived from real engine errors and cached index status
/// (zero additional hot-path SQLite queries).
pub fn evaluate_search_with_diagnostics(
    state: &QueryState,
    services: &SearchServices<'_>,
    options: SearchEvalOptions<'_>,
) -> (Vec<ResultRow>, Option<SearchDiagnostic>) {
    let opt = SearchServicesOpt {
        engine: services.engine,
        apps: services.apps,
        file_icons: services.file_icons,
        settings: services.settings,
        currency_rates: services.currency_rates,
        snippets: Some(services.snippets),
        clipboard: Some(services.clipboard),
        bookmarks: Some(services.bookmarks),
        scripts: Some(services.scripts),
        captured_context: services.captured_context,
        resolved_locale: services.resolved_locale,
    };
    evaluate_search_core(state, &opt, options)
}

/// Pure zero-I/O classifier distinguishing engine failure, active initial indexing, and
/// scope/permission gaps from ordinary zero-match searches.
pub fn diagnose_search_state(
    query: &str,
    engine_error: Option<&str>,
    status: &IndexStatusView,
    has_file_hits: bool,
    is_zh: bool,
) -> Option<SearchDiagnostic> {
    if let Some(err) = engine_error.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(SearchDiagnostic {
            kind: SearchDiagnosticKind::EngineError,
            title: if is_zh {
                "本地搜索引擎暂时异常"
            } else {
                "Search engine temporarily unavailable"
            }
            .to_string(),
            detail: if is_zh {
                format!("文件检索返回错误：{err}（可前往设置检查索引状态）")
            } else {
                format!("File search error: {err} (check Index Status in Settings)")
            },
            action_tab: Some("about".to_string()),
        });
    }
    if !status.file_indexing_enabled {
        return None;
    }
    if query.trim().is_empty() || has_file_hits {
        return None;
    }
    if status.total_items == 0
        && (status.indexing
            || status.scan_progress.is_some()
            || status.watcher_state.eq_ignore_ascii_case("starting"))
    {
        return Some(SearchDiagnostic {
            kind: SearchDiagnosticKind::Indexing,
            title: if is_zh {
                "正在建立本地文件索引…"
            } else {
                "Building local file index…"
            }
            .to_string(),
            detail: if is_zh {
                "索引构建完成后文件结果会自动出现，你仍可先启动应用或运行命令。"
            } else {
                "File matches will appear automatically once indexing catches up. Apps and commands remain ready."
            }
            .to_string(),
            action_tab: Some("index".to_string()),
        });
    }
    if status.total_items == 0 || status.entries_unreadable > 0 || status.unverified > 0 {
        let gap_count = status.entries_unreadable.saturating_add(status.unverified);
        return Some(SearchDiagnostic {
            kind: SearchDiagnosticKind::ScopeRestricted,
            title: if status.total_items == 0 {
                if is_zh {
                    "当前索引范围尚未收录文件"
                } else {
                    "No files indexed in current scope"
                }
            } else if is_zh {
                "部分目录因范围或权限受限未完全收录"
            } else {
                "Some folders were skipped due to scope or permissions"
            }
            .to_string(),
            detail: if status.total_items == 0 {
                if is_zh {
                    "请检查索引目录范围设置或触发一次索引刷新。".to_string()
                } else {
                    "Check indexed folder scope in Settings or run an index refresh.".to_string()
                }
            } else if is_zh {
                format!("有 {gap_count} 处受限/待核验条目；可在设置中检查目录范围与权限。")
            } else {
                format!(
                    "{gap_count} unreadable or unverified entries; review folder scope and permissions in Settings."
                )
            },
            action_tab: Some("index".to_string()),
        });
    }
    None
}

/// For duplicate file titles in `rows`, replaces `subtitle` with the shortest parent path
/// suffix that uniquely disambiguates every sibling (preserving full path in `row.path`).
pub fn disambiguate_file_subtitles(rows: &mut [ResultRow]) {
    let mut by_title: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, row) in rows.iter().enumerate() {
        if row.kind == ResultKind::File && row.path.is_some() {
            by_title
                .entry(row.title.to_ascii_lowercase())
                .or_default()
                .push(idx);
        }
    }
    for indices in by_title.values() {
        if indices.len() < 2 {
            continue;
        }
        let parents: Vec<String> = indices
            .iter()
            .map(|&idx| parent_display(rows[idx].path.as_deref().unwrap_or("")))
            .collect();
        let sep = if parents.iter().any(|p| p.contains('\\')) {
            '\\'
        } else {
            '/'
        };
        let split_segs: Vec<Vec<&str>> = parents
            .iter()
            .map(|p| {
                p.split(['\\', '/'])
                    .filter(|seg| !seg.is_empty())
                    .collect::<Vec<_>>()
            })
            .collect();
        let max_depth = split_segs.iter().map(Vec::len).max().unwrap_or(0);
        if max_depth == 0 {
            continue;
        }
        let mut chosen_depth = max_depth;
        for depth in 1..=max_depth {
            let mut seen = HashSet::with_capacity(split_segs.len());
            let mut all_unique = true;
            for segs in &split_segs {
                let start = segs.len().saturating_sub(depth);
                let tail = segs[start..].join(&sep.to_string()).to_ascii_lowercase();
                if !seen.insert(tail) {
                    all_unique = false;
                    break;
                }
            }
            if all_unique {
                chosen_depth = depth;
                break;
            }
        }
        for (pos, &idx) in indices.iter().enumerate() {
            let segs = &split_segs[pos];
            if segs.is_empty() {
                continue;
            }
            if chosen_depth >= segs.len() {
                rows[idx].subtitle = parents[pos].clone();
            } else {
                let start = segs.len() - chosen_depth;
                let tail = segs[start..].join(&sep.to_string());
                rows[idx].subtitle = format!("…{sep}{tail}");
            }
        }
    }
}

/// Returns the stable frecency tracking key for an activatable `ResultRow`, if applicable.
pub fn frecency_key_for_row(row: &ResultRow) -> Option<&str> {
    match row.kind {
        ResultKind::App => Some(row.id.as_str()),
        ResultKind::File | ResultKind::QuickSwitchFolder | ResultKind::Bookmark => {
            row.path.as_deref()
        }
        ResultKind::Snippet
        | ResultKind::Script
        | ResultKind::SystemAction
        | ResultKind::Settings
        | ResultKind::WindowAction => Some(row.id.as_str()),
        ResultKind::Calculation
        | ResultKind::ClipboardItem
        | ResultKind::BrowserTab
        | ResultKind::Dictionary
        | ResultKind::Translation
        | ResultKind::QuickAnswer
        | ResultKind::WebQuicklink
        | ResultKind::CommandHint => None,
    }
}

pub(crate) fn apply_frecency_bonus(
    base_score: i32,
    row: &ResultRow,
    frecency: Option<&FrecencyStore>,
    now_ms: u64,
) -> i32 {
    let Some(store) = frecency else {
        return base_score;
    };
    let Some(key) = frecency_key_for_row(row) else {
        return base_score;
    };
    let bonus = store.bonus_for(key, now_ms);
    if bonus <= 0 {
        return base_score;
    }
    if base_score >= 100 {
        base_score + bonus
    } else {
        (base_score + bonus).min(109)
    }
}

pub(crate) fn score_for_hit(hit: &Hit) -> i32 {
    if hit.matched_by == "path" {
        62
    } else if hit.matched_by == "semantic" {
        68
    } else {
        79
    }
}

/// Describes the parsed file/semantic portion of a query for background Lane 2 execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lane2FilePlan {
    pub engine_query: String,
    pub highlight_terms: Vec<String>,
    pub allow_name: bool,
    pub allow_text: bool,
    pub allow_semantic: bool,
    pub is_image_query: Option<String>,
    pub is_tab_query: Option<String>,
    pub allow_tab_blend: bool,
    pub scoped_mode: bool,
    pub effective_sort: SearchSort,
}

/// Output of fusing Windows Lane 1 rows with background `Mode::Name` and `Mode::Text` hits.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) struct Lane2LexicalFusion {
    /// Final merged rows (non-file rows + fused file rows + optional trailing `ai:nl-suggest`),
    /// capped at `limit`.
    pub rows: Vec<ResultRow>,
    /// Normalized paths (`normalize_cmp_path`) of rows currently in `rows` that came from weak
    /// parent-path matches (`matched_by == "path"`).
    pub weak_path_keys: HashSet<String>,
    /// Strong lexical file/text hit count (excluding weak `path` filler) for semantic gating.
    pub strong_lexical_count: usize,
}

/// Fuse Windows Lane 1 rows with `Mode::Name` and `Mode::Text` file hits via the shared
/// `lumen_domain::search_fusion` engine (`fuse_lexical_lanes` for relevance, or
/// `fuse_lexical_lanes_sorted` with zero frecency re-ranking for explicit time/size sorts).
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fuse_lane2_lexical_rows(
    lane1_rows: Vec<ResultRow>,
    name_hits: Vec<Hit>,
    text_hits: Vec<Hit>,
    highlight_terms: &[String],
    file_icons: &FileIconCache,
    is_zh: bool,
    frecency: Option<&FrecencyStore>,
    now_ms: u64,
    limit: usize,
    sort: SearchSort,
) -> Lane2LexicalFusion {
    if limit == 0 {
        return Lane2LexicalFusion {
            rows: Vec::new(),
            weak_path_keys: HashSet::new(),
            strong_lexical_count: 0,
        };
    }

    let mut icon_by_key: HashMap<String, String> = HashMap::new();
    let mut trailing_nl: Option<ResultRow> = None;
    let mut fallback_rows: Vec<ResultRow> = Vec::new();
    let mut non_file_rows: Vec<ResultRow> = Vec::new();
    let mut non_file_paths: HashSet<String> = HashSet::new();

    for row in lane1_rows {
        if let (Some(path), Some(icon)) = (row.path.as_deref(), row.icon_data_uri.as_ref()) {
            icon_by_key.insert(normalize_cmp_path(path), icon.clone());
        }
        if sort.is_explicit() {
            continue;
        }
        if row.id == "ai:nl-suggest" {
            trailing_nl = Some(row);
        } else if is_web_fallback_row(&row) {
            fallback_rows.push(row);
        } else if row.kind != ResultKind::File {
            if matches!(row.kind, ResultKind::App | ResultKind::QuickSwitchFolder)
                && let Some(path) = row.path.as_deref()
            {
                non_file_paths.insert(normalize_cmp_path(path));
            }
            non_file_rows.push(row);
        }
    }

    let nl_slots = usize::from(trailing_nl.is_some());
    let max_non_file = limit.saturating_sub(nl_slots);
    non_file_rows.truncate(max_non_file);
    let file_limit = limit
        .saturating_sub(non_file_rows.len())
        .saturating_sub(nl_slots);

    let merge_row_evidence =
        |(existing, existing_is_weak, existing_is_dir): &mut (ResultRow, bool, bool),
         (text_row, _, text_is_dir): (ResultRow, bool, bool)| {
            *existing_is_weak = false;
            *existing_is_dir = *existing_is_dir && text_is_dir;
            if existing.snippet.is_none() && text_row.snippet.is_some() {
                existing.snippet = text_row.snippet;
            }
            if existing.pdf_page.is_none() && text_row.pdf_page.is_some() {
                existing.pdf_page = text_row.pdf_page;
            }
            if !existing.has_preview && text_row.has_preview {
                existing.has_preview = true;
            }
            if existing.icon_data_uri.is_none() && text_row.icon_data_uri.is_some() {
                existing.icon_data_uri = text_row.icon_data_uri;
            }
            if existing.mtime.is_none() && text_row.mtime.is_some() {
                existing.mtime = text_row.mtime;
            }
            if existing.size_bytes.is_none() && text_row.size_bytes.is_some() {
                existing.size_bytes = text_row.size_bytes;
            }
        };

    let fused_files: Vec<(ResultRow, bool, bool)> = if sort.is_explicit() {
        let build_sorted_item =
            |hit: Hit, force_direct: bool| -> LexicalItem<(ResultRow, bool, bool)> {
                let cmp = normalize_cmp_path(&hit.path);
                let is_dir = hit.kind == "directory";
                let is_weak = !force_direct && is_weak_path_match(&hit.matched_by);
                let cached_icon = icon_by_key.get(&cmp).cloned();
                let mut row = hit_to_row_with_options(
                    hit,
                    highlight_terms,
                    file_icons,
                    is_zh,
                    cached_icon.is_some(),
                );
                if row.icon_data_uri.is_none() {
                    row.icon_data_uri = cached_icon;
                }
                LexicalItem {
                    key: cmp,
                    is_weak_path: is_weak,
                    value: (row, is_weak, is_dir),
                }
            };
        let name_items: Vec<LexicalItem<(ResultRow, bool, bool)>> = name_hits
            .into_iter()
            .map(|hit| build_sorted_item(hit, false))
            .collect();
        let text_items: Vec<LexicalItem<(ResultRow, bool, bool)>> = text_hits
            .into_iter()
            .map(|hit| build_sorted_item(hit, true))
            .collect();
        fuse_lexical_lanes_sorted(
            name_items,
            text_items,
            LexicalFusionOptions::new(true, file_limit).with_sort(sort),
            merge_row_evidence,
            |(row, _, is_dir)| LexicalSortMeta {
                mtime: row.mtime,
                size_bytes: row.size_bytes,
                is_dir: *is_dir,
            },
        )
    } else {
        type RankedLexicalEntry = (i32, usize, LexicalItem<(ResultRow, bool, bool)>);

        let build_entry = |idx: usize, hit: Hit| -> Option<RankedLexicalEntry> {
            let cmp = normalize_cmp_path(&hit.path);
            if non_file_paths.contains(&cmp) {
                return None;
            }
            let is_dir = hit.kind == "directory";
            let is_weak = is_weak_path_match(&hit.matched_by);
            let base = score_for_hit(&hit);
            let cached_icon = icon_by_key.get(&cmp).cloned();
            let mut row = hit_to_row_with_options(
                hit,
                highlight_terms,
                file_icons,
                is_zh,
                cached_icon.is_some(),
            );
            if row.icon_data_uri.is_none() {
                row.icon_data_uri = cached_icon;
            }
            let score = apply_frecency_bonus(base, &row, frecency, now_ms);
            Some((
                score,
                idx,
                LexicalItem {
                    key: cmp,
                    is_weak_path: is_weak,
                    value: (row, is_weak, is_dir),
                },
            ))
        };

        let mut strong_name_entries = Vec::new();
        let mut weak_path_entries = Vec::new();
        for (idx, hit) in name_hits.into_iter().enumerate() {
            if let Some(entry) = build_entry(idx, hit) {
                if entry.2.is_weak_path {
                    weak_path_entries.push(entry);
                } else {
                    strong_name_entries.push(entry);
                }
            }
        }
        strong_name_entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        weak_path_entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let name_items: Vec<LexicalItem<(ResultRow, bool, bool)>> = strong_name_entries
            .into_iter()
            .chain(weak_path_entries)
            .map(|(_, _, item)| item)
            .collect();

        let mut text_entries: Vec<RankedLexicalEntry> = text_hits
            .into_iter()
            .enumerate()
            .filter_map(|(idx, hit)| {
                build_entry(idx, hit).map(|(score, i, mut item)| {
                    item.is_weak_path = false;
                    item.value.1 = false;
                    (score, i, item)
                })
            })
            .collect();
        text_entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let text_items: Vec<LexicalItem<(ResultRow, bool, bool)>> =
            text_entries.into_iter().map(|(_, _, item)| item).collect();

        fuse_lexical_lanes(
            name_items,
            text_items,
            LexicalFusionOptions::new(true, file_limit),
            merge_row_evidence,
        )
    };

    let strong_count = strong_lexical_count(&fused_files, |(_, is_weak, _)| *is_weak);
    let mut weak_path_keys = HashSet::new();
    for (row, is_weak, _) in &fused_files {
        if *is_weak && let Some(path) = row.path.as_deref() {
            weak_path_keys.insert(normalize_cmp_path(path));
        }
    }

    let mut rows = Vec::with_capacity(limit);
    rows.extend(non_file_rows);
    rows.extend(fused_files.into_iter().map(|(row, _, _)| row));
    if let Some(nl) = trailing_nl {
        rows.push(nl);
    }
    if rows.is_empty() && !fallback_rows.is_empty() {
        fallback_rows.truncate(limit);
        rows.extend(fallback_rows);
    }
    disambiguate_file_subtitles(&mut rows);

    Lane2LexicalFusion {
        rows,
        weak_path_keys,
        strong_lexical_count: strong_count,
    }
}

/// Merge semantic hits into `merged_rows` up to `limit`, allowing semantic hits to displace
/// trailing weak parent-path filler (`weak_path_keys`) without ever displacing strong names,
/// body hits, or non-file rows. Returns `true` if `merged_rows` changed.
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn merge_semantic_hits_into_rows(
    sem_hits: Vec<Hit>,
    merged_rows: &mut Vec<ResultRow>,
    weak_path_keys: &mut HashSet<String>,
    seen_paths: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
    highlight_terms: &[String],
    file_icons: &FileIconCache,
    is_zh: bool,
    frecency: Option<&FrecencyStore>,
    now_ms: u64,
    limit: usize,
) -> bool {
    if limit == 0 || sem_hits.is_empty() {
        return false;
    }

    let mut batch_seen = HashSet::with_capacity(sem_hits.len());
    let mut candidates: Vec<(i32, usize, String, ResultRow, bool)> = Vec::new();
    for (idx, hit) in sem_hits.into_iter().enumerate() {
        let cmp = normalize_cmp_path(&hit.path);
        if !batch_seen.insert(cmp.clone()) {
            continue;
        }
        let promotes_weak = weak_path_keys.contains(&cmp);
        if !promotes_weak && seen_paths.contains(&cmp) {
            continue;
        }
        let row = hit_to_row_with_options(hit, highlight_terms, file_icons, is_zh, false);
        if !promotes_weak && seen_ids.contains(&row.id) {
            continue;
        }
        let score = apply_frecency_bonus(68, &row, frecency, now_ms);
        candidates.push((score, idx, cmp, row, promotes_weak));
    }
    if candidates.is_empty() {
        return false;
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let had_fallback = merged_rows.iter().any(is_web_fallback_row);
    if had_fallback {
        merged_rows.retain(|r| !is_web_fallback_row(r));
    }
    let trailing_nl = merged_rows
        .iter()
        .position(|r| r.id == "ai:nl-suggest")
        .map(|idx| merged_rows.remove(idx));
    let effective_cap = limit.saturating_sub(usize::from(trailing_nl.is_some()));

    let is_weak_row = |row: &ResultRow, weak_keys: &HashSet<String>| -> bool {
        row.kind == ResultKind::File
            && row
                .path
                .as_deref()
                .map(normalize_cmp_path)
                .is_some_and(|k| weak_keys.contains(&k))
    };

    let mut changed = false;
    for (_, _, cmp, mut row, promotes_weak) in candidates {
        if promotes_weak {
            if let Some(old_idx) = merged_rows.iter().position(|r| {
                r.kind == ResultKind::File
                    && r.path.as_deref().map(normalize_cmp_path).as_deref() == Some(cmp.as_str())
            }) {
                let old = merged_rows.remove(old_idx);
                if row.icon_data_uri.is_none() {
                    row.icon_data_uri = old.icon_data_uri;
                }
            }
            weak_path_keys.remove(&cmp);
            let insert_idx = merged_rows
                .iter()
                .position(|r| is_weak_row(r, weak_path_keys))
                .unwrap_or(merged_rows.len());
            seen_paths.insert(cmp);
            seen_ids.insert(row.id.clone());
            merged_rows.insert(insert_idx, row);
            changed = true;
            continue;
        }

        if merged_rows.len() >= effective_cap {
            if let Some(evict_idx) = merged_rows
                .iter()
                .rposition(|r| is_weak_row(r, weak_path_keys))
            {
                let evicted = merged_rows.remove(evict_idx);
                if let Some(evicted_path) = evicted.path.as_deref() {
                    let evicted_key = normalize_cmp_path(evicted_path);
                    weak_path_keys.remove(&evicted_key);
                    seen_paths.remove(&evicted_key);
                }
                seen_ids.remove(&evicted.id);
            } else {
                break;
            }
        }

        let insert_idx = merged_rows
            .iter()
            .position(|r| is_weak_row(r, weak_path_keys))
            .unwrap_or(merged_rows.len());
        seen_paths.insert(cmp);
        seen_ids.insert(row.id.clone());
        merged_rows.insert(insert_idx, row);
        changed = true;
    }

    if let Some(nl) = trailing_nl {
        merged_rows.push(nl);
    }
    if changed {
        disambiguate_file_subtitles(merged_rows);
    }
    changed
}

#[cfg(test)]
pub(crate) fn plan_lane2_query(
    state: &QueryState,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
) -> Option<Lane2FilePlan> {
    plan_lane2_query_with_sort(state, SearchSort::Relevance, settings, captured_context)
}

pub(crate) fn plan_lane2_query_with_sort(
    state: &QueryState,
    ui_sort: SearchSort,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
) -> Option<Lane2FilePlan> {
    let raw_trimmed = state.query.trim();
    let active_scope = state.scope_stack.last().map(|c| c.path.as_str());
    if raw_trimmed.is_empty() && active_scope.is_none() && !ui_sort.is_explicit() {
        return None;
    }

    if is_qa_command(raw_trimmed) {
        return None;
    }

    if is_raw_image_command(raw_trimmed, active_scope.is_some(), state.mode.as_deref()) {
        if let Some(sub) = parse_active_image_subquery(state) {
            return Some(Lane2FilePlan {
                engine_query: String::new(),
                highlight_terms: sub.split_whitespace().map(str::to_string).collect(),
                allow_name: false,
                allow_text: false,
                allow_semantic: false,
                is_image_query: Some(sub.to_string()),
                is_tab_query: None,
                allow_tab_blend: false,
                scoped_mode: false,
                effective_sort: SearchSort::Relevance,
            });
        }
        return None;
    }
    if is_raw_tab_command(raw_trimmed, active_scope.is_some(), state.mode.as_deref()) {
        let sub = split_command_prefix(raw_trimmed, &["tab", "tabs", "标签页"]).unwrap_or("");
        return Some(Lane2FilePlan {
            engine_query: String::new(),
            highlight_terms: sub.split_whitespace().map(str::to_string).collect(),
            allow_name: false,
            allow_text: false,
            allow_semantic: false,
            is_image_query: None,
            is_tab_query: Some(sub.to_string()),
            allow_tab_blend: false,
            scoped_mode: false,
            effective_sort: SearchSort::Relevance,
        });
    }
    if active_scope.is_none()
        && !raw_trimmed.starts_with('@')
        && is_explicit_unscoped_command(raw_trimmed, settings, captured_context)
    {
        return None;
    }

    let (effective_raw, effective_scope) = if let Some(scope) = active_scope {
        (raw_trimmed.to_string(), Some(scope.to_string()))
    } else if let Some((folder_path, remainder)) = resolve_folder_alias(raw_trimmed, settings) {
        (remainder, Some(folder_path))
    } else {
        (raw_trimmed.to_string(), None)
    };

    let scoped_mode = effective_scope.is_some();
    let file_query = ParsedFileQuery::parse(&effective_raw, effective_scope.as_deref());
    let effective_sort = file_query.effective_sort(ui_sort);
    let is_filtered_or_sorted = file_query.is_filtered() || effective_sort.is_explicit();
    let engine_query = file_query.engine_query_with_sort(effective_sort);
    if engine_query.is_empty() {
        return None;
    }
    let mode = parse_mode(state.mode.as_deref());
    let allow_name = matches!(mode, Mode::Name | Mode::All);
    // Align with macOS LauncherModel: require >= 2 non-whitespace searchable chars
    // for full-text search so 1-char typing stays on the fast name lane without
    // scanning `document`, while keeping >= 2-char CJK bigrams and English words enabled.
    let text_word_chars = file_query
        .words
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '“' | '”'))
        .count();
    let allow_text = matches!(mode, Mode::Text | Mode::All)
        && file_query.single_kind() != Some("folder")
        && text_word_chars >= 2;
    let allow_semantic = settings.gemma_semantic_enabled
        && !scoped_mode
        && !is_filtered_or_sorted
        && matches!(mode, Mode::All)
        && is_descriptive_semantic_query(&engine_query)
        && lumen::query_allows_semantic(&engine_query);

    let allow_tab_blend = settings.browser_tabs_blend_enabled
        && !scoped_mode
        && !is_filtered_or_sorted
        && matches!(mode, Mode::All)
        && raw_trimmed.chars().count() >= 2;

    Some(Lane2FilePlan {
        engine_query,
        highlight_terms: file_query.highlight_terms(),
        allow_name,
        allow_text,
        allow_semantic,
        is_image_query: None,
        is_tab_query: None,
        allow_tab_blend,
        scoped_mode,
        effective_sort,
    })
}

fn is_explicit_unscoped_command(
    raw_trimmed: &str,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
) -> bool {
    matches!(raw_trimmed, "?" | "？")
        || match_web_quicklink(raw_trimmed, settings, captured_context, false).is_some()
        || split_command_prefix(raw_trimmed, &["cb", "clip", "剪贴板"]).is_some()
        || split_command_prefix(raw_trimmed, &["sn", "短语"]).is_some()
        || split_command_prefix(raw_trimmed, &["win", "分屏", "窗口"]).is_some()
        || is_tr_command(raw_trimmed)
        || is_qa_command(raw_trimmed)
        || dictionary::parse_dictionary_query(raw_trimmed).is_some()
        || split_command_prefix(raw_trimmed, &["bm", "书签"]).is_some()
        || split_command_prefix(raw_trimmed, &["tab", "tabs", "标签页"]).is_some()
        || split_command_prefix(raw_trimmed, &["img", "图"]).is_some()
}

fn evaluate_search_core(
    state: &QueryState,
    services: &SearchServicesOpt<'_>,
    options: SearchEvalOptions<'_>,
) -> (Vec<ResultRow>, Option<SearchDiagnostic>) {
    let raw_trimmed = state.query.trim();
    let is_zh = services
        .resolved_locale
        .or(services.settings.locale.as_deref())
        .is_some_and(|loc| loc.to_ascii_lowercase().starts_with("zh"));

    if state.mode.as_deref() == Some("clipboard") {
        return (clipboard_rows(raw_trimmed, services, is_zh), None);
    }

    let active_scope = state.scope_stack.last().map(|c| c.path.as_str());

    if raw_trimmed.is_empty() && active_scope.is_none() && !options.file_sort.is_explicit() {
        return (
            build_home_pinned_rows(services, options.cached_icons_only, is_zh),
            None,
        );
    }

    let locale_tag = services
        .resolved_locale
        .or(services.settings.locale.as_deref())
        .unwrap_or(if is_zh { "zh-Hans" } else { "en" });

    if active_scope.is_none()
        && let Some(rows) =
            match_command_discovery_for_locale(raw_trimmed, services.settings, locale_tag)
    {
        return (rows, None);
    }

    // Folder-scoped & global `qa` / `问` / `? <question>` command works both inside and outside folder scopes.
    if let Some(row) = match_qa_command(
        raw_trimmed,
        services.settings,
        services.captured_context,
        active_scope,
        is_zh,
    ) {
        return (vec![row], None);
    }

    // 1. Explicit unscoped command prefixes (unless starting with `@` folder alias syntax).
    if active_scope.is_none() && !raw_trimmed.starts_with('@') {
        if let Some(quicklink) = match_web_quicklink(
            raw_trimmed,
            services.settings,
            services.captured_context,
            is_zh,
        ) {
            return (vec![quicklink], None);
        }
        if let Some(filter) = split_command_prefix(raw_trimmed, &["cb", "clip", "剪贴板"]) {
            return (clipboard_rows(filter, services, is_zh), None);
        }
        if let Some(rows) = match_snippet_command(raw_trimmed, services.snippets, is_zh) {
            return (rows, None);
        }
        if let Some(rows) = match_window_command(raw_trimmed, is_zh) {
            return (rows, None);
        }
        if let Some(row) = match_translation_command(
            raw_trimmed,
            services.settings,
            services.captured_context,
            is_zh,
        ) {
            return (vec![row], None);
        }
        if let Some(rows) = match_dictionary_command(raw_trimmed, is_zh) {
            return (rows, None);
        }
        if let Some(rows) = match_bookmark_command(
            raw_trimmed,
            services.bookmarks,
            services.settings.bookmarks_enabled,
            is_zh,
        ) {
            return (rows, None);
        }
        if let Some(rows) = match_browser_tab_command(
            raw_trimmed,
            options.browser_tabs,
            options.fast_lane_only,
            options.now_ms,
            locale_tag,
            is_zh,
        ) {
            return (rows, None);
        }
        let effective_image_limit = if options.image_limit == 0 {
            INITIAL_IMAGE_SEARCH_LIMIT
        } else {
            options.image_limit
        };
        if let Some(rows) = match_image_command(
            raw_trimmed,
            services.engine,
            services.file_icons,
            is_zh,
            options.fast_lane_only,
            options.cached_icons_only,
            effective_image_limit,
        ) {
            return (rows, None);
        }
    }

    // 2. Folder alias expansion (`@alias` or exact `<alias>` when unscoped).
    let mut alias_folder_row: Option<ResultRow> = None;
    let (effective_raw, effective_scope) = if let Some(scope) = active_scope {
        (raw_trimmed.to_string(), Some(scope.to_string()))
    } else if let Some((folder_path, remainder)) =
        resolve_folder_alias(raw_trimmed, services.settings)
    {
        if remainder.is_empty() {
            alias_folder_row = Some(build_alias_folder_row(
                &folder_path,
                services.file_icons,
                is_zh,
                options.cached_icons_only,
            ));
        }
        (remainder, Some(folder_path))
    } else {
        (raw_trimmed.to_string(), None)
    };

    let scoped_mode = effective_scope.is_some();

    // 3. Normalize path/kind/ext/sort qualifiers before evaluating calc or invoking the engine.
    let file_query = ParsedFileQuery::parse(&effective_raw, effective_scope.as_deref());
    let effective_sort = file_query.effective_sort(options.file_sort);
    let is_filtered_or_sorted = file_query.is_filtered() || effective_sort.is_explicit();

    // 4. Inline calculator, unit conversions, and 31-currency FX conversions (0ms).
    let calc_row = if !raw_trimmed.is_empty() && !effective_sort.is_explicit() {
        calc::evaluate_with_rates(raw_trimmed, services.currency_rates).map(|res| ResultRow {
            id: "calculation".to_string(),
            title: res.display.clone(),
            subtitle: res
                .detail
                .unwrap_or_else(|| format!("{raw_trimmed} = {}", res.copy_value)),
            path: Some(res.copy_value),
            kind: ResultKind::Calculation,
            availability: None,
            category_badge: Some(if is_zh { "计算" } else { "Calc" }.to_string()),
            icon_data_uri: None,
            symbol: Some("calculator".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        })
    } else {
        None
    };

    let engine_query = file_query.engine_query_with_sort(effective_sort);
    let requested_mode = parse_mode(state.mode.as_deref());
    let bare_explicit_sort = file_query.words.is_empty() && effective_sort.is_explicit();
    let mut engine_error: Option<String> = None;
    let hits = if engine_query.is_empty() {
        Vec::new()
    } else if options.fast_lane_only || bare_explicit_sort {
        if requested_mode == Mode::Text {
            Vec::new()
        } else {
            match services
                .engine
                .search(&engine_query, Mode::Name, MAX_RESULTS)
            {
                Ok(hits) => hits,
                Err(err) => {
                    engine_error = Some(err.to_string());
                    Vec::new()
                }
            }
        }
    } else {
        match services
            .engine
            .search(&engine_query, requested_mode, MAX_RESULTS)
        {
            Ok(hits) => hits,
            Err(err) => {
                engine_error = Some(err.to_string());
                Vec::new()
            }
        }
    };

    let fuse_hits_explicit_sort =
        |hits: Vec<Hit>, highlight_terms: &[String], limit: usize| -> Vec<ResultRow> {
            let mut name_items = Vec::new();
            let mut text_items = Vec::new();
            for hit in hits {
                let cmp = normalize_cmp_path(&hit.path);
                let is_dir = hit.kind == "directory";
                let is_text = hit.matched_by == "text";
                let is_weak = !is_text && is_weak_path_match(&hit.matched_by);
                let row = hit_to_row_with_options(
                    hit,
                    highlight_terms,
                    services.file_icons,
                    is_zh,
                    options.cached_icons_only,
                );
                let item = LexicalItem {
                    key: cmp,
                    is_weak_path: is_weak,
                    value: (row, is_dir),
                };
                if is_text {
                    text_items.push(item);
                } else {
                    name_items.push(item);
                }
            }
            fuse_lexical_lanes_sorted(
                name_items,
                text_items,
                LexicalFusionOptions::new(true, limit).with_sort(effective_sort),
                |(existing, existing_is_dir), (text_row, text_is_dir)| {
                    *existing_is_dir = *existing_is_dir && text_is_dir;
                    if existing.snippet.is_none() && text_row.snippet.is_some() {
                        existing.snippet = text_row.snippet;
                    }
                    if existing.pdf_page.is_none() && text_row.pdf_page.is_some() {
                        existing.pdf_page = text_row.pdf_page;
                    }
                    if !existing.has_preview && text_row.has_preview {
                        existing.has_preview = true;
                    }
                    if existing.icon_data_uri.is_none() && text_row.icon_data_uri.is_some() {
                        existing.icon_data_uri = text_row.icon_data_uri;
                    }
                    if existing.mtime.is_none() && text_row.mtime.is_some() {
                        existing.mtime = text_row.mtime;
                    }
                    if existing.size_bytes.is_none() && text_row.size_bytes.is_some() {
                        existing.size_bytes = text_row.size_bytes;
                    }
                },
                |(row, is_dir)| LexicalSortMeta {
                    mtime: row.mtime,
                    size_bytes: row.size_bytes,
                    is_dir: *is_dir,
                },
            )
            .into_iter()
            .map(|(row, _)| row)
            .collect()
        };

    // Inside a directory scope or alias folder, keep focus on files/folders in that subtree
    // (plus optional top calculation when user types math).
    if scoped_mode {
        let mut rows = Vec::new();
        let highlight_terms = file_query.highlight_terms();
        let has_file_hits = !hits.is_empty();
        if effective_sort.is_explicit() {
            rows.extend(fuse_hits_explicit_sort(hits, &highlight_terms, MAX_RESULTS));
        } else {
            if let Some(calc) = calc_row {
                rows.push(calc);
            }
            if let Some(folder_row) = alias_folder_row {
                let folder_key = normalize_cmp_path(folder_row.path.as_deref().unwrap_or(""));
                if !hits
                    .iter()
                    .any(|h| normalize_cmp_path(&h.path) == folder_key)
                {
                    rows.push(folder_row);
                }
            }
            let mut scoped_ranked: Vec<(i32, usize, ResultRow)> = hits
                .into_iter()
                .enumerate()
                .map(|(idx, hit)| {
                    let base = score_for_hit(&hit);
                    let row = hit_to_row_with_options(
                        hit,
                        &highlight_terms,
                        services.file_icons,
                        is_zh,
                        options.cached_icons_only,
                    );
                    let score = apply_frecency_bonus(base, &row, options.frecency, options.now_ms);
                    (score, idx, row)
                })
                .collect();
            if options.frecency.is_some() {
                scoped_ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            }
            for (_, _, row) in scoped_ranked {
                if rows.len() >= MAX_RESULTS {
                    break;
                }
                rows.push(row);
            }
        }
        disambiguate_file_subtitles(&mut rows);
        let diagnostic = diagnose_search_state(
            raw_trimmed,
            engine_error.as_deref(),
            &services.engine.cached_status(),
            has_file_hits,
            is_zh,
        );
        return (rows, diagnostic);
    }

    // Explicit file sort (time/size): suppress all non-file rows, frecency re-ranking,
    // semantic expansion, AI suggestions, and web fallback so ordering is strictly monotonic.
    if effective_sort.is_explicit() {
        let highlight_terms = file_query.highlight_terms();
        let mut out = fuse_hits_explicit_sort(hits, &highlight_terms, MAX_RESULTS);
        disambiguate_file_subtitles(&mut out);
        let has_file_hits = out.iter().any(|r| r.kind == ResultKind::File);
        let cached_status = services.engine.cached_status();
        let diagnostic = diagnose_search_state(
            raw_trimmed,
            engine_error.as_deref(),
            &cached_status,
            has_file_hits,
            is_zh,
        );
        return (out, diagnostic);
    }

    // 5. Unscoped unified ranking across System Actions, Snippets, Scripts, Apps, Bookmarks, and Files.
    let mut ranked: Vec<(i32, usize, ResultRow)> = Vec::new();
    let mut seq = 0usize;

    let app_filter_only = file_query.single_kind() == Some("app");
    let allow_apps_and_actions = !is_filtered_or_sorted || app_filter_only;
    let highlight_terms = file_query.highlight_terms();

    let mut matched_app_paths = HashSet::new();
    if allow_apps_and_actions {
        if !is_filtered_or_sorted {
            for (action_row, base_score) in match_system_actions(raw_trimmed, is_zh) {
                let score =
                    apply_frecency_bonus(base_score, &action_row, options.frecency, options.now_ms);
                ranked.push((score, seq, action_row));
                seq += 1;
            }

            if let Some(snippets) = services.snippets {
                for (row, base_score) in blend_snippet_matches(raw_trimmed, snippets, is_zh) {
                    let score =
                        apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
                    ranked.push((score, seq, row));
                    seq += 1;
                }
            }

            if services.settings.scripts_enabled
                && let Some(scripts) = services.scripts
            {
                for (row, base_score) in blend_script_matches(raw_trimmed, scripts, is_zh) {
                    let score =
                        apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
                    ranked.push((score, seq, row));
                    seq += 1;
                }
            }

            if services.settings.bookmarks_enabled
                && let Some(bookmarks) = services.bookmarks
            {
                for (row, base_score) in blend_bookmark_matches(raw_trimmed, bookmarks, is_zh) {
                    let score =
                        apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
                    ranked.push((score, seq, row));
                    seq += 1;
                }
            }

            if services.settings.browser_tabs_blend_enabled
                && let Some(tab_cache) = options.browser_tabs
            {
                for (row, base_score) in
                    blend_browser_tab_matches(raw_trimmed, tab_cache, options.now_ms, is_zh)
                {
                    ranked.push((base_score, seq, row));
                    seq += 1;
                }
            }

            for (row, base_score) in blend_custom_quicklinks(raw_trimmed, services.settings, is_zh)
            {
                let score =
                    apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
                ranked.push((score, seq, row));
                seq += 1;
            }
        }

        let app_query = if app_filter_only {
            file_query.words.as_str()
        } else {
            raw_trimmed
        };
        if app_filter_only && app_query.is_empty() {
            for entry in services.apps.entries().iter().take(8) {
                matched_app_paths.insert(normalize_cmp_path(&entry.launch_path.to_string_lossy()));
                let row = app_to_row(
                    entry,
                    services.apps,
                    &highlight_terms,
                    is_zh,
                    options.cached_icons_only,
                );
                let score = apply_frecency_bonus(90, &row, options.frecency, options.now_ms);
                ranked.push((score, seq, row));
                seq += 1;
            }
        } else {
            for (entry, base_score) in services.apps.search_scored(app_query, 8) {
                matched_app_paths.insert(normalize_cmp_path(&entry.launch_path.to_string_lossy()));
                let row = app_to_row(
                    entry,
                    services.apps,
                    &highlight_terms,
                    is_zh,
                    options.cached_icons_only,
                );
                let score =
                    apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
                ranked.push((score, seq, row));
                seq += 1;
            }
        }
    }

    let mut seen_file_paths = HashSet::with_capacity(hits.len());
    let lexical_hit_count = strong_lexical_count(&hits, |h| is_weak_path_match(&h.matched_by));
    for hit in hits {
        let cmp = normalize_cmp_path(&hit.path);
        seen_file_paths.insert(cmp.clone());
        if matched_app_paths.contains(&cmp) {
            continue;
        }
        let base_score = score_for_hit(&hit);
        let row = hit_to_row_with_options(
            hit,
            &highlight_terms,
            services.file_icons,
            is_zh,
            options.cached_icons_only,
        );
        let score = apply_frecency_bonus(base_score, &row, options.frecency, options.now_ms);
        ranked.push((score, seq, row));
        seq += 1;
    }

    if (!options.fast_lane_only || options.include_semantic)
        && services.settings.gemma_semantic_enabled
        && !file_query.is_filtered()
        && lexical_hit_count < 5
        && is_descriptive_semantic_query(&engine_query)
        && lumen::query_allows_semantic(&engine_query)
        && let Some(sem_hits) = services
            .engine
            .try_search_semantic_cached(&engine_query, MAX_RESULTS)
    {
        for hit in sem_hits {
            let cmp = normalize_cmp_path(&hit.path);
            if matched_app_paths.contains(&cmp) || !seen_file_paths.insert(cmp) {
                continue;
            }
            let row = hit_to_row_with_options(
                hit,
                &highlight_terms,
                services.file_icons,
                is_zh,
                options.cached_icons_only,
            );
            let score = apply_frecency_bonus(68, &row, options.frecency, options.now_ms);
            ranked.push((score, seq, row));
            seq += 1;
        }
    }

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut out = Vec::with_capacity(MAX_RESULTS);
    let has_calc = calc_row.is_some();
    if let Some(calc) = calc_row {
        out.push(calc);
    }
    for (_, _, row) in ranked {
        if out.len() >= MAX_RESULTS {
            break;
        }
        out.push(row);
    }
    if !file_query.is_filtered()
        && !has_calc
        && looks_like_natural_question(raw_trimmed)
        && !out.iter().any(|r| r.kind == ResultKind::QuickAnswer)
    {
        if out.len() >= MAX_RESULTS {
            out.pop();
        }
        out.push(ResultRow {
            id: "ai:nl-suggest".to_string(),
            title: if is_zh {
                format!("问 AI：{raw_trimmed}")
            } else {
                format!("Ask AI: {raw_trimmed}")
            },
            subtitle: if let Some(scope) = state.scope_stack.last() {
                if is_zh {
                    format!("按 Enter 在「{}」目录中向 AI 提问", scope.name)
                } else {
                    format!("Press Enter to ask AI within “{}”", scope.name)
                }
            } else if is_zh {
                "按 Enter 用本地/云端 AI 回答".to_string()
            } else {
                "Press Enter to ask AI".to_string()
            },
            path: Some(raw_trimmed.to_string()),
            kind: ResultKind::QuickAnswer,
            availability: None,
            category_badge: Some("AI".to_string()),
            icon_data_uri: None,
            symbol: Some("quick_answer".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    disambiguate_file_subtitles(&mut out);
    let has_file_hits = out.iter().any(|r| r.kind == ResultKind::File);
    let cached_status = services.engine.cached_status();
    let diagnostic = diagnose_search_state(
        raw_trimmed,
        engine_error.as_deref(),
        &cached_status,
        has_file_hits,
        is_zh,
    );
    let can_allow_web_fallback = diagnostic.as_ref().is_none_or(|diag| {
        diag.kind == SearchDiagnosticKind::ScopeRestricted && cached_status.total_items > 0
    });
    if out.is_empty()
        && can_allow_web_fallback
        && !(options.fast_lane_only && requested_mode == Mode::Text)
        && !file_query.is_filtered()
        && is_eligible_web_fallback_query(raw_trimmed)
        && let Some(row) =
            build_builtin_web_quicklink_row("g", raw_trimmed, "web-fallback", false, is_zh)
    {
        out.push(row);
    }
    (out, diagnostic)
}

/// Returns `true` when `row` is a synthesized zero-match web search fallback row.
pub(crate) fn is_web_fallback_row(row: &ResultRow) -> bool {
    row.kind == ResultKind::WebQuicklink && row.id.starts_with("web-fallback:")
}

/// Returns `true` when bare search input is eligible for a synthesized fallback web search row
/// on zero local matches. Rejects empty input, control characters, payloads over 2,048 UTF-8
/// bytes, command-discovery `?`, filesystem path prefixes, and structured file filters.
pub fn is_eligible_web_fallback_query(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
    {
        return false;
    }
    if trimmed == "?"
        || trimmed == "？"
        || trimmed == "~"
        || trimmed.starts_with('/')
        || trimmed.starts_with("~/")
        || trimmed.starts_with('\\')
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && (trimmed.as_bytes()[2] == b'\\' || trimmed.as_bytes()[2] == b'/'))
    {
        return false;
    }
    if ParsedFileQuery::parse(trimmed, None).is_filtered() {
        return false;
    }
    true
}

/// Returns `true` when bare search input looks like a natural-language question that benefits from
/// an unobtrusive trailing `Ask AI` suggestion row. Never matches paths or structured filters.
pub fn looks_like_natural_question(raw: &str) -> bool {
    let trimmed = raw.trim();
    let char_count = trimmed.chars().count();
    if char_count < 4 || trimmed.len() > 1_024 {
        return false;
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with("~/")
        || trimmed.starts_with('\\')
        || trimmed == "?"
        || trimmed == "？"
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && (trimmed.as_bytes()[2] == b'\\' || trimmed.as_bytes()[2] == b'/'))
    {
        return false;
    }
    if ParsedFileQuery::parse(trimmed, None).is_filtered() {
        return false;
    }
    if trimmed.ends_with('?') || trimmed.ends_with('？') {
        let body = trimmed.trim_end_matches(['?', '？']).trim();
        return body.chars().count() >= 3;
    }
    let lower = trimmed.to_ascii_lowercase();
    const ENGLISH_STARTERS: &[&str] = &[
        "what ",
        "why ",
        "how ",
        "when ",
        "where ",
        "who ",
        "which ",
        "explain ",
        "summarize ",
        "summarise ",
        "compare ",
        "write ",
        "can you ",
        "could you ",
        "please ",
        "help me ",
    ];
    if ENGLISH_STARTERS
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return trimmed.split_whitespace().count() >= 2;
    }
    const CHINESE_STARTERS: &[&str] = &[
        "什么是",
        "怎么",
        "如何",
        "为什么",
        "帮我",
        "总结",
        "解释",
        "对比",
        "请问",
        "能不能",
        "可以帮",
    ];
    CHINESE_STARTERS
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
        && char_count >= 4
}

fn build_home_pinned_rows(
    services: &SearchServicesOpt<'_>,
    cached_icons_only: bool,
    is_zh: bool,
) -> Vec<ResultRow> {
    let mut rows = Vec::new();
    if let Some(snippets) = services.snippets {
        for snip in snippets.pinned_views() {
            rows.push(snippet_to_row(snip, &[], is_zh));
        }
    }
    for folder in services
        .settings
        .quick_switch_folders
        .iter()
        .filter(|f| f.pinned)
    {
        let icon_data_uri = if cached_icons_only {
            services
                .file_icons
                .cached_icon_for_path(&folder.path, true, false)
        } else {
            services.file_icons.icon_for_path(&folder.path, true, false)
        };
        rows.push(ResultRow {
            id: format!("qs:{}", folder.path),
            title: folder.name.clone(),
            subtitle: folder.path.clone(),
            path: Some(folder.path.clone()),
            kind: ResultKind::QuickSwitchFolder,
            availability: Some("local".to_string()),
            category_badge: Some(if is_zh { "置顶目录" } else { "Pinned" }.to_string()),
            icon_data_uri,
            symbol: Some("folder".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    for link in services
        .settings
        .custom_quicklinks
        .iter()
        .filter(|l| l.pinned)
    {
        let Ok(valid_url) = crate::settings::validate_quicklink_url_template(&link.url_template)
        else {
            continue;
        };
        let launch_url = valid_url.replace("{query}", "");
        rows.push(ResultRow {
            id: format!("custom-quicklink:{}", link.id),
            title: link.name.clone(),
            subtitle: format!("{} · {}", link.keyword, valid_url),
            path: Some(launch_url),
            kind: ResultKind::WebQuicklink,
            availability: None,
            category_badge: Some(if is_zh { "快捷指令" } else { "Quicklink" }.to_string()),
            icon_data_uri: None,
            symbol: Some("globe".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    for app in &services.settings.pinned_apps {
        let path_str = app.path.to_string_lossy().into_owned();
        if path_str.trim().is_empty() {
            continue;
        }
        let cmp_path = normalize_cmp_path(&path_str);
        let catalog_entry = services
            .apps
            .entries()
            .iter()
            .find(|e| normalize_cmp_path(&e.launch_path.to_string_lossy()) == cmp_path);
        let icon_data_uri = if let Some(entry) = catalog_entry {
            entry.icon_data_uri.clone().or_else(|| {
                if cached_icons_only {
                    services.apps.cached_icon(&entry.id)
                } else {
                    services.apps.icon_for(entry)
                }
            })
        } else if !path_str
            .to_ascii_lowercase()
            .starts_with("shell:appsfolder\\")
        {
            if cached_icons_only {
                services
                    .file_icons
                    .cached_icon_for_path(&path_str, false, false)
            } else {
                services.file_icons.icon_for_path(&path_str, false, false)
            }
        } else {
            None
        };
        rows.push(ResultRow {
            id: format!("pinned-app:{cmp_path}"),
            title: app.name.clone(),
            subtitle: path_str.clone(),
            path: Some(path_str),
            kind: ResultKind::App,
            availability: Some("local".to_string()),
            category_badge: Some(if is_zh { "置顶应用" } else { "Pinned" }.to_string()),
            icon_data_uri,
            symbol: Some("app".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    rows
}

fn parse_mode(mode: Option<&str>) -> Mode {
    match mode.map(str::trim) {
        Some("name") => Mode::Name,
        Some("text") => Mode::Text,
        Some("semantic") | Some("all") | None => Mode::All,
        Some(_) => Mode::All,
    }
}

/// Normalizes a directory scope breadcrumb for `lumen`'s `path_prefix` filter.
pub fn normalize_directory_scope(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if is_windows_style_path(trimmed) {
        let mut normalized = strip_windows_verbatim_prefix(&trimmed.replace('/', "\\"));
        while normalized.len() > 3 && normalized.ends_with('\\') {
            normalized.pop();
        }
        let bytes = normalized.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            normalized.push('\\');
            return normalized;
        }
        if normalized == r"\" || normalized == r"\\" {
            return r"\".to_string();
        }
        if !normalized.ends_with('\\') {
            normalized.push('\\');
        }
        normalized
    } else {
        let mut normalized = trimmed.to_string();
        while normalized.len() > 1 && normalized.ends_with('/') {
            normalized.pop();
        }
        if normalized == "/" {
            normalized
        } else {
            format!("{normalized}/")
        }
    }
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        if let Some(unc) = rest
            .strip_prefix(r"UNC\")
            .or_else(|| rest.strip_prefix(r"unc\"))
        {
            return format!(r"\\{unc}");
        }
        return rest.to_string();
    }
    path.to_string()
}

fn is_windows_style_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || path.starts_with(r"\\")
        || path.contains('\\')
}

fn resolve_folder_alias(raw: &str, settings: &WinSettings) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || settings.folder_aliases.is_empty() {
        return None;
    }

    let split_idx = trimmed.find(char::is_whitespace);
    let (head, tail) = match split_idx {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    };

    let (lookup_key, explicit_at) = match head.strip_prefix('@') {
        Some(rest) => (rest, true),
        None => (head, false),
    };
    if lookup_key.is_empty() {
        return None;
    }

    if let Some(target) = settings.resolve_folder_alias(lookup_key) {
        return Some((
            strip_windows_verbatim_prefix(&target.to_string_lossy()),
            tail.to_string(),
        ));
    }

    // Prefix match only when the user explicitly initiated `@alias` with no extra query words.
    if explicit_at && tail.is_empty() {
        let needle = lookup_key.to_lowercase();
        let mut matches: Vec<_> = settings
            .folder_aliases
            .iter()
            .filter(|(k, _)| k.to_lowercase().starts_with(&needle))
            .collect();
        matches.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(b.0)));
        if let Some((_, target)) = matches.first() {
            return Some((
                strip_windows_verbatim_prefix(&target.to_string_lossy()),
                String::new(),
            ));
        }
    }

    None
}

fn build_alias_folder_row(
    folder_path: &str,
    file_icons: &FileIconCache,
    is_zh: bool,
    cached_icons_only: bool,
) -> ResultRow {
    let name = folder_path
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(folder_path)
        .to_string();
    let icon_data_uri = if cached_icons_only {
        file_icons.cached_icon_for_path(folder_path, true, false)
    } else {
        file_icons.icon_for_path(folder_path, true, false)
    };
    ResultRow {
        id: folder_path.to_string(),
        title: name,
        subtitle: folder_path.to_string(),
        path: Some(folder_path.to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some(if is_zh { "文件夹" } else { "Folder" }.to_string()),
        icon_data_uri,
        symbol: Some("folder".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

fn truncate_utf8_chars(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn match_custom_quicklink_command(
    keyword: &str,
    explicit_payload: &str,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
    is_zh: bool,
) -> Option<ResultRow> {
    let link = settings
        .custom_quicklinks
        .iter()
        .find(|q| q.keyword.eq_ignore_ascii_case(keyword))?;
    let valid_url = crate::settings::validate_quicklink_url_template(&link.url_template).ok()?;
    let has_query = valid_url.contains("{query}");

    let (url, title, hl_ranges) = if !explicit_payload.is_empty() {
        if explicit_payload.len() > 2048
            || explicit_payload
                .chars()
                .any(|c| c == '\r' || c == '\n' || c == '\0')
        {
            return None;
        }
        if has_query {
            let encoded = percent_encode_query(explicit_payload);
            let url = valid_url.replace("{query}", &encoded);
            let title = format!("{}: {explicit_payload}", link.name);
            let prefix_utf16 = format!("{}: ", link.name).encode_utf16().count();
            let payload_utf16 = explicit_payload.encode_utf16().count();
            (
                url,
                title,
                vec![(prefix_utf16, prefix_utf16 + payload_utf16)],
            )
        } else {
            (valid_url, link.name.clone(), Vec::new())
        }
    } else if !has_query {
        (valid_url, link.name.clone(), Vec::new())
    } else {
        let ctx_text = captured_context.and_then(|c| c.text_payload())?;
        let collapsed = ctx_text.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return None;
        }
        let payload = truncate_utf8_chars(&collapsed, 2048);
        if payload.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return None;
        }
        let encoded = percent_encode_query(&payload);
        let url = valid_url.replace("{query}", &encoded);
        let display_payload = collapse_single_line(&payload, 72);
        let title = format!("{}: {display_payload}", link.name);
        let prefix_utf16 = format!("{}: ", link.name).encode_utf16().count();
        let payload_utf16 = display_payload.encode_utf16().count();
        (
            url,
            title,
            vec![(prefix_utf16, prefix_utf16 + payload_utf16)],
        )
    };

    Some(ResultRow {
        id: format!("custom-quicklink:{}", link.id),
        title,
        subtitle: url.clone(),
        path: Some(url),
        kind: ResultKind::WebQuicklink,
        availability: None,
        category_badge: Some(if is_zh { "快捷指令" } else { "Quicklink" }.to_string()),
        icon_data_uri: None,
        symbol: Some("globe".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: hl_ranges,
        mtime: None,
        size_bytes: None,
    })
}

fn blend_custom_quicklinks(
    raw_trimmed: &str,
    settings: &WinSettings,
    is_zh: bool,
) -> Vec<(ResultRow, i32)> {
    if raw_trimmed.is_empty() || raw_trimmed.contains([' ', '\t']) {
        return Vec::new();
    }
    let lower = raw_trimmed.to_ascii_lowercase();
    let mut out = Vec::new();
    for link in &settings.custom_quicklinks {
        let Ok(valid_url) = crate::settings::validate_quicklink_url_template(&link.url_template)
        else {
            continue;
        };
        let kw_lower = link.keyword.to_ascii_lowercase();
        let score = if kw_lower == lower {
            120
        } else if kw_lower.starts_with(&lower) && lower.len() >= 2 {
            86
        } else {
            continue;
        };
        let launch_url = valid_url.replace("{query}", "");
        out.push((
            ResultRow {
                id: format!("custom-quicklink:{}", link.id),
                title: link.name.clone(),
                subtitle: format!("{} · {}", link.keyword, valid_url),
                path: Some(launch_url),
                kind: ResultKind::WebQuicklink,
                availability: None,
                category_badge: Some(if is_zh { "快捷指令" } else { "Quicklink" }.to_string()),
                icon_data_uri: None,
                symbol: Some("globe".to_string()),
                snippet: None,
                pdf_page: None,
                has_preview: false,
                highlight_ranges: Vec::new(),
                mtime: None,
                size_bytes: None,
            },
            score,
        ));
    }
    out
}

fn match_web_quicklink(
    query: &str,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
    is_zh: bool,
) -> Option<ResultRow> {
    let (keyword, explicit_payload) = match query.find([' ', '\t']) {
        Some(split) => (&query[..split], query[split + 1..].trim()),
        None => (query, ""),
    };
    if keyword.is_empty() || !keyword.is_ascii() {
        return None;
    }

    if let Some(custom) =
        match_custom_quicklink_command(keyword, explicit_payload, settings, captured_context, is_zh)
    {
        return Some(custom);
    }

    if keyword.len() > 8 {
        return None;
    }

    let lower_kw = keyword.to_ascii_lowercase();
    if !matches!(lower_kw.as_str(), "g" | "gh" | "wiki" | "map" | "bd" | "zh") {
        return None;
    }

    let mut from_context = false;
    let payload_owned: String;
    let payload = if !explicit_payload.is_empty() {
        explicit_payload
    } else {
        let ctx_text = captured_context.and_then(|c| c.text_payload())?;
        let collapsed = ctx_text.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return None;
        }
        payload_owned = truncate_utf8_chars(&collapsed, 2048);
        from_context = true;
        payload_owned.as_str()
    };

    build_builtin_web_quicklink_row(lower_kw.as_str(), payload, "quicklink", from_context, is_zh)
}

fn build_builtin_web_quicklink_row(
    lower_kw: &str,
    payload: &str,
    id_prefix: &str,
    from_context: bool,
    is_zh: bool,
) -> Option<ResultRow> {
    if payload.is_empty()
        || payload.len() > 2048
        || payload.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
    {
        return None;
    }

    let encoded = percent_encode_query(payload);
    let (engine_id, label, url) = match lower_kw {
        "g" => (
            "google",
            if is_zh {
                "Google 搜索"
            } else {
                "Search Google"
            },
            format!("https://www.google.com/search?q={encoded}"),
        ),
        "gh" => (
            "github",
            if is_zh {
                "GitHub 搜索"
            } else {
                "Search GitHub"
            },
            format!("https://github.com/search?q={encoded}"),
        ),
        "wiki" => {
            let host = if is_zh || contains_cjk(payload) {
                "zh.wikipedia.org"
            } else {
                "en.wikipedia.org"
            };
            (
                "wikipedia",
                if is_zh {
                    "维基百科搜索"
                } else {
                    "Search Wikipedia"
                },
                format!("https://{host}/w/index.php?search={encoded}"),
            )
        }
        "map" => (
            "maps",
            if is_zh { "地图搜索" } else { "Search Maps" },
            format!("https://www.google.com/maps/search/?api=1&query={encoded}"),
        ),
        "bd" => (
            "baidu",
            if is_zh {
                "百度搜索"
            } else {
                "Search Baidu"
            },
            format!("https://www.baidu.com/s?wd={encoded}"),
        ),
        "zh" => (
            "zhihu",
            if is_zh {
                "知乎搜索"
            } else {
                "Search Zhihu"
            },
            format!("https://www.zhihu.com/search?type=content&q={encoded}"),
        ),
        _ => return None,
    };

    let display_payload = if from_context {
        collapse_single_line(payload, 72)
    } else {
        payload.to_string()
    };
    let title = format!("{label}: {display_payload}");
    let prefix_utf16 = format!("{label}: ").encode_utf16().count();
    let payload_utf16 = display_payload.encode_utf16().count();

    Some(ResultRow {
        id: format!("{id_prefix}:{engine_id}"),
        title,
        subtitle: url.clone(),
        path: Some(url),
        kind: ResultKind::WebQuicklink,
        availability: None,
        category_badge: Some(if is_zh { "网页" } else { "Web" }.to_string()),
        icon_data_uri: None,
        symbol: Some("globe".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: vec![(prefix_utf16, prefix_utf16 + payload_utf16)],
        mtime: None,
        size_bytes: None,
    })
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| ('\u{3400}'..='\u{9FFF}').contains(&c))
}

fn percent_encode_query(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

struct SystemActionSpec {
    id: &'static str,
    kind: ResultKind,
    badge: &'static str,
    english: &'static str,
    chinese: &'static str,
    symbol: &'static str,
    aliases: &'static [&'static str],
}

const SYSTEM_ACTIONS: &[SystemActionSpec] = &[
    SystemActionSpec {
        id: "system:lock",
        kind: ResultKind::SystemAction,
        badge: "System",
        english: "Lock Screen",
        chinese: "锁定屏幕",
        symbol: "lock",
        aliases: &["lock", "lock screen", "锁屏", "锁定屏幕", "suoping"],
    },
    SystemActionSpec {
        id: "system:sleep",
        kind: ResultKind::SystemAction,
        badge: "System",
        english: "Sleep",
        chinese: "睡眠",
        symbol: "moon",
        aliases: &["sleep", "休眠", "睡眠", "xiumian", "shuimian"],
    },
    SystemActionSpec {
        id: "system:empty_trash",
        kind: ResultKind::SystemAction,
        badge: "System",
        english: "Empty Recycle Bin",
        chinese: "清空回收站",
        symbol: "trash",
        aliases: &[
            "empty trash",
            "empty recycle bin",
            "recycle bin",
            "清空回收站",
            "清倒废纸篓",
            "qingkonghuishouzhan",
        ],
    },
    SystemActionSpec {
        id: "system:mute",
        kind: ResultKind::SystemAction,
        badge: "System",
        english: "Mute Audio",
        chinese: "静音",
        symbol: "volume-x",
        aliases: &["mute", "mute audio", "静音", "jingyin"],
    },
    SystemActionSpec {
        id: "system:unmute",
        kind: ResultKind::SystemAction,
        badge: "System",
        english: "Unmute Audio",
        chinese: "取消静音",
        symbol: "volume-2",
        aliases: &["unmute", "unmute audio", "取消静音", "quxiaojingyin"],
    },
    SystemActionSpec {
        id: "system:settings",
        kind: ResultKind::Settings,
        badge: "Settings",
        english: "Settings",
        chinese: "设置",
        symbol: "settings",
        aliases: &[
            "settings",
            "preferences",
            "prefs",
            "config",
            "设置",
            "偏好设置",
            "shezhi",
            "pianhaoshezhi",
        ],
    },
];

fn match_system_actions(query: &str, is_zh: bool) -> Vec<(ResultRow, i32)> {
    if query.is_empty() || query.len() > 128 || query.contains('/') || query.contains('\\') {
        return Vec::new();
    }
    let term = normalize_text(query);
    if term.is_empty() {
        return Vec::new();
    }
    let term_chars = term.chars().count();
    let query_terms = vec![query.to_string()];

    let mut out = Vec::new();
    for spec in SYSTEM_ACTIONS {
        let en_norm = normalize_text(spec.english);
        let zh_norm = normalize_text(spec.chinese);

        let mut best = 0;
        if en_norm == term || zh_norm == term {
            best = 110;
        } else if term_chars == 1 && (en_norm.starts_with(&term) || zh_norm.starts_with(&term)) {
            best = 62;
        } else {
            for (idx, candidate) in [en_norm, zh_norm]
                .into_iter()
                .chain(spec.aliases.iter().map(|a| normalize_text(a)))
                .enumerate()
            {
                if candidate.is_empty() {
                    continue;
                }
                let score = score_candidate(&term, term_chars, &candidate, idx < 2);
                if score > best {
                    best = score;
                }
            }
        }

        if best > 0 {
            let (title, subtitle) = if is_zh {
                (
                    spec.chinese.to_string(),
                    if spec.kind == ResultKind::Settings {
                        format!("偏好设置 · {}", spec.english)
                    } else {
                        format!("系统操作 · {}", spec.english)
                    },
                )
            } else {
                (
                    spec.english.to_string(),
                    if spec.kind == ResultKind::Settings {
                        format!("Preferences · {}", spec.chinese)
                    } else {
                        format!("System Action · {}", spec.chinese)
                    },
                )
            };
            let badge = if is_zh {
                if spec.kind == ResultKind::Settings {
                    "设置"
                } else {
                    "系统"
                }
            } else {
                spec.badge
            };
            let highlight_ranges = compute_highlight_ranges(&title, &query_terms);
            out.push((
                ResultRow {
                    id: spec.id.to_string(),
                    title,
                    subtitle,
                    path: Some(spec.id.to_string()),
                    kind: spec.kind,
                    availability: None,
                    category_badge: Some(badge.to_string()),
                    icon_data_uri: None,
                    symbol: Some(spec.symbol.to_string()),
                    snippet: None,
                    pdf_page: None,
                    has_preview: false,
                    highlight_ranges,
                    mtime: None,
                    size_bytes: None,
                },
                best,
            ));
        }
    }
    out
}

fn split_command_prefix<'a>(raw: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    for &prefix in prefixes {
        let rest = if prefix.is_ascii() {
            raw.get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|_| &raw[prefix.len()..])
        } else {
            raw.strip_prefix(prefix)
        };
        let Some(after) = rest else {
            continue;
        };
        if after.is_empty() {
            return Some("");
        }
        if let Some(after_colon) = after.strip_prefix(':').or_else(|| after.strip_prefix('：')) {
            return Some(after_colon.trim());
        }
        if after.starts_with(char::is_whitespace) {
            return Some(after.trim());
        }
    }
    None
}

fn collapse_single_line(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for word in text.split_whitespace() {
        if !out.is_empty() {
            if count + 1 > max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

fn clipboard_rows(rest: &str, services: &SearchServicesOpt<'_>, is_zh: bool) -> Vec<ResultRow> {
    let Some(store) = services
        .clipboard
        .filter(|_| services.settings.clipboard_enabled)
    else {
        return Vec::new();
    };
    let (effective, views) = store.search_with_filter(
        rest,
        lumen_domain::clipboard_search::ClipboardKindFilter::All,
        50,
    );
    views
        .into_iter()
        .map(|item| clipboard_item_to_row(item, &effective.terms, is_zh))
        .collect()
}

pub fn clipboard_item_to_row(item: ClipboardItemView, terms: &[String], is_zh: bool) -> ResultRow {
    let target = if item.kind == "files" && !item.paths.is_empty() {
        item.paths.join("\n")
    } else {
        item.text
            .clone()
            .or_else(|| item.file_path.clone())
            .unwrap_or_else(|| item.preview.clone())
    };
    let title = if !item.preview.is_empty() {
        item.preview
    } else if item.kind == "image" {
        if is_zh {
            "剪贴板图片".to_string()
        } else {
            "Clipboard Image".to_string()
        }
    } else if item.kind == "files" {
        let count = item.paths.len().max(1);
        if is_zh {
            format!("{count} 个文件")
        } else {
            format!("{count} file(s)")
        }
    } else {
        collapse_single_line(&target, 120)
    };
    let mut sub_parts = Vec::new();
    if let Some(alias) = item.alias.as_deref().filter(|s| !s.is_empty()) {
        sub_parts.push(alias.to_string());
    }
    if let Some(app) = item.source_app.as_deref().filter(|s| !s.is_empty()) {
        sub_parts.push(app.to_string());
    }
    if !item.pinned && item.expires_at_ms.is_some() {
        sub_parts.push(
            if is_zh {
                "敏感 · 自动过期"
            } else {
                "Auto-expires"
            }
            .to_string(),
        );
    }
    sub_parts.push(if item.pinned {
        if is_zh {
            "已置顶".to_string()
        } else {
            "Pinned".to_string()
        }
    } else {
        match item.kind.as_str() {
            "image" => if is_zh { "图片" } else { "Image" }.to_string(),
            "files" => if is_zh { "文件" } else { "Files" }.to_string(),
            _ => if is_zh { "剪贴板" } else { "Clipboard" }.to_string(),
        }
    });
    let badge = if item.pinned {
        if is_zh { "置顶" } else { "Pinned" }
    } else {
        match item.kind.as_str() {
            "image" => {
                if is_zh {
                    "图片"
                } else {
                    "IMG"
                }
            }
            "files" => {
                if is_zh {
                    "文件"
                } else {
                    "FILES"
                }
            }
            _ => {
                if is_zh {
                    "剪贴板"
                } else {
                    "Clipboard"
                }
            }
        }
    };
    let symbol = match item.kind.as_str() {
        "image" => "image",
        "files" => "file",
        _ => "clipboard",
    };
    let highlight_ranges = compute_highlight_ranges(&title, terms);
    ResultRow {
        id: item.id,
        title,
        subtitle: sub_parts.join(" · "),
        path: Some(target),
        kind: ResultKind::ClipboardItem,
        availability: None,
        category_badge: Some(badge.to_string()),
        icon_data_uri: item.image_data_uri,
        symbol: Some(symbol.to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

fn match_snippet_command(
    raw: &str,
    snippets: Option<&SnippetLibrary>,
    is_zh: bool,
) -> Option<Vec<ResultRow>> {
    let rest = split_command_prefix(raw, &["sn", "短语"])?;
    let Some(lib) = snippets else {
        return Some(Vec::new());
    };
    let items = if rest.is_empty() {
        lib.all_views()
            .into_iter()
            .take(MAX_RESULTS)
            .collect::<Vec<_>>()
    } else {
        lib.search(rest, MAX_RESULTS)
    };
    let terms: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
    Some(
        items
            .into_iter()
            .map(|snip| snippet_to_row(snip, &terms, is_zh))
            .collect(),
    )
}

fn blend_snippet_matches(
    raw: &str,
    snippets: &SnippetLibrary,
    is_zh: bool,
) -> Vec<(ResultRow, i32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let lower_chars = lower.chars().count();
    let clean = lower.trim_start_matches(['@', '!']);
    let terms = vec![trimmed.to_string()];

    let mut out = Vec::new();
    for snip in snippets.search(trimmed, 4) {
        let alias_lower = snip.alias.to_lowercase();
        let alias_clean = alias_lower.trim_start_matches(['@', '!']);
        let score = if alias_lower == lower || (!clean.is_empty() && alias_clean == clean) {
            108
        } else if lower_chars >= 2
            && (alias_lower.starts_with(&lower)
                || (!clean.is_empty() && alias_clean.starts_with(clean)))
        {
            86
        } else {
            continue;
        };
        out.push((snippet_to_row(snip, &terms, is_zh), score));
    }
    out
}

fn snippet_to_row(snip: SnippetItemView, terms: &[String], is_zh: bool) -> ResultRow {
    let title = if !snip.title.trim().is_empty() {
        snip.title.trim().to_string()
    } else {
        snip.content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| collapse_single_line(l, 80))
            .unwrap_or_else(|| snip.alias.clone())
    };
    let alias_tag = if snip.alias.starts_with('@') {
        snip.alias.clone()
    } else {
        format!("@{}", snip.alias)
    };
    let body_preview = collapse_single_line(&snip.content, 80);
    let subtitle = if body_preview.is_empty() {
        alias_tag
    } else {
        format!("{alias_tag} · {body_preview}")
    };
    let highlight_ranges = compute_highlight_ranges(&title, terms);
    ResultRow {
        id: snip.id.clone(),
        title,
        subtitle,
        path: Some(snip.id),
        kind: ResultKind::Snippet,
        availability: None,
        category_badge: Some(
            if snip.pinned_to_home {
                if is_zh { "置顶" } else { "Pinned" }
            } else if is_zh {
                "短语"
            } else {
                "Snippet"
            }
            .to_string(),
        ),
        icon_data_uri: None,
        symbol: Some("snippet".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

fn match_window_command(raw: &str, is_zh: bool) -> Option<Vec<ResultRow>> {
    let rest = split_command_prefix(raw, &["win", "分屏", "窗口"])?;
    let terms: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
    let matches = window_mgmt::parse_window_query(raw, is_zh);
    let rows = matches
        .into_iter()
        .map(|m| {
            let cmd_id = m.command.id();
            let highlight_ranges = compute_highlight_ranges(&m.title, &terms);
            ResultRow {
                id: cmd_id.clone(),
                title: m.title,
                subtitle: m.subtitle,
                path: Some(cmd_id),
                kind: ResultKind::WindowAction,
                availability: None,
                category_badge: Some(if is_zh { "窗口" } else { "Window" }.to_string()),
                icon_data_uri: None,
                symbol: Some("window".to_string()),
                snippet: None,
                pdf_page: None,
                has_preview: false,
                highlight_ranges,
                mtime: None,
                size_bytes: None,
            }
        })
        .collect();
    Some(rows)
}

fn is_descriptive_semantic_query(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split_whitespace().count() >= 2
        || (trimmed.chars().count() >= 4 && contains_cjk(trimmed))
}

/// O(1) zero-allocation check whether `query` enters explicit `img` / `图` command mode
/// (including empty-subquery `"img "` / `"图 "` prewarm triggers).
pub(crate) fn is_raw_image_command(query: &str, has_scope: bool, mode: Option<&str>) -> bool {
    if mode == Some("clipboard") || has_scope {
        return false;
    }
    let raw = query.trim();
    !raw.starts_with('@') && split_command_prefix(raw, &["img", "图"]).is_some()
}

/// Extracts the active non-empty semantic subquery for an explicit `img` / `图` command.
pub(crate) fn parse_active_image_subquery(state: &QueryState) -> Option<&str> {
    let raw_trimmed = state.query.trim();
    if !is_raw_image_command(
        raw_trimmed,
        !state.scope_stack.is_empty(),
        state.mode.as_deref(),
    ) {
        return None;
    }
    let sub = split_command_prefix(raw_trimmed, &["img", "图"])?;
    (!sub.is_empty() && lumen::query_allows_semantic(sub)).then_some(sub)
}

pub(crate) fn decorate_image_hit_row(row: &mut ResultRow, is_zh: bool) {
    row.category_badge = Some(if is_zh { "图片" } else { "IMG" }.to_string());
    row.has_preview = row.availability.as_deref() != Some("placeholder");
    row.symbol = Some("image".to_string());
}

fn match_image_command(
    raw: &str,
    engine: &EngineHandle,
    file_icons: &FileIconCache,
    is_zh: bool,
    fast_lane_only: bool,
    cached_icons_only: bool,
    image_limit: usize,
) -> Option<Vec<ResultRow>> {
    let subquery = split_command_prefix(raw, &["img", "图"])?;
    if subquery.is_empty() {
        return Some(vec![image_settings_prompt_row(is_zh, false, None)]);
    }

    if fast_lane_only {
        return Some(if engine.image_search_ready() {
            if engine.is_image_session_warm() {
                vec![image_searching_prompt_row(is_zh, subquery)]
            } else {
                vec![image_warming_prompt_row(is_zh, subquery)]
            }
        } else {
            vec![image_settings_prompt_row(is_zh, true, None)]
        });
    }

    let limit = image_limit.max(INITIAL_IMAGE_SEARCH_LIMIT);
    match engine.try_search_images_cached(subquery, limit) {
        Some(Ok(hits)) if !hits.is_empty() => {
            let terms: Vec<String> = subquery.split_whitespace().map(str::to_string).collect();
            let mut rows: Vec<ResultRow> = hits
                .into_iter()
                .take(limit)
                .map(|hit| {
                    let mut row =
                        hit_to_row_with_options(hit, &terms, file_icons, is_zh, cached_icons_only);
                    decorate_image_hit_row(&mut row, is_zh);
                    row
                })
                .collect();
            disambiguate_file_subtitles(&mut rows);
            Some(rows)
        }
        Some(Ok(_)) => Some(Vec::new()),
        Some(Err(err)) => Some(vec![image_settings_prompt_row(
            is_zh,
            true,
            Some(&err.to_string()),
        )]),
        None => {
            if engine.image_search_ready() {
                Some(vec![image_warming_prompt_row(is_zh, subquery)])
            } else {
                Some(vec![image_settings_prompt_row(is_zh, true, None)])
            }
        }
    }
}

fn image_searching_prompt_row(is_zh: bool, query: &str) -> ResultRow {
    let (title, subtitle) = if is_zh {
        (
            format!("正在检索本地图片 · \"{query}\"…"),
            "本地 EmbeddingGemma 2 已热就绪 · 按 Enter 查看 AI 与模型设置".to_string(),
        )
    } else {
        (
            format!("Searching local images for \"{query}\"…"),
            "Local EmbeddingGemma 2 is warm · Press Enter for AI settings".to_string(),
        )
    };
    ResultRow {
        id: "open-settings:ai".to_string(),
        title,
        subtitle,
        path: Some("open-settings:ai".to_string()),
        kind: ResultKind::Settings,
        availability: None,
        category_badge: Some(if is_zh { "图片" } else { "IMG" }.to_string()),
        icon_data_uri: None,
        symbol: Some("image".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

fn image_warming_prompt_row(is_zh: bool, query: &str) -> ResultRow {
    let (title, subtitle) = if is_zh {
        (
            format!("正在后台唤醒本地以文搜图引擎 · \"{query}\""),
            "EmbeddingGemma 2 就绪后将自动刷新结果 · 也可按 Enter 查看 AI 与模型设置".to_string(),
        )
    } else {
        (
            format!("Warming offline image search for \"{query}\"…"),
            "Results will refresh automatically once EmbeddingGemma 2 is warm · Press Enter for AI settings".to_string(),
        )
    };
    ResultRow {
        id: "open-settings:ai".to_string(),
        title,
        subtitle,
        path: Some("open-settings:ai".to_string()),
        kind: ResultKind::Settings,
        availability: None,
        category_badge: Some(if is_zh { "图片" } else { "IMG" }.to_string()),
        icon_data_uri: None,
        symbol: Some("image".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

pub(crate) fn image_settings_prompt_row(
    is_zh: bool,
    with_query: bool,
    error_detail: Option<&str>,
) -> ResultRow {
    let (title, subtitle) = if with_query {
        let title = if is_zh {
            "本地以文搜图尚未就绪 — 前往 AI 与模型设置".to_string()
        } else {
            "Offline Image Search Not Ready — Open AI & Models Settings".to_string()
        };
        let subtitle = if let Some(err) = error_detail {
            if is_zh {
                format!("EmbeddingGemma 2 图像检索暂不可用（{err}）· 按 Enter 配置")
            } else {
                format!("EmbeddingGemma 2 unavailable ({err}) · Press Enter to configure")
            }
        } else if is_zh {
            "需在「AI 与模型」下载 EmbeddingGemma 2 与图像投影权重并建立图片向量索引".to_string()
        } else {
            "Download EmbeddingGemma 2 + Image Projector and index local images in AI & Models"
                .to_string()
        };
        (title, subtitle)
    } else if is_zh {
        (
            "以文搜图：输入 `img <关键词>` 或 `图 <关键词>`".to_string(),
            "基于本地 EmbeddingGemma 2 离线搜索图片 · 按 Enter 打开 AI 与模型设置".to_string(),
        )
    } else {
        (
            "Search Images Offline: `img <keywords>` or `图 <keywords>`".to_string(),
            "Powered by local EmbeddingGemma 2 · Press Enter to open AI & Models settings"
                .to_string(),
        )
    };

    ResultRow {
        id: "open-settings:ai".to_string(),
        title,
        subtitle,
        path: Some("open-settings:ai".to_string()),
        kind: ResultKind::Settings,
        availability: None,
        category_badge: Some(if is_zh { "图片" } else { "IMG" }.to_string()),
        icon_data_uri: None,
        symbol: Some("image".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

fn is_tr_command(raw: &str) -> bool {
    if split_command_prefix(raw, &["tr", "translate", "翻译", "译"]).is_some() {
        return true;
    }
    let first = raw.split_whitespace().next().unwrap_or("");
    if let Some(after) = first.strip_prefix("译")
        && after
            .chars()
            .next()
            .is_some_and(|c| ('\u{3400}'..='\u{9FFF}').contains(&c))
    {
        return true;
    }
    if let Some(after) = first
        .get(..2)
        .filter(|p| p.eq_ignore_ascii_case("tr"))
        .map(|_| &first[2..])
        && after
            .chars()
            .next()
            .is_some_and(|c| ('\u{3400}'..='\u{9FFF}').contains(&c))
    {
        return true;
    }
    false
}

/// Resolves the AI translation target language after `resolved_text` is known, ensuring
/// Chinese source text (including captured selection/clipboard) defaults to `"english"`
/// instead of `"simplified_chinese"` unless the query explicitly requested a language.
pub(crate) fn resolve_translation_target_lang(
    raw_query: &str,
    resolved_text: &str,
    default_target: &str,
) -> String {
    let (_, parsed_lang) = translation::parse_ai_query(raw_query, true, default_target);
    let has_explicit_lang = translation::parse_ai_query(raw_query, true, "english").1
        == translation::parse_ai_query(raw_query, true, "japanese").1;
    if !has_explicit_lang
        && parsed_lang == "simplified_chinese"
        && resolved_text
            .chars()
            .any(|c| ('\u{3400}'..='\u{9FFF}').contains(&c))
    {
        "english".to_string()
    } else {
        parsed_lang
    }
}

fn match_translation_command(
    raw: &str,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
    is_zh: bool,
) -> Option<ResultRow> {
    if !is_tr_command(raw) {
        return None;
    }
    let (parsed_text, _) =
        translation::parse_ai_query(raw, true, &settings.translation_target_lang);
    let mut from_context = false;
    let text = if !parsed_text.is_empty() {
        parsed_text
    } else if let Some(ctx_text) = captured_context.and_then(|c| c.text_payload()) {
        from_context = true;
        ctx_text.trim().to_string()
    } else {
        String::new()
    };
    let target_lang =
        resolve_translation_target_lang(raw, &text, &settings.translation_target_lang);

    let lang_label = format_target_lang_label(&target_lang, is_zh);
    let (title, subtitle) = if !text.is_empty() {
        let preview = collapse_single_line(&text, 72);
        let title = if is_zh {
            format!("AI 翻译 ({lang_label})：{preview}")
        } else {
            format!("Translate to {lang_label}: {preview}")
        };
        let subtitle = if from_context {
            if is_zh {
                format!("使用当前捕获文本 · 目标语言：{lang_label}")
            } else {
                format!("From captured context · Target: {lang_label}")
            }
        } else if is_zh {
            format!("按 Enter 流式翻译为 {lang_label}")
        } else {
            format!("Press Enter to translate into {lang_label}")
        };
        (title, subtitle)
    } else {
        let title = if is_zh {
            format!("AI 翻译 ({lang_label})…")
        } else {
            format!("Translate to {lang_label}…")
        };
        let subtitle = if is_zh {
            "输入要翻译的文本（或先选中/复制文本后按快捷键）".to_string()
        } else {
            "Type text to translate (or select/copy text first)".to_string()
        };
        (title, subtitle)
    };

    Some(ResultRow {
        id: "ai:translate".to_string(),
        title,
        subtitle,
        path: Some(text),
        kind: ResultKind::Translation,
        availability: None,
        category_badge: Some("AI · tr".to_string()),
        icon_data_uri: None,
        symbol: Some("translation".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    })
}

/// Returns command discovery hints and shortcut legend rows when the user types `?` or `？`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn match_command_discovery(
    raw: &str,
    settings: &WinSettings,
    is_zh: bool,
) -> Option<Vec<ResultRow>> {
    match_command_discovery_for_locale(raw, settings, if is_zh { "zh-Hans" } else { "en" })
}

/// Returns command & search-filter discovery hints localized across all 8 supported locales,
/// visually grouped into 5 categories (`#169`) with 1-line live examples and Enter-to-prefill.
pub(crate) fn match_command_discovery_for_locale(
    raw: &str,
    settings: &WinSettings,
    locale: &str,
) -> Option<Vec<ResultRow>> {
    if !matches!(raw.trim(), "?" | "？") {
        return None;
    }
    let is_zh = crate::i18n::AppLocale::from_locale_str(locale) == crate::i18n::AppLocale::ZhHans;

    let cat_search = crate::i18n::t(locale, "palette.cat.search_preview").to_string();
    let cat_window = crate::i18n::t(locale, "palette.cat.window_tiling").to_string();
    let cat_clipboard = crate::i18n::t(locale, "palette.cat.clipboard_snippets").to_string();
    let cat_ai = crate::i18n::t(locale, "palette.cat.local_ai").to_string();
    let cat_tabs = crate::i18n::t(locale, "palette.cat.tabs_scripts").to_string();

    struct HintSpec {
        id: &'static str,
        fill_prefix: &'static str,
        badge: &'static str,
        symbol: &'static str,
        zh_title: &'static str,
        en_title: &'static str,
        zh_sub: &'static str,
        en_sub: &'static str,
    }

    let push_spec = |rows: &mut Vec<ResultRow>, header: &mut Option<String>, spec: &HintSpec| {
        rows.push(ResultRow {
            id: format!("hint:{}", spec.id),
            title: if is_zh { spec.zh_title } else { spec.en_title }.to_string(),
            subtitle: if is_zh { spec.zh_sub } else { spec.en_sub }.to_string(),
            path: Some(spec.fill_prefix.to_string()),
            kind: ResultKind::CommandHint,
            availability: None,
            category_badge: Some(spec.badge.to_string()),
            icon_data_uri: None,
            symbol: Some(spec.symbol.to_string()),
            snippet: header.take(),
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    };

    let mut rows: Vec<ResultRow> = Vec::with_capacity(24 + settings.folder_aliases.len());

    // 1. Search & Preview (`palette.cat.search_preview`)
    let mut h1 = Some(cat_search);
    for (id, prefix, title_key, sub_key, example) in [
        (
            "filter:kind",
            "kind:",
            "discovery.filter_kind",
            "discovery.filter_kind_sub",
            "kind:folder / doc / image / code",
        ),
        (
            "filter:ext",
            "ext:",
            "discovery.filter_ext",
            "discovery.filter_ext_sub",
            "ext:pdf / ext:md / ext:xlsx",
        ),
        (
            "filter:modified",
            "m:",
            "discovery.filter_modified",
            "discovery.filter_modified_sub",
            "m:today / m:7d",
        ),
        (
            "filter:size",
            "s:",
            "discovery.filter_size",
            "discovery.filter_size_sub",
            "s:>10mb / size:<1mb",
        ),
    ] {
        rows.push(ResultRow {
            id: format!("hint:{id}"),
            title: format!("{} — {example}", crate::i18n::t(locale, title_key)),
            subtitle: crate::i18n::t(locale, sub_key).to_string(),
            path: Some(prefix.to_string()),
            kind: ResultKind::CommandHint,
            availability: None,
            category_badge: Some(prefix.to_string()),
            icon_data_uri: None,
            symbol: Some("command".to_string()),
            snippet: h1.take(),
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    for (alias, folder_path) in &settings.folder_aliases {
        rows.push(ResultRow {
            id: format!("hint:alias:{alias}"),
            title: if is_zh {
                format!("文件夹别名 — @{alias} <文件名>")
            } else {
                format!("Folder Alias — @{alias} <file>")
            },
            subtitle: folder_path.to_string_lossy().into_owned(),
            path: Some(format!("@{alias} ")),
            kind: ResultKind::CommandHint,
            availability: None,
            category_badge: Some(format!("@{alias}")),
            icon_data_uri: None,
            symbol: Some("folder".to_string()),
            snippet: h1.take(),
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }
    rows.push(ResultRow {
        id: "hint:shortcuts".to_string(),
        title: crate::i18n::t(locale, "discovery.shortcuts_title").to_string(),
        subtitle: crate::i18n::t(locale, "discovery.shortcuts_win_legend").to_string(),
        path: None,
        kind: ResultKind::CommandHint,
        availability: None,
        category_badge: Some(crate::i18n::t(locale, "discovery.shortcuts_badge").to_string()),
        icon_data_uri: None,
        symbol: Some("command".to_string()),
        snippet: h1.take(),
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    });

    // 2. Window Tiling (`palette.cat.window_tiling`)
    let mut h2 = Some(cat_window);
    for spec in &[
        HintSpec {
            id: "win",
            fill_prefix: "win ",
            badge: "win",
            symbol: "window",
            zh_title: "窗口分屏 — win <方向/比例>",
            en_title: "Window Tiling — win <layout/ratio>",
            zh_sub: "例：win left → 左半屏 · win max → 最大化 · win restore → 恢复原尺寸",
            en_sub: "e.g. win left → Left Half · win max → Maximize · win restore → Undo",
        },
        HintSpec {
            id: "win-21",
            fill_prefix: "win 21",
            badge: "win 21",
            symbol: "window",
            zh_title: "比例分屏 — win 21 → 2:1 分屏",
            en_title: "Weighted Split — win 21 → 2:1 Split",
            zh_sub: "按 Enter 填入 win 21（支持 70:30 / 1:2:1 等任意多栏比例）",
            en_sub: "Press Enter to prefill win 21 (also supports 70:30, 1:2:1, etc.)",
        },
        HintSpec {
            id: "win-swap",
            fill_prefix: "win swap",
            badge: "win swap",
            symbol: "window",
            zh_title: "互换与轮换 — win swap → 互换双窗",
            en_title: "Swap & Rotate — win swap → Swap Two Windows",
            zh_sub: "例：win swap → 互换双窗 · win rotate → 顺时针轮换 2–4 窗",
            en_sub: "e.g. win swap → Swap top 2 panes · win rotate → Cycle 2–4 panes",
        },
    ] {
        push_spec(&mut rows, &mut h2, spec);
    }

    // 3. Clipboard & Snippets (`palette.cat.clipboard_snippets`)
    let mut h3 = Some(cat_clipboard);
    for spec in &[
        HintSpec {
            id: "cb",
            fill_prefix: "cb ",
            badge: "cb",
            symbol: "clipboard",
            zh_title: "剪贴板历史 — cb <关键词>",
            en_title: "Clipboard History — cb <filter>",
            zh_sub: "例：cb 图片 → 离线截图 OCR 识字、粘贴或置顶文本与文件",
            en_sub: "e.g. cb image → Offline screenshot OCR, paste, or pin clips & files",
        },
        HintSpec {
            id: "sn",
            fill_prefix: "sn ",
            badge: "sn",
            symbol: "snippet",
            zh_title: "短语片段 — sn <关键词>",
            en_title: "Snippets — sn <filter>",
            zh_sub: "例：sn 日报 → 快速展开常用文本模板与 {{date}} 动态变量",
            en_sub: "e.g. sn standup → Expand reusable templates & {{date}} variables",
        },
    ] {
        push_spec(&mut rows, &mut h3, spec);
    }

    // 4. Local AI & Web (`palette.cat.local_ai`)
    let mut h4 = Some(cat_ai);
    for spec in &[
        HintSpec {
            id: "qa",
            fill_prefix: "qa ",
            badge: "qa",
            symbol: "quick_answer",
            zh_title: "AI 问答 — qa <问题> 或 ? <问题>",
            en_title: "Ask AI — qa <question> or ? <question>",
            zh_sub: "例：qa 总结重点 → 本地文档引用问答或结合当前选中文本提问",
            en_sub: "e.g. qa summarize → Cited local doc Q&A or ask with selected text",
        },
        HintSpec {
            id: "img",
            fill_prefix: "img ",
            badge: "img",
            symbol: "image",
            zh_title: "以文搜图 — img <画面描述>",
            en_title: "Image Search — img <description>",
            zh_sub: "例：img 鹿 → 基于本地 EmbeddingGemma 2 离线搜图",
            en_sub: "e.g. img deer → Offline image search powered by EmbeddingGemma 2",
        },
        HintSpec {
            id: "tr",
            fill_prefix: "tr ",
            badge: "tr",
            symbol: "translation",
            zh_title: "AI 翻译 — tr <目标语言> <文本>",
            en_title: "AI Translate — tr <lang> <text>",
            zh_sub: "例：tr en 你好 → 流式翻译输入、当前选中或剪贴板文本",
            en_sub: "e.g. tr zh hello → Stream-translate typed, selected, or copied text",
        },
    ] {
        push_spec(&mut rows, &mut h4, spec);
    }

    // 5. Browser Tabs, Scripts & Quicklinks (`palette.cat.tabs_scripts`)
    let mut h5 = Some(cat_tabs);
    for spec in &[
        HintSpec {
            id: "tab",
            fill_prefix: "tab ",
            badge: "tab",
            symbol: "browser_tab",
            zh_title: "浏览器标签页 — tab <关键词>",
            en_title: "Browser Tabs — tab <query>",
            zh_sub: "例：tab github → 切换浏览器标签页（零扩展 · 自动跳过无痕窗口）",
            en_sub: "e.g. tab github → Switch open browser tabs (zero extension · skips private)",
        },
        HintSpec {
            id: "bm",
            fill_prefix: "bm ",
            badge: "bm",
            symbol: "bookmark",
            zh_title: "浏览器书签 — bm <关键词>",
            en_title: "Bookmarks — bm <keyword>",
            zh_sub: "例：bm rust → 检索 Chrome / Edge / Brave / Firefox 本地书签",
            en_sub: "e.g. bm rust → Search Chrome / Edge / Brave / Firefox bookmarks",
        },
    ] {
        push_spec(&mut rows, &mut h5, spec);
    }

    for link in &settings.custom_quicklinks {
        let fill = if link.url_template.contains("{query}") {
            format!("{} ", link.keyword)
        } else {
            link.keyword.clone()
        };
        rows.push(ResultRow {
            id: format!("hint:custom-quicklink:{}", link.id),
            title: if link.url_template.contains("{query}") {
                format!("{} — {} <query>", link.name, link.keyword)
            } else {
                format!("{} — {}", link.name, link.keyword)
            },
            subtitle: link.url_template.clone(),
            path: Some(fill),
            kind: ResultKind::CommandHint,
            availability: None,
            category_badge: Some(link.keyword.clone()),
            icon_data_uri: None,
            symbol: Some("globe".to_string()),
            snippet: h5.take(),
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
    }

    for spec in &[
        HintSpec {
            id: "g",
            fill_prefix: "g ",
            badge: "g",
            symbol: "globe",
            zh_title: "Google 搜索 — g <关键词>",
            en_title: "Google Search — g <query>",
            zh_sub: "例：g rust async → 在默认浏览器打开 Google 搜索",
            en_sub: "e.g. g rust async → Search Google in default browser",
        },
        HintSpec {
            id: "gh",
            fill_prefix: "gh ",
            badge: "gh",
            symbol: "globe",
            zh_title: "GitHub 搜索 — gh <关键词>",
            en_title: "GitHub Search — gh <query>",
            zh_sub: "例：gh lumen → 在默认浏览器检索 GitHub 仓库与代码",
            en_sub: "e.g. gh lumen → Search GitHub repositories and code",
        },
        HintSpec {
            id: "bd",
            fill_prefix: "bd ",
            badge: "bd",
            symbol: "globe",
            zh_title: "百度搜索 — bd <关键词>",
            en_title: "Baidu Search — bd <query>",
            zh_sub: "在默认浏览器打开百度搜索",
            en_sub: "Search Baidu in default browser",
        },
        HintSpec {
            id: "zh",
            fill_prefix: "zh ",
            badge: "zh",
            symbol: "globe",
            zh_title: "知乎搜索 — zh <关键词>",
            en_title: "Zhihu Search — zh <query>",
            zh_sub: "在默认浏览器打开知乎搜索",
            en_sub: "Search Zhihu in default browser",
        },
        HintSpec {
            id: "wiki",
            fill_prefix: "wiki ",
            badge: "wiki",
            symbol: "globe",
            zh_title: "维基百科 — wiki <词条>",
            en_title: "Wikipedia — wiki <query>",
            zh_sub: "在默认浏览器检索维基百科",
            en_sub: "Search Wikipedia in default browser",
        },
        HintSpec {
            id: "map",
            fill_prefix: "map ",
            badge: "map",
            symbol: "globe",
            zh_title: "地图搜索 — map <地点>",
            en_title: "Maps Search — map <place>",
            zh_sub: "在默认浏览器打开 Google 地图搜索",
            en_sub: "Search Google Maps in default browser",
        },
    ] {
        push_spec(&mut rows, &mut h5, spec);
    }

    Some(rows)
}

fn is_qa_command(raw: &str) -> bool {
    if split_command_prefix(raw, &["ai", "qa", "ask", "问"]).is_some() {
        return true;
    }
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('?')
        .or_else(|| trimmed.strip_prefix('？'))
        .is_some_and(|rest| !rest.trim().is_empty())
}

fn match_qa_command(
    raw: &str,
    settings: &WinSettings,
    captured_context: Option<&CapturedContext>,
    active_scope: Option<&str>,
    is_zh: bool,
) -> Option<ResultRow> {
    if !is_qa_command(raw) {
        return None;
    }
    let scope_name = active_scope.map(|p| {
        std::path::Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(p)
            .to_string()
    });
    let (parsed_text, _) =
        translation::parse_ai_query(raw, false, &settings.translation_target_lang);
    let selected_text = match captured_context {
        Some(CapturedContext::SelectedText { text, .. }) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        _ => None,
    };

    let mut from_context = false;
    let mut with_selection = false;
    let (display_text, resolved_prompt) = if !parsed_text.is_empty() {
        if let Some(sel) = selected_text
            && scope_name.is_none()
        {
            with_selection = true;
            let combined = format!("{parsed_text}\n\n---\n{sel}");
            (parsed_text, combined)
        } else {
            (parsed_text.clone(), parsed_text)
        }
    } else if scope_name.is_none()
        && let Some(ctx_text) = captured_context.and_then(|c| c.text_payload())
    {
        from_context = true;
        let trimmed = ctx_text.trim().to_string();
        (trimmed.clone(), trimmed)
    } else {
        (String::new(), String::new())
    };

    let (title, subtitle) = if !display_text.is_empty() {
        let preview = collapse_single_line(&display_text, 72);
        let title = if is_zh {
            format!("AI 问答：{preview}")
        } else {
            format!("Ask AI: {preview}")
        };
        let subtitle = if let Some(folder) = scope_name.as_deref() {
            if is_zh {
                format!("检索「{folder}」本地文档 · 按 Enter 获取带引用回答")
            } else {
                format!("Search local docs in “{folder}” · Press Enter for cited answer")
            }
        } else if from_context {
            if is_zh {
                "使用当前捕获文本提问 · 按 Enter 生成回答".to_string()
            } else {
                "Using captured context · Press Enter for quick answer".to_string()
            }
        } else if with_selection {
            if is_zh {
                "将附带当前选中文本提问 · 按 Enter 生成回答".to_string()
            } else {
                "Includes selected text · Press Enter for quick answer".to_string()
            }
        } else if is_zh {
            "按 Enter 获取 AI 回答".to_string()
        } else {
            "Press Enter for AI quick answer".to_string()
        };
        (title, subtitle)
    } else {
        let title = if let Some(folder) = scope_name.as_deref() {
            if is_zh {
                format!("向「{folder}」文档提问…")
            } else {
                format!("Ask about “{folder}”…")
            }
        } else if is_zh {
            "AI 问答…".to_string()
        } else {
            "Ask AI…".to_string()
        };
        let subtitle = if scope_name.is_some() {
            if is_zh {
                "输入问题后按 Enter，检索此目录内的本地文档并附带引用来源".to_string()
            } else {
                "Type a question and press Enter to query local documents with citations"
                    .to_string()
            }
        } else if is_zh {
            "输入问题（或先选中/复制文本后按快捷键）".to_string()
        } else {
            "Type a question (or select/copy text first)".to_string()
        };
        (title, subtitle)
    };

    Some(ResultRow {
        id: "ai:qa".to_string(),
        title,
        subtitle,
        path: Some(resolved_prompt),
        kind: ResultKind::QuickAnswer,
        availability: None,
        category_badge: Some("AI · qa".to_string()),
        icon_data_uri: None,
        symbol: Some("quick_answer".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    })
}

fn format_target_lang_label(code: &str, is_zh: bool) -> &'static str {
    match code.trim().to_ascii_lowercase().as_str() {
        "simplified_chinese" | "zh-cn" | "zh" => {
            if is_zh {
                "简体中文"
            } else {
                "Simplified Chinese"
            }
        }
        "traditional_chinese" | "zh-tw" => {
            if is_zh {
                "繁体中文"
            } else {
                "Traditional Chinese"
            }
        }
        "english" | "en" | "en-us" => {
            if is_zh {
                "英文"
            } else {
                "English"
            }
        }
        "japanese" | "ja" => {
            if is_zh {
                "日语"
            } else {
                "Japanese"
            }
        }
        "korean" | "ko" => {
            if is_zh {
                "韩语"
            } else {
                "Korean"
            }
        }
        "french" | "fr" => {
            if is_zh {
                "法语"
            } else {
                "French"
            }
        }
        "german" | "de" => {
            if is_zh {
                "德语"
            } else {
                "German"
            }
        }
        "spanish" | "es" => {
            if is_zh {
                "西班牙语"
            } else {
                "Spanish"
            }
        }
        "portuguese" | "pt" => {
            if is_zh {
                "葡萄牙语"
            } else {
                "Portuguese"
            }
        }
        "italian" | "it" => {
            if is_zh {
                "意大利语"
            } else {
                "Italian"
            }
        }
        "russian" | "ru" => {
            if is_zh {
                "俄语"
            } else {
                "Russian"
            }
        }
        "arabic" | "ar" => {
            if is_zh {
                "阿拉伯语"
            } else {
                "Arabic"
            }
        }
        _ => {
            if is_zh {
                "简体中文"
            } else {
                "Target Language"
            }
        }
    }
}

fn match_dictionary_command(raw: &str, is_zh: bool) -> Option<Vec<ResultRow>> {
    let term = dictionary::parse_dictionary_query(raw)?;
    let entries = dictionary::lookup(term);
    let terms = vec![term.to_string()];
    Some(
        entries
            .into_iter()
            .map(|entry| dictionary_entry_to_row(entry, &terms, is_zh))
            .collect(),
    )
}

fn dictionary_entry_to_row(entry: DictionaryEntry, terms: &[String], is_zh: bool) -> ResultRow {
    let mut title_parts = vec![entry.word.to_string()];
    if !entry.phonetic.is_empty() {
        title_parts.push(entry.phonetic.to_string());
    }
    if !entry.part_of_speech.is_empty() {
        title_parts.push(entry.part_of_speech.to_string());
    }
    let title = title_parts.join("  ");
    let copy_val = format!("{} — {}", entry.word, entry.definition);
    let highlight_ranges = compute_highlight_ranges(&title, terms);
    ResultRow {
        id: format!("dict:{}", entry.word),
        title,
        subtitle: entry.definition.to_string(),
        path: Some(copy_val),
        kind: ResultKind::Dictionary,
        availability: None,
        category_badge: Some(if is_zh { "词典" } else { "Dict" }.to_string()),
        icon_data_uri: None,
        symbol: Some("dictionary".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

fn match_bookmark_command(
    raw: &str,
    bookmarks: Option<&BookmarkLibrary>,
    enabled: bool,
    is_zh: bool,
) -> Option<Vec<ResultRow>> {
    let rest = split_command_prefix(raw, &["bm", "书签"])?;
    if !enabled {
        return Some(Vec::new());
    }
    let Some(lib) = bookmarks else {
        return Some(Vec::new());
    };
    let terms: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
    let rows = lib
        .search(rest, 16)
        .into_iter()
        .map(|b| bookmark_to_row(b, &terms, is_zh))
        .collect();
    Some(rows)
}

fn blend_bookmark_matches(
    raw: &str,
    bookmarks: &BookmarkLibrary,
    is_zh: bool,
) -> Vec<(ResultRow, i32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let terms: Vec<String> = trimmed.split_whitespace().map(str::to_string).collect();
    bookmarks
        .search(trimmed, 6)
        .into_iter()
        .enumerate()
        .map(|(idx, b)| {
            let t_l = b.title.to_lowercase();
            let d_l = b.domain.to_lowercase();
            let score = if t_l == lower || d_l == lower {
                76
            } else if t_l.starts_with(&lower) || d_l.starts_with(&lower) {
                68
            } else {
                58 - idx as i32
            };
            (bookmark_to_row(b, &terms, is_zh), score)
        })
        .collect()
}

fn bookmark_to_row(b: IndexedBookmark, terms: &[String], is_zh: bool) -> ResultRow {
    let title = if b.title.trim().is_empty() {
        b.domain.clone()
    } else {
        b.title
    };
    let subtitle = format!("{} · {}", b.browser, b.url);
    let highlight_ranges = compute_highlight_ranges(&title, terms);
    ResultRow {
        id: b.id,
        title,
        subtitle,
        path: Some(b.url),
        kind: ResultKind::Bookmark,
        availability: None,
        category_badge: Some(if is_zh { "书签" } else { "Bookmark" }.to_string()),
        icon_data_uri: None,
        symbol: Some("bookmark".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

/// O(1) check whether `query` enters dedicated `tab` / `tabs` / `标签页` browser-tab mode.
pub(crate) fn is_raw_tab_command(query: &str, has_scope: bool, mode: Option<&str>) -> bool {
    if mode == Some("clipboard") || has_scope {
        return false;
    }
    let raw = query.trim();
    !raw.starts_with('@') && split_command_prefix(raw, &["tab", "tabs", "标签页"]).is_some()
}

pub(crate) fn browser_tab_to_row(
    ranked: RankedPlatformTab,
    terms: &[String],
    is_zh: bool,
) -> ResultRow {
    let pt = ranked.entry;
    let id = pt.row_id();
    let title = pt.tab.title;
    let url_clean = pt.tab.url.trim().to_string();
    let subtitle = if url_clean.is_empty() {
        pt.tab.browser
    } else {
        format!("{} · {}", pt.tab.browser, url_clean)
    };
    let badge = if pt.tab.active {
        if is_zh {
            "当前标签页"
        } else {
            "Active Tab"
        }
    } else if is_zh {
        "标签页"
    } else {
        "Tab"
    };
    let highlight_ranges = compute_highlight_ranges(&title, terms);
    ResultRow {
        id,
        title,
        subtitle,
        path: (!url_clean.is_empty()).then_some(url_clean),
        kind: ResultKind::BrowserTab,
        availability: None,
        category_badge: Some(badge.to_string()),
        icon_data_uri: None,
        symbol: Some("browser_tab".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

pub(crate) fn browser_tab_empty_row(locale: &str, is_zh: bool) -> ResultRow {
    ResultRow {
        id: "tab:empty".to_string(),
        title: crate::i18n::t(locale, "tab.empty").to_string(),
        subtitle: if is_zh {
            "支持 Chrome / Edge / Brave / Vivaldi / Arc / Firefox（自动跳过无痕窗口）".to_string()
        } else {
            "Supports Chrome, Edge, Brave, Vivaldi, Arc & Firefox (private windows excluded)"
                .to_string()
        },
        path: None,
        kind: ResultKind::BrowserTab,
        availability: None,
        category_badge: Some(if is_zh { "标签页" } else { "Tab" }.to_string()),
        icon_data_uri: None,
        symbol: Some("browser_tab".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

fn browser_tab_loading_row(is_zh: bool) -> ResultRow {
    ResultRow {
        id: "tab:loading".to_string(),
        title: if is_zh {
            "正在读取已打开的浏览器标签页…".to_string()
        } else {
            "Reading open browser tabs…".to_string()
        },
        subtitle: if is_zh {
            "零浏览器扩展 · 原生 UI Automation 后台扫描中".to_string()
        } else {
            "Zero-extension native UI Automation scan in progress".to_string()
        },
        path: None,
        kind: ResultKind::BrowserTab,
        availability: None,
        category_badge: Some(if is_zh { "标签页" } else { "Tab" }.to_string()),
        icon_data_uri: None,
        symbol: Some("browser_tab".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }
}

fn match_browser_tab_command(
    raw: &str,
    tab_cache: Option<&BrowserTabCache>,
    fast_lane_only: bool,
    now_ms: u64,
    locale: &str,
    is_zh: bool,
) -> Option<Vec<ResultRow>> {
    let rest = split_command_prefix(raw, &["tab", "tabs", "标签页"])?;
    let terms: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
    if let Some(cache) = tab_cache
        && let Some(ranked) = cache.try_search_cached(rest, MAX_RESULTS, false, now_ms)
    {
        if ranked.is_empty() {
            return Some(vec![browser_tab_empty_row(locale, is_zh)]);
        }
        return Some(
            ranked
                .into_iter()
                .map(|r| browser_tab_to_row(r, &terms, is_zh))
                .collect(),
        );
    }
    if fast_lane_only {
        Some(vec![browser_tab_loading_row(is_zh)])
    } else {
        Some(vec![browser_tab_empty_row(locale, is_zh)])
    }
}

fn blend_browser_tab_matches(
    raw: &str,
    tab_cache: &BrowserTabCache,
    now_ms: u64,
    is_zh: bool,
) -> Vec<(ResultRow, i32)> {
    let trimmed = raw.trim();
    if trimmed.chars().count() < 2 {
        return Vec::new();
    }
    let Some(ranked) = tab_cache.try_search_cached(
        trimmed,
        lumen_domain::browser_tabs::MAIN_SEARCH_MAX_TAB_HITS,
        true,
        now_ms,
    ) else {
        return Vec::new();
    };
    if ranked.is_empty() {
        return Vec::new();
    }
    let terms: Vec<String> = trimmed.split_whitespace().map(str::to_string).collect();
    ranked
        .into_iter()
        .map(|item| {
            // Calibrated strictly below strong local file/app hits (79+) and above weak path filler (62).
            let blend_score = if item.score >= 90 { 66 } else { 64 };
            (browser_tab_to_row(item, &terms, is_zh), blend_score)
        })
        .collect()
}

/// Merges up to 2 asynchronously refreshed browser tab hits into `merged_rows` without ever
/// displacing strong local file/app hits (`score >= 79`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn merge_blended_tabs_into_rows(
    ranked_tabs: Vec<RankedPlatformTab>,
    merged_rows: &mut Vec<ResultRow>,
    weak_path_keys: &mut HashSet<String>,
    highlight_terms: &[String],
    is_zh: bool,
    limit: usize,
) -> bool {
    if ranked_tabs.is_empty() || limit == 0 {
        return false;
    }
    let existing_ids: HashSet<String> = merged_rows.iter().map(|r| r.id.clone()).collect();
    let new_rows: Vec<ResultRow> = ranked_tabs
        .into_iter()
        .take(lumen_domain::browser_tabs::MAIN_SEARCH_MAX_TAB_HITS)
        .filter(|r| !existing_ids.contains(&r.entry.row_id()))
        .map(|r| browser_tab_to_row(r, highlight_terms, is_zh))
        .collect();
    if new_rows.is_empty() {
        return false;
    }

    if merged_rows.iter().any(is_web_fallback_row) {
        merged_rows.retain(|r| !is_web_fallback_row(r));
    }
    let trailing_nl = merged_rows
        .iter()
        .position(|r| r.id == "ai:nl-suggest")
        .map(|idx| merged_rows.remove(idx));
    let effective_cap = limit.saturating_sub(usize::from(trailing_nl.is_some()));

    let is_weak_row = |row: &ResultRow, weak_keys: &HashSet<String>| -> bool {
        row.kind == ResultKind::File
            && row
                .path
                .as_deref()
                .map(normalize_cmp_path)
                .is_some_and(|k| weak_keys.contains(&k))
    };

    let mut changed = false;
    for row in new_rows {
        if merged_rows.len() >= effective_cap {
            if let Some(evict_idx) = merged_rows
                .iter()
                .rposition(|r| is_weak_row(r, weak_path_keys))
            {
                let evicted = merged_rows.remove(evict_idx);
                if let Some(p) = evicted.path.as_deref() {
                    weak_path_keys.remove(&normalize_cmp_path(p));
                }
            } else {
                break;
            }
        }
        let insert_idx = merged_rows
            .iter()
            .position(|r| is_weak_row(r, weak_path_keys))
            .unwrap_or(merged_rows.len());
        merged_rows.insert(insert_idx, row);
        changed = true;
    }

    if let Some(nl) = trailing_nl {
        merged_rows.push(nl);
    }
    changed
}

fn blend_script_matches(raw: &str, scripts: &ScriptCatalog, is_zh: bool) -> Vec<(ResultRow, i32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let terms: Vec<String> = trimmed.split_whitespace().map(str::to_string).collect();
    scripts
        .search(trimmed, 5)
        .into_iter()
        .enumerate()
        .map(|(idx, s)| {
            let alias_l = s.alias.to_lowercase();
            let title_l = s.title.to_lowercase();
            let score = if (!alias_l.is_empty() && alias_l == lower) || title_l == lower {
                94
            } else if (!alias_l.is_empty() && alias_l.starts_with(&lower))
                || title_l.starts_with(&lower)
            {
                82
            } else {
                66 - idx as i32
            };
            (script_to_row(s, &terms, is_zh), score)
        })
        .collect()
}

fn script_to_row(s: ScriptEntryView, terms: &[String], is_zh: bool) -> ResultRow {
    let subtitle = match (s.alias.trim().is_empty(), s.description.trim().is_empty()) {
        (false, false) => format!("{} · {}", s.alias, s.description),
        (true, false) => s.description,
        (false, true) => s.alias,
        (true, true) => s.path,
    };
    let highlight_ranges = compute_highlight_ranges(&s.title, terms);
    ResultRow {
        id: s.id.clone(),
        title: s.title,
        subtitle,
        path: Some(s.id),
        kind: ResultKind::Script,
        availability: None,
        category_badge: Some(if is_zh { "脚本" } else { "Script" }.to_string()),
        icon_data_uri: None,
        symbol: Some("script".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

#[derive(Debug, Default)]
struct ParsedFileQuery {
    words: String,
    kinds: Vec<String>,
    paths: Vec<String>,
    extensions: Vec<String>,
    structured: Vec<String>,
    sort: SearchSort,
}

/// Resolves the effective file [`SearchSort`] for a raw launcher query and UI sort state.
pub(crate) fn effective_file_sort_for_query(
    raw: &str,
    scoped_directory: Option<&str>,
    ui_sort: SearchSort,
) -> SearchSort {
    ParsedFileQuery::parse(raw.trim(), scoped_directory).effective_sort(ui_sort)
}

/// Strips any unquoted inline sort tokens (`size:desc`, `time:asc`, `sort:...`, etc.)
/// recognized by [`SearchSort::parse_token`] from a file search query, returning
/// `(cleaned_query, changed)`.
pub(crate) fn strip_inline_sort_tokens(raw: &str) -> (String, bool) {
    let tokens = tokenize_query(raw);
    let mut kept = Vec::with_capacity(tokens.len());
    let mut changed = false;
    for token in tokens {
        if SearchSort::parse_token(&token).is_some() {
            changed = true;
        } else {
            kept.push(token);
        }
    }
    if !changed {
        return (raw.to_string(), false);
    }
    (kept.join(" "), true)
}

/// Returns `true` when the trailing search token should display inline structured-filter
/// autocomplete chips (`size:`, `modified:`, `time:`, `kind:`, `ext:`; plus quiet `sort:`
/// completion only after an explicit colon).
pub fn has_query_filter_hints(raw: &str) -> bool {
    if raw.is_empty() || raw.ends_with(char::is_whitespace) {
        return false;
    }
    let trimmed = raw.trim_start();
    // Never show file filter chips while inside a dedicated command mode.
    let first_lower = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if trimmed.contains(char::is_whitespace)
        && matches!(
            first_lower.as_str(),
            "tr" | "qa"
                | "?"
                | "cb"
                | "clip"
                | "sn"
                | "win"
                | "img"
                | "bm"
                | "tab"
                | "tabs"
                | "标签页"
                | "g"
                | "bd"
                | "zh"
                | "gh"
                | "wiki"
                | "map"
                | "译"
                | "翻译"
                | "问"
        )
    {
        return false;
    }
    let token = raw.split_whitespace().last().unwrap_or("");
    let lower = token.to_ascii_lowercase();
    if lower.len() >= 3
        && lower.as_bytes()[0].is_ascii_alphabetic()
        && lower.as_bytes()[1] == b':'
        && matches!(lower.as_bytes()[2], b'\\' | b'/')
    {
        return false;
    }
    if matches!(
        lower.as_str(),
        "s" | "si"
            | "siz"
            | "size"
            | "sz"
            | "m"
            | "mo"
            | "mod"
            | "modi"
            | "modif"
            | "modifi"
            | "modifie"
            | "modified"
            | "mt"
            | "mti"
            | "mtim"
            | "mtime"
            | "ti"
            | "tim"
            | "time"
            | "k"
            | "ki"
            | "kin"
            | "kind"
            | "e"
            | "ex"
            | "ext"
            | "big"
            | "largest"
            | "small"
            | "smallest"
            | "new"
            | "newest"
            | "old"
            | "oldest"
    ) {
        return true;
    }
    let normalized = lower.replace('：', ":");
    if let Some(val) = normalized
        .strip_prefix("size:")
        .or_else(|| normalized.strip_prefix("sz:"))
        .or_else(|| normalized.strip_prefix("s:"))
    {
        if matches!(
            val,
            "desc" | "asc" | "big" | "small" | "large" | "largest" | "smallest" | "max" | "min"
        ) {
            return false;
        }
        return val.is_empty()
            || [
                ">10mb",
                ">100mb",
                "<1mb",
                "1mb..50mb",
                "desc",
                "asc",
                "big",
                "small",
                "large",
                "largest",
                "smallest",
                "max",
                "min",
            ]
            .iter()
            .any(|p| p.starts_with(val) && *p != val);
    }
    if let Some(val) = normalized
        .strip_prefix("modified:")
        .or_else(|| normalized.strip_prefix("mtime:"))
        .or_else(|| normalized.strip_prefix("time:"))
        .or_else(|| normalized.strip_prefix("date:"))
        .or_else(|| normalized.strip_prefix("mod:"))
        .or_else(|| normalized.strip_prefix("m:"))
    {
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
            return false;
        }
        return val.is_empty()
            || [
                "today",
                "yesterday",
                "week",
                "7d",
                "30d",
                "desc",
                "asc",
                "new",
                "old",
                "newest",
                "oldest",
                "latest",
                "recent",
            ]
            .iter()
            .any(|p| p.starts_with(val) && *p != val);
    }
    if let Some(val) = normalized.strip_prefix("kind:") {
        return val.is_empty()
            || ["folder", "doc", "image", "video", "code", "archive"]
                .iter()
                .any(|p| p.starts_with(val) && *p != val);
    }
    if let Some(val) = normalized.strip_prefix("ext:") {
        return val.is_empty()
            || ["pdf", "md", "docx", "xlsx", "png"]
                .iter()
                .any(|p| p.starts_with(val) && *p != val);
    }
    if let Some(val) = normalized.strip_prefix("sort:") {
        return val.is_empty()
            || ["time", "time-asc", "size", "size-asc"]
                .iter()
                .any(|p| p.starts_with(val) && *p != val);
    }
    false
}

fn is_structured_filter_token(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    if let Some(raw) = lower
        .strip_prefix("size:")
        .or_else(|| lower.strip_prefix("sz:"))
        .or_else(|| lower.strip_prefix("s:"))
    {
        return !raw.is_empty()
            && raw
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '>' | '<' | '=' | '.'));
    }
    if let Some(raw) = lower
        .strip_prefix("modified:")
        .or_else(|| lower.strip_prefix("mtime:"))
        .or_else(|| lower.strip_prefix("time:"))
        .or_else(|| lower.strip_prefix("date:"))
        .or_else(|| lower.strip_prefix("mod:"))
        .or_else(|| lower.strip_prefix("m:"))
    {
        return matches!(raw, "today" | "yesterday" | "week" | "month")
            || (!raw.is_empty()
                && raw
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '>' | '<' | '.')));
    }
    false
}

impl ParsedFileQuery {
    fn parse(raw: &str, scoped_directory: Option<&str>) -> Self {
        let mut parsed = Self::default();
        if let Some(scope) = scoped_directory {
            let normalized = normalize_directory_scope(scope);
            if !normalized.is_empty() {
                parsed.paths.push(normalized);
            }
        }

        let tokens = tokenize_query(raw);
        let mut words = Vec::new();
        for token in tokens {
            let lower = token.to_ascii_lowercase();
            if let Some(kind_val) = lower.strip_prefix("kind:") {
                let normalized_kind = match kind_val {
                    "folder" | "directory" => Some("folder"),
                    "doc" => Some("doc"),
                    "image" => Some("image"),
                    "video" => Some("video"),
                    "audio" => Some("audio"),
                    "code" => Some("code"),
                    "archive" => Some("archive"),
                    "app" => Some("app"),
                    _ => None,
                };
                if let Some(kind) = normalized_kind {
                    parsed.kinds.push(kind.to_string());
                } else {
                    words.push(token);
                }
            } else if lower.starts_with("path:") {
                if let Some(prefix) = parse_path_prefix(&token[5..]) {
                    parsed.paths.push(prefix);
                } else {
                    words.push(token);
                }
            } else if let Some(prefix) = parse_path_prefix(&token) {
                parsed.paths.push(prefix);
            } else if let Some(ext_raw) = lower.strip_prefix("ext:") {
                let ext = ext_raw.strip_prefix('.').unwrap_or(ext_raw);
                if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    parsed.extensions.push(format!("ext:{ext}"));
                } else {
                    words.push(token);
                }
            } else if let Some(parsed_sort) = SearchSort::parse_token(&token) {
                parsed.sort = parsed_sort;
            } else if is_structured_filter_token(&lower) {
                parsed.structured.push(lower);
            } else {
                words.push(token);
            }
        }
        parsed.words = words.join(" ");
        parsed
    }

    fn is_filtered(&self) -> bool {
        !self.kinds.is_empty()
            || !self.paths.is_empty()
            || !self.extensions.is_empty()
            || !self.structured.is_empty()
            || self.sort.is_explicit()
    }

    fn effective_sort(&self, ui_sort: SearchSort) -> SearchSort {
        if self.sort.is_explicit() {
            self.sort
        } else {
            ui_sort
        }
    }

    fn single_kind(&self) -> Option<&str> {
        let first = self.kinds.first()?;
        if self.kinds.iter().all(|k| k == first) {
            Some(first.as_str())
        } else {
            None
        }
    }

    fn engine_query_with_sort(&self, effective_sort: SearchSort) -> String {
        let mut tokens: Vec<String> = self.paths.iter().map(|p| format_engine_path(p)).collect();
        tokens.extend(self.kinds.iter().map(|k| format!("kind:{k}")));
        tokens.extend(self.extensions.iter().cloned());
        tokens.extend(self.structured.iter().cloned());
        if let Some(sort_tok) = effective_sort.canonical_token() {
            tokens.push(sort_tok.to_string());
        }
        if !self.words.is_empty() {
            tokens.push(self.words.clone());
        }
        tokens.join(" ")
    }

    #[cfg(test)]
    fn engine_query(&self) -> String {
        self.engine_query_with_sort(self.sort)
    }

    fn highlight_terms(&self) -> Vec<String> {
        let mut terms = Vec::new();
        for part in tokenize_query(&self.words) {
            let stripped = part.trim_matches(|c| matches!(c, '"' | '“' | '”'));
            for piece in stripped.split_whitespace() {
                if !piece.is_empty()
                    && !terms.iter().any(|t: &String| t.eq_ignore_ascii_case(piece))
                {
                    terms.push(piece.to_string());
                }
            }
        }
        terms
    }
}

fn format_engine_path(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        // Escape `\` and quote chars so `src/query.rs` never treats trailing `\"` as an escaped quote.
        let mut escaped = String::with_capacity(path.len() + 4);
        for ch in path.chars() {
            if matches!(ch, '\\' | '"' | '“' | '”') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        format!("\"{escaped}\"")
    } else {
        path.to_string()
    }
}

fn parse_path_prefix(token: &str) -> Option<String> {
    let unquoted = token.trim_matches(|c| matches!(c, '"' | '“' | '”'));
    if unquoted.starts_with('/') || unquoted.starts_with("~/") || unquoted.starts_with(r"~\") {
        return Some(unquoted.to_string());
    }
    let clean = strip_windows_verbatim_prefix(&unquoted.replace('/', "\\"));
    let bytes = clean.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return Some(clean);
    }
    if clean.starts_with(r"\\") && clean.len() > 2 {
        return Some(clean);
    }
    None
}

fn tokenize_query(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;

    for ch in raw.chars() {
        if matches!(ch, '"' | '“' | '”') {
            current.push(ch);
            in_quote = !in_quote;
        } else if ch.is_whitespace() && !in_quote {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn app_to_row(
    entry: &crate::apps::AppEntry,
    apps: &AppCatalog,
    highlight_terms: &[String],
    is_zh: bool,
    cached_icons_only: bool,
) -> ResultRow {
    let icon_data_uri = entry.icon_data_uri.clone().or_else(|| {
        if cached_icons_only {
            apps.cached_icon(&entry.id)
        } else {
            apps.icon_for(entry)
        }
    });
    let highlight_ranges = compute_highlight_ranges(&entry.name, highlight_terms);
    ResultRow {
        id: entry.id.clone(),
        title: entry.name.clone(),
        subtitle: entry.subtitle.clone(),
        path: Some(entry.launch_path.to_string_lossy().into_owned()),
        kind: ResultKind::App,
        availability: Some("local".to_string()),
        category_badge: Some(if is_zh { "应用" } else { "App" }.to_string()),
        icon_data_uri,
        symbol: Some("app".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges,
        mtime: None,
        size_bytes: None,
    }
}

#[cfg(test)]
fn hit_to_row(hit: Hit, highlight_terms: &[String], file_icons: &FileIconCache) -> ResultRow {
    hit_to_row_with_options(hit, highlight_terms, file_icons, false, false)
}

pub(crate) fn hit_to_row_with_options(
    hit: Hit,
    highlight_terms: &[String],
    file_icons: &FileIconCache,
    is_zh: bool,
    cached_icons_only: bool,
) -> ResultRow {
    let is_dir = hit.kind == "directory";
    let is_placeholder = hit.availability == "placeholder";
    let category_badge = if is_dir {
        Some(if is_zh { "文件夹" } else { "Folder" }.to_string())
    } else if let Some(ext) = extension_of(&hit.name).or_else(|| extension_of(&hit.path)) {
        Some(ext.to_ascii_uppercase())
    } else {
        Some(if is_zh { "文件" } else { "File" }.to_string())
    };
    let symbol = symbol_for_hit(&hit.name, &hit.path, is_dir).to_string();
    let has_preview =
        hit.availability != "placeholder" && hit.snippet.as_ref().is_some_and(|s| !s.is_empty());
    let subtitle = parent_display(&hit.path);
    let highlight_ranges = compute_highlight_ranges(&hit.name, highlight_terms);
    let icon_data_uri = if cached_icons_only {
        file_icons.cached_icon_for_path(&hit.path, is_dir, is_placeholder)
    } else {
        file_icons.icon_for_path(&hit.path, is_dir, is_placeholder)
    };

    ResultRow {
        id: hit.path.clone(),
        title: hit.name,
        subtitle,
        path: Some(hit.path),
        kind: ResultKind::File,
        availability: Some(hit.availability),
        category_badge,
        icon_data_uri,
        symbol: Some(symbol),
        snippet: hit.snippet,
        pdf_page: hit.pdf_page,
        has_preview,
        highlight_ranges,
        mtime: hit.mtime,
        size_bytes: hit.size_bytes,
    }
}

fn extension_of(path: &str) -> Option<&str> {
    let file_name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let (_, ext) = file_name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 12).then_some(ext)
}

fn parent_display(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(idx) if idx > 0 => {
            let parent = &trimmed[..idx];
            if parent.len() == 2 && parent.as_bytes()[1] == b':' {
                format!("{parent}\\")
            } else {
                parent.to_string()
            }
        }
        Some(0) => "/".to_string(),
        _ => path.to_string(),
    }
}

fn symbol_for_hit(name: &str, path: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    let ext = extension_of(name)
        .or_else(|| extension_of(path))
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("xlsx" | "xls" | "csv" | "tsv" | "ods") => "table",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "heic") => "image",
        Some("mp4" | "mov" | "mkv" | "avi" | "webm") => "video",
        Some("mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg") => "audio",
        Some("zip" | "rar" | "7z" | "gz" | "tar") => "archive",
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "cpp" | "h" | "hpp" | "java"
            | "json" | "yaml" | "yml" | "toml" | "xml" | "html" | "htm" | "css" | "sql" | "sh",
        ) => "code",
        Some("pdf" | "doc" | "docx" | "ppt" | "pptx" | "txt" | "md" | "markdown" | "rtf") => "doc",
        _ => "file",
    }
}

/// Computes merged UTF-16 code unit `(start, end)` highlight spans for `terms` inside `text`.
fn compute_highlight_ranges(text: &str, terms: &[String]) -> Vec<(usize, usize)> {
    if text.is_empty() || terms.is_empty() {
        return Vec::new();
    }

    let mut char_positions: Vec<(usize, char)> = Vec::new();
    let mut utf16_offsets: Vec<usize> = Vec::new();
    let mut acc_utf16 = 0usize;
    for ch in text.chars() {
        utf16_offsets.push(acc_utf16);
        char_positions.push((acc_utf16, ch));
        acc_utf16 += ch.len_utf16();
    }
    utf16_offsets.push(acc_utf16);

    let lower_chars: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    // Map lowercase char back only cleanly when char counts match 1:1 (fallback byte-safe for ASCII/BMP).
    if lower_chars.len() != char_positions.len() {
        let lower_ascii = text.to_ascii_lowercase();
        let mut ranges = Vec::new();
        for term in terms.iter().take(16) {
            let needle = term.to_ascii_lowercase();
            if needle.is_empty() {
                continue;
            }
            let mut from = 0;
            while let Some(pos) = lower_ascii[from..].find(&needle) {
                let byte_start = from + pos;
                let byte_end = byte_start + needle.len();
                let u16_start = text[..byte_start].encode_utf16().count();
                let u16_end = u16_start + text[byte_start..byte_end].encode_utf16().count();
                ranges.push((u16_start, u16_end));
                from = byte_end;
            }
        }
        return merge_ranges(ranges);
    }

    let mut ranges = Vec::new();
    let mut pinyin_map: Option<lumen::PinyinKeyMap> = None;
    let has_han = text
        .chars()
        .any(|c| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{2ffff}'));

    for term in terms.iter().take(16) {
        let needle: Vec<char> = term.chars().flat_map(|c| c.to_lowercase()).collect();
        if needle.is_empty() {
            continue;
        }
        let mut matched_literal = false;
        if needle.len() <= lower_chars.len() {
            let mut i = 0usize;
            while i + needle.len() <= lower_chars.len() {
                if lower_chars[i..i + needle.len()] == needle[..] {
                    ranges.push((utf16_offsets[i], utf16_offsets[i + needle.len()]));
                    matched_literal = true;
                    i += needle.len();
                } else {
                    i += 1;
                }
            }
        }
        if !matched_literal && has_han {
            let ascii_term: String = term
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if ascii_term.len() >= 2 && term.trim().chars().all(|c| c.is_ascii_alphanumeric()) {
                let map = pinyin_map.get_or_insert_with(|| lumen::pinyin_key_map(text));
                let mut push_spans = |haystack: &str, spans: &[(usize, usize)]| -> usize {
                    let mut pushed = 0usize;
                    let mut from = 0usize;
                    while let Some(pos) = haystack[from..].find(&ascii_term) {
                        let start = from + pos;
                        let end = start + ascii_term.len();
                        if end <= spans.len() {
                            let c_start = spans[start].0;
                            let c_end = spans[end - 1].1;
                            if c_start < c_end && c_end < utf16_offsets.len() {
                                ranges.push((utf16_offsets[c_start], utf16_offsets[c_end]));
                                pushed += 1;
                            }
                        }
                        from = end;
                    }
                    pushed
                };
                if !map.full.is_empty() {
                    let matched_full = push_spans(&map.full, &map.full_char_spans);
                    if matched_full == 0 && !map.initials.is_empty() {
                        push_spans(&map.initials, &map.initial_char_spans);
                    }
                } else if !map.initials.is_empty() {
                    push_spans(&map.initials, &map.initial_char_spans);
                }
            }
        }
    }
    merge_ranges(ranges)
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if start >= end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
        if merged.len() >= 64 {
            break;
        }
    }
    merged
}

pub(crate) fn normalize_cmp_path(path: &str) -> String {
    strip_windows_verbatim_prefix(&path.trim().replace('/', "\\"))
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppEntry;
    use lumen::{Scope, scan};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-search-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn setup_engine_fixture(name: &str) -> (PathBuf, PathBuf, EngineHandle) {
        let root = unique_temp_dir(name);
        let docs = root.join("Documents");
        let space_dir = root.join("My Projects");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&space_dir).unwrap();
        fs::write(docs.join("Budget 2026.xlsx"), b"placeholder-bytes").unwrap();
        fs::write(
            docs.join("Quarterly Notes.md"),
            b"Quarterly revenue forecast for Q3",
        )
        .unwrap();
        fs::write(docs.join("Design.pdf"), b"%PDF-1.4").unwrap();
        fs::write(
            space_dir.join("Roadmap Draft.txt"),
            b"Lumen Windows roadmap milestone",
        )
        .unwrap();

        let db = root.join("index.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            documents: true,
            ..Scope::default()
        };
        scan(&db, &scope).unwrap();

        let engine = EngineHandle::open(&db).unwrap();
        (root, docs, engine)
    }

    fn sample_apps() -> AppCatalog {
        AppCatalog::new(vec![
            AppEntry {
                id: "app:calc".to_string(),
                name: "Calculator".to_string(),
                launch_path: PathBuf::from(
                    r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                ),
                subtitle: "Windows App".to_string(),
                keywords: vec![],
                icon_data_uri: Some("data:image/png;base64,AA==".to_string()),
                is_uwp: true,
            },
            AppEntry {
                id: "app:budget".to_string(),
                name: "Budget Planner".to_string(),
                launch_path: PathBuf::from(r"C:\Apps\Budget Planner.lnk"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
        ])
    }

    #[test]
    fn empty_unscoped_query_returns_no_rows() {
        let (root, _, engine) = setup_engine_fixture("empty");
        let rows = evaluate_search(
            &QueryState::default(),
            &engine,
            &sample_apps(),
            &WinSettings::default(),
        );
        assert!(rows.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn web_quicklinks_and_calc_and_system_actions_rank_properly() {
        let (root, _, engine) = setup_engine_fixture("quicklinks");
        let apps = sample_apps();
        let settings = WinSettings {
            locale: Some("zh-CN".to_string()),
            ..Default::default()
        };

        // Web quicklinks
        let gh = evaluate_search(
            &QueryState {
                query: "gh lumen windows".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert_eq!(gh.len(), 1);
        assert_eq!(gh[0].kind, ResultKind::WebQuicklink);
        assert_eq!(
            gh[0].path.as_deref(),
            Some("https://github.com/search?q=lumen%20windows")
        );

        let wiki_zh = evaluate_search(
            &QueryState {
                query: "wiki rust".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(
            wiki_zh[0]
                .path
                .as_deref()
                .unwrap()
                .starts_with("https://zh.wikipedia.org/w/index.php?search=rust")
        );

        let bd = evaluate_search(
            &QueryState {
                query: "bd rust".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert_eq!(
            bd[0].path.as_deref(),
            Some("https://www.baidu.com/s?wd=rust")
        );

        // Calculation row at index 0
        let calc = evaluate_search(
            &QueryState {
                query: "12 * 10".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert_eq!(calc[0].kind, ResultKind::Calculation);
        assert_eq!(calc[0].title, "120");
        assert_eq!(calc[0].path.as_deref(), Some("120"));

        // Bilingual system action
        let lock = evaluate_search(
            &QueryState {
                query: "锁屏".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(
            lock.iter()
                .any(|r| r.kind == ResultKind::SystemAction && r.id == "system:lock")
        );

        // App boost ("calc" -> Calculator ranks above files)
        let app_hit = evaluate_search(
            &QueryState {
                query: "calc".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert_eq!(app_hit[0].kind, ResultKind::App);
        assert_eq!(app_hit[0].id, "app:calc");
        assert_eq!(
            app_hit[0].icon_data_uri.as_deref(),
            Some("data:image/png;base64,AA==")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn directory_scope_breadcrumbs_aliases_and_qualifiers_filter_files() {
        let (root, docs, engine) = setup_engine_fixture("scope");
        let space_dir = root.join("My Projects");
        let apps = sample_apps();
        let mut settings = WinSettings::default();
        assert!(settings.set_folder_alias("proj", space_dir.clone()));

        // Scope breadcrumb restricts results to `Documents`
        let canonical_docs = fs::canonicalize(&docs).unwrap_or(docs.clone());
        let scoped = evaluate_search(
            &QueryState {
                query: "revenue".to_string(),
                scope_stack: vec![ScopeBreadcrumb {
                    path: canonical_docs.to_string_lossy().into_owned(),
                    name: "Documents".to_string(),
                }],
                mode: None,
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(
            scoped
                .iter()
                .any(|r| r.kind == ResultKind::File && r.title == "Quarterly Notes.md"),
            "expected Quarterly Notes.md in scoped results: {scoped:?}"
        );
        let note_row = scoped
            .iter()
            .find(|r| r.title == "Quarterly Notes.md")
            .unwrap();
        assert!(note_row.has_preview);
        assert!(note_row.snippet.is_some());
        assert_eq!(note_row.category_badge.as_deref(), Some("MD"));
        assert_eq!(note_row.availability.as_deref(), Some("local"));

        // Folder alias expansion (`@proj` and `proj roadmap`) with space in folder name!
        let canonical_space = fs::canonicalize(&space_dir).unwrap_or(space_dir.clone());
        settings.set_folder_alias("proj", canonical_space);
        let alias_hits = evaluate_search(
            &QueryState {
                query: "@proj roadmap".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(
            alias_hits
                .iter()
                .any(|r| r.kind == ResultKind::File && r.title == "Roadmap Draft.txt"),
            "expected Roadmap Draft.txt from @proj alias: {alias_hits:?}"
        );

        // `ext:pdf` and `kind:doc` qualifiers
        let pdf_hits = evaluate_search(
            &QueryState {
                query: "ext:pdf design".to_string(),
                ..Default::default()
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(pdf_hits.iter().any(|r| r.title == "Design.pdf"));
        assert!(!pdf_hits.iter().any(|r| r.kind == ResultKind::App));

        // Windows directory normalization preserves backslash, strips `\\?\` verbatim prefixes,
        // and escapes spaces safely
        assert_eq!(
            normalize_directory_scope(r"C:/Users/alice/Documents/"),
            r"C:\Users\alice\Documents\"
        );
        assert_eq!(
            normalize_directory_scope(r"\\?\C:\Users\alice\Documents"),
            r"C:\Users\alice\Documents\"
        );
        assert_eq!(
            normalize_directory_scope(r"\\?\UNC\fileserver\share\docs"),
            r"\\fileserver\share\docs\"
        );
        assert_eq!(normalize_directory_scope(r"\\?\C:\"), r"C:\");
        assert_eq!(normalize_directory_scope("C:"), r"C:\");
        assert_eq!(
            format_engine_path(r"C:\Users\Alice Smith\My Docs\"),
            r#""C:\\Users\\Alice Smith\\My Docs\\""#
        );

        // Empty query inside active folder scope lists files within that scope.
        let scoped_empty = evaluate_search(
            &QueryState {
                query: String::new(),
                scope_stack: vec![ScopeBreadcrumb {
                    path: canonical_docs.to_string_lossy().into_owned(),
                    name: "Documents".to_string(),
                }],
                mode: None,
            },
            &engine,
            &apps,
            &settings,
        );
        assert!(
            scoped_empty
                .iter()
                .any(|r| r.kind == ResultKind::File && r.title == "Design.pdf"),
            "expected Design.pdf when browsing scoped Documents: {scoped_empty:?}"
        );
        assert!(
            !scoped_empty.iter().any(|r| r.title == "Roadmap Draft.txt"),
            "scoped query must not leak sibling folder hits: {scoped_empty:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn highlight_ranges_use_utf16_offsets() {
        let ranges = compute_highlight_ranges("预算 Budget 2026.xlsx", &["budget".to_string()]);
        assert_eq!(ranges, vec![(3, 9)]);

        let zh_ranges = compute_highlight_ranges("预算报告.xlsx", &["预算".to_string()]);
        assert_eq!(zh_ranges, vec![(0, 2)]);
    }

    #[test]
    fn phase3_services_route_commands_fx_icons_and_settings() {
        use crate::bookmarks::{BookmarkSource, BookmarkSourceKind};

        let (root, _, engine) = setup_engine_fixture("phase3");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let settings = WinSettings {
            clipboard_enabled: true,
            scripts_enabled: true,
            bookmarks_enabled: true,
            ..Default::default()
        };

        // Currency snapshot (custom rate check + 31-currency FX evaluation)
        let mut rates = CurrencyRateSnapshot::fallback();
        assert_eq!(rates.rates.len(), 31);
        rates.rates.insert("CNY".to_string(), 8.0);
        rates.is_fallback = false;

        // Snippets
        let mut snippets =
            SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let standup = snippets
            .upsert(
                None,
                "Daily Standup",
                "!standup",
                "Yesterday: shipped\nToday: tests",
                true,
            )
            .unwrap();

        // Clipboard history
        let mut clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let clip_item = clipboard
            .record_text_with_source(
                "hello clipboard payload",
                1_700_000_000,
                Some("Code".into()),
            )
            .unwrap();
        clipboard.toggle_pin(&clip_item.id);

        // Bookmarks
        let bm_path = root.join("Bookmarks");
        fs::write(
            &bm_path,
            r#"{
              "roots": {
                "bookmark_bar": {
                  "type": "folder",
                  "name": "Bar",
                  "children": [
                    { "type": "url", "name": "Rust Reference", "url": "https://doc.rust-lang.org/reference/" }
                  ]
                }
              }
            }"#,
        )
        .unwrap();
        let mut bookmarks = BookmarkLibrary::with_sources(
            true,
            vec![BookmarkSource {
                browser: "Chrome".to_string(),
                kind: BookmarkSourceKind::ChromiumJson,
                path: bm_path,
            }],
        );
        bookmarks.refresh_if_needed();

        // Scripts
        let scripts_dir = root.join("scripts");
        fs::create_dir_all(&scripts_dir).unwrap();
        fs::write(
            scripts_dir.join("cleanup.ps1"),
            "# @lumen.title Clean Cache\n# @lumen.alias cc\n# @lumen.description Flush temp files\nWrite-Output 'ok'\n",
        )
        .unwrap();
        let scripts = ScriptCatalog::scan(Some(&scripts_dir));

        let ctx = CapturedContext::SelectedText {
            text: "Selected paragraph".to_string(),
            app_name: Some("Notepad".to_string()),
            can_replace: true,
        };

        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: Some(&ctx),
            resolved_locale: settings.locale.as_deref(),
        };

        // File icons cache wiring (no real disk access needed)
        let fake_placeholder_hit = Hit {
            path: r"C:\NonExistent\CloudDoc.pdf".to_string(),
            name: "CloudDoc.pdf".to_string(),
            kind: "file".to_string(),
            availability: "placeholder".to_string(),
            snippet: None,
            matched_by: "name".to_string(),
            document_stamp: None,
            pdf_page: None,
            score: Some(1.0),
            mtime: None,
            size_bytes: None,
        };
        let placeholder_row = hit_to_row(fake_placeholder_hit, &[], &file_icons);
        let alias_row =
            build_alias_folder_row(r"C:\NonExistent\CloudFolder", &file_icons, false, false);
        if cfg!(windows) {
            assert!(
                placeholder_row
                    .icon_data_uri
                    .as_deref()
                    .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            );
            assert!(
                alias_row
                    .icon_data_uri
                    .as_deref()
                    .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            );
            assert!(file_icons.cached_icon(".pdf").is_some());
            assert!(file_icons.cached_icon("__dir__").is_some());
        } else {
            assert_eq!(placeholder_row.icon_data_uri, None);
            assert_eq!(alias_row.icon_data_uri, None);
        }

        // Custom FX snapshot rate (100 * 8.0 = 800)
        let fx_rows = evaluate_search_with_services(
            &QueryState {
                query: "$100 to cny".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(fx_rows[0].kind, ResultKind::Calculation);
        assert_eq!(fx_rows[0].path.as_deref(), Some("800.00"));

        // `cb` / `clip` / `剪贴板`
        for q in ["cb", "clip hello", "剪贴板"] {
            let cb_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert_eq!(cb_rows.len(), 1, "query `{q}` should hit clipboard item");
            assert_eq!(cb_rows[0].kind, ResultKind::ClipboardItem);
            assert_eq!(cb_rows[0].id, clip_item.id);
            assert_eq!(cb_rows[0].path.as_deref(), Some("hello clipboard payload"));
            assert_eq!(cb_rows[0].category_badge.as_deref(), Some("Pinned"));
        }

        // `sn` / `短语` and unscoped snippet blending
        for q in ["sn", "短语 standup", "!standup"] {
            let sn_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert!(
                sn_rows
                    .iter()
                    .any(|r| r.kind == ResultKind::Snippet && r.id == standup.id),
                "query `{q}` should surface snippet: {sn_rows:?}"
            );
            let hit = sn_rows.iter().find(|r| r.id == standup.id).unwrap();
            assert_eq!(hit.path.as_deref(), Some(standup.id.as_str()));
            assert!(hit.subtitle.starts_with("@!standup · "));
        }

        // `win` / `win 21` / `分屏`
        let win_rows = evaluate_search_with_services(
            &QueryState {
                query: "win 21".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(win_rows[0].kind, ResultKind::WindowAction);
        assert_eq!(win_rows[0].id, "window:auto-tile-2-1");
        let win_zh = evaluate_search_with_services(
            &QueryState {
                query: "分屏".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert!(!win_zh.is_empty());
        assert!(win_zh.iter().all(|r| r.kind == ResultKind::WindowAction));

        // `tr` / `翻译` with captured context fallback & explicit text
        let tr_ctx = evaluate_search_with_services(
            &QueryState {
                query: "tr".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(tr_ctx.len(), 1);
        assert_eq!(tr_ctx[0].kind, ResultKind::Translation);
        assert_eq!(tr_ctx[0].path.as_deref(), Some("Selected paragraph"));

        let tr_explicit = evaluate_search_with_services(
            &QueryState {
                query: "翻译 Good morning".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(tr_explicit[0].kind, ResultKind::Translation);
        assert_eq!(tr_explicit[0].path.as_deref(), Some("Good morning"));

        // `qa` / `问` with captured context fallback & explicit text
        let qa_ctx = evaluate_search_with_services(
            &QueryState {
                query: "qa".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(qa_ctx[0].kind, ResultKind::QuickAnswer);
        assert_eq!(qa_ctx[0].path.as_deref(), Some("Selected paragraph"));

        let qa_explicit = evaluate_search_with_services(
            &QueryState {
                query: "问 什么是异步".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(qa_explicit[0].kind, ResultKind::QuickAnswer);
        assert_eq!(
            qa_explicit[0].path.as_deref(),
            Some("什么是异步\n\n---\nSelected paragraph")
        );

        let no_ctx_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: settings.locale.as_deref(),
        };
        let qa_no_ctx = evaluate_search_with_services(
            &QueryState {
                query: "问 什么是异步".to_string(),
                ..Default::default()
            },
            &no_ctx_services,
        );
        assert_eq!(qa_no_ctx[0].kind, ResultKind::QuickAnswer);
        assert_eq!(qa_no_ctx[0].path.as_deref(), Some("什么是异步"));

        // `dict ` / `define ` / `词典 `
        for q in ["dict cache", "define: cache", "词典 缓存"] {
            let dict_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert!(
                !dict_rows.is_empty() && dict_rows.iter().all(|r| r.kind == ResultKind::Dictionary),
                "expected dictionary results for `{q}`"
            );
        }

        // `bm ` prefix and unscoped bookmark blending
        for q in ["bm rust", "rust reference"] {
            let bm_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            let bm = bm_rows
                .iter()
                .find(|r| r.kind == ResultKind::Bookmark)
                .expect("expected bookmark match");
            assert_eq!(
                bm.path.as_deref(),
                Some("https://doc.rust-lang.org/reference/")
            );
            assert_eq!(bm.subtitle, "Chrome · https://doc.rust-lang.org/reference/");
        }

        // Blended script search
        let script_rows = evaluate_search_with_services(
            &QueryState {
                query: "clean cache".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert!(
            script_rows
                .iter()
                .any(|r| r.kind == ResultKind::Script && r.title == "Clean Cache")
        );

        // Settings system action
        for q in ["settings", "设置", "偏好设置"] {
            let settings_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert!(
                settings_rows
                    .iter()
                    .any(|r| r.kind == ResultKind::Settings && r.id == "system:settings"),
                "expected Settings row for `{q}`"
            );
        }

        // Phase 4: `img` / `图` prefix prompts and non-hijacking of normal filenames.
        for q in ["img", "图", "img sunset beach", "图 日落海滩"] {
            let img_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert_eq!(img_rows.len(), 1, "query `{q}`: {img_rows:?}");
            assert_eq!(img_rows[0].kind, ResultKind::Settings);
            assert_eq!(img_rows[0].id, "open-settings:ai");
            assert_eq!(img_rows[0].category_badge.as_deref(), Some("IMG"));
        }

        let normal_img_name = root.join("image-notes.txt");
        fs::write(&normal_img_name, "normal file").unwrap();
        engine.index_directory(&root, false).unwrap();
        let non_command_rows = evaluate_search_with_services(
            &QueryState {
                query: "image-notes".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert!(
            non_command_rows
                .iter()
                .any(|r| r.kind == ResultKind::File && r.title == "image-notes.txt"),
            "normal filename `image-notes` must not be hijacked by img command: {non_command_rows:?}"
        );

        let zh_system_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("zh-CN"),
        };
        let zh_img_rows = evaluate_search_with_services(
            &QueryState {
                query: "img sunset".to_string(),
                ..Default::default()
            },
            &zh_system_services,
        );
        assert!(
            zh_img_rows[0].title.contains("前往 AI 与模型设置"),
            "system locale zh-CN with settings.locale=None must localize prompt rows: {zh_img_rows:?}"
        );

        // Disabled clipboard history blocks `cb` / `clip` / `剪贴板` commands.
        let mut disabled_clip_settings = settings.clone();
        disabled_clip_settings.clipboard_enabled = false;
        let disabled_clip_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &disabled_clip_settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en-US"),
        };
        for q in ["cb", "clip", "剪贴板"] {
            let blocked_rows = evaluate_search_with_services(
                &QueryState {
                    query: q.to_string(),
                    ..Default::default()
                },
                &disabled_clip_services,
            );
            assert!(
                blocked_rows.is_empty(),
                "clipboard_enabled=false must block `{q}`, got {blocked_rows:?}"
            );
        }

        // Captured Chinese text with `tr` defaults target language to English (not zh-CN -> zh-CN).
        let zh_ctx = CapturedContext::SelectedText {
            text: "你好，世界".to_string(),
            app_name: Some("Notepad".to_string()),
            can_replace: true,
        };
        let zh_tr_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: Some(&zh_ctx),
            resolved_locale: Some("zh-CN"),
        };
        let tr_rows = evaluate_search_with_services(
            &QueryState {
                query: "tr".to_string(),
                ..Default::default()
            },
            &zh_tr_services,
        );
        assert_eq!(tr_rows.len(), 1);
        assert_eq!(tr_rows[0].kind, ResultKind::Translation);
        assert!(
            tr_rows[0].title.contains("英文"),
            "Chinese captured text must default translate target to English, got: {}",
            tr_rows[0].title
        );
        assert_eq!(
            resolve_translation_target_lang("tr", "你好，世界", "zh-CN"),
            "english"
        );
        assert_eq!(
            resolve_translation_target_lang("tr ja", "你好，世界", "zh-CN"),
            "japanese"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn frecency_boosts_matching_results_without_overpowering_exact_matches_or_empty_query() {
        let (root, docs, engine) = setup_engine_fixture("frecency");
        let extra = docs.join("Alpha Report.txt");
        let alpha_primary = docs.join("Alpha Budget.txt");
        fs::write(&extra, b"alpha report").unwrap();
        fs::write(&alpha_primary, b"alpha budget").unwrap();
        engine.index_directory(&root, false).unwrap();

        let apps = AppCatalog::new(vec![AppEntry {
            id: "app:calc".to_string(),
            name: "calc".to_string(),
            launch_path: PathBuf::from(r"C:\Windows\System32\calc.exe"),
            subtitle: "System".to_string(),
            keywords: vec![],
            icon_data_uri: None,
            is_uwp: false,
        }]);
        let file_icons = FileIconCache::new();
        let settings = WinSettings::default();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();
        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en-US"),
        };

        let now_ms = 1_700_000_000_000u64;
        let mut frecency = FrecencyStore::with_path(root.join("frecency.json"));
        let canonical_extra = fs::canonicalize(&extra).unwrap_or(extra.clone());
        let extra_str = canonical_extra.to_string_lossy().into_owned();
        for i in 0..10 {
            frecency.record_activation(&extra_str, now_ms + i);
        }

        // Empty unscoped query still returns empty even with frecency entries.
        let empty = evaluate_search_with_options(
            &QueryState::default(),
            &services,
            SearchEvalOptions {
                frecency: Some(&frecency),
                now_ms: now_ms + 20,
                ..Default::default()
            },
        );
        assert!(empty.is_empty());

        // Frequently activated `Alpha Report.txt` outranks `Alpha Budget.txt` for query "alpha".
        let alpha_rows = evaluate_search_with_options(
            &QueryState {
                query: "alpha".to_string(),
                ..Default::default()
            },
            &services,
            SearchEvalOptions {
                frecency: Some(&frecency),
                now_ms: now_ms + 20,
                ..Default::default()
            },
        );
        assert_eq!(
            alpha_rows.first().map(|r| r.title.as_str()),
            Some("Alpha Report.txt")
        );

        // Exact app match `calc` (110) stays above a heavily-frecency-boosted file `calc-notes.txt`.
        let calc_file = docs.join("calc-notes.txt");
        fs::write(&calc_file, b"calc").unwrap();
        engine.index_directory(&root, false).unwrap();
        let canonical_calc = fs::canonicalize(&calc_file).unwrap_or(calc_file);
        for i in 0..40 {
            frecency.record_activation(&canonical_calc.to_string_lossy(), now_ms + 100 + i);
        }
        let calc_rows = evaluate_search_with_options(
            &QueryState {
                query: "calc".to_string(),
                ..Default::default()
            },
            &services,
            SearchEvalOptions {
                frecency: Some(&frecency),
                now_ms: now_ms + 200,
                ..Default::default()
            },
        );
        assert_eq!(calc_rows[0].kind, ResultKind::App);
        assert_eq!(calc_rows[0].id, "app:calc");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quicklinks_context_passthrough_rich_clipboard_rows_and_zh_badges() {
        let (root, _, engine) = setup_engine_fixture("waveb-badges");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let settings = WinSettings::default();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        let sel_ctx = CapturedContext::SelectedText {
            text: "rust\nasync runtime".to_string(),
            app_name: Some("Code".to_string()),
            can_replace: false,
        };
        let zh_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: Some(&sel_ctx),
            resolved_locale: Some("zh-CN"),
        };

        for (prefix, expected_prefix) in [
            (
                "g",
                "https://www.google.com/search?q=rust%20async%20runtime",
            ),
            ("gh", "https://github.com/search?q=rust%20async%20runtime"),
            ("bd", "https://www.baidu.com/s?wd=rust%20async%20runtime"),
            (
                "zh",
                "https://www.zhihu.com/search?type=content&q=rust%20async%20runtime",
            ),
            (
                "wiki",
                "https://zh.wikipedia.org/w/index.php?search=rust%20async%20runtime",
            ),
        ] {
            let rows = evaluate_search_with_services(
                &QueryState {
                    query: prefix.to_string(),
                    ..Default::default()
                },
                &zh_services,
            );
            assert_eq!(rows.len(), 1, "prefix `{prefix}`");
            assert_eq!(rows[0].kind, ResultKind::WebQuicklink);
            assert_eq!(rows[0].path.as_deref(), Some(expected_prefix));
            assert_eq!(rows[0].category_badge.as_deref(), Some("网页"));
        }

        // Fast lane skips slow SQLite Mode::Text queries while keeping Calc/NameFast instant.
        let fast_text = evaluate_search_with_options(
            &QueryState {
                query: "Quarterly revenue".to_string(),
                mode: Some("text".to_string()),
                ..Default::default()
            },
            &zh_services,
            SearchEvalOptions {
                cached_icons_only: true,
                fast_lane_only: true,
                ..Default::default()
            },
        );
        assert!(
            fast_text.is_empty(),
            "fast_lane_only must not run blocking Mode::Text queries"
        );

        let calc_zh = evaluate_search_with_services(
            &QueryState {
                query: "2 + 3".to_string(),
                ..Default::default()
            },
            &zh_services,
        );
        assert_eq!(calc_zh[0].category_badge.as_deref(), Some("计算"));

        let dict_zh = evaluate_search_with_services(
            &QueryState {
                query: "dict cache".to_string(),
                ..Default::default()
            },
            &zh_services,
        );
        assert_eq!(dict_zh[0].category_badge.as_deref(), Some("词典"));

        // Rich clipboard image & files rows
        let img_view = ClipboardItemView {
            id: "clip-img-1".to_string(),
            kind: "image".to_string(),
            preview: "Screenshot 1200x800".to_string(),
            text: None,
            file_path: Some(
                r"C:\Users\Alice\AppData\Local\Lumen\clipboard-media\clip-img-1.png".to_string(),
            ),
            source_app: Some("SnippingTool".to_string()),
            source_app_icon: None,
            pinned: false,
            alias: None,
            captured_at: 100,
            image_data_uri: Some("data:image/png;base64,iVBOR==".to_string()),
            paths: Vec::new(),
            expires_at_ms: None,
            ocr_text: None,
            match_kind: None,
            match_excerpt: None,
        };
        let img_row_zh = clipboard_item_to_row(img_view.clone(), &[], true);
        assert_eq!(img_row_zh.category_badge.as_deref(), Some("图片"));
        assert_eq!(
            img_row_zh.icon_data_uri.as_deref(),
            Some("data:image/png;base64,iVBOR==")
        );
        let img_row_en = clipboard_item_to_row(img_view, &[], false);
        assert_eq!(img_row_en.category_badge.as_deref(), Some("IMG"));

        let files_view = ClipboardItemView {
            id: "clip-files-1".to_string(),
            kind: "files".to_string(),
            preview: "a.txt (+1 file)".to_string(),
            text: None,
            file_path: Some(r"C:\Docs\a.txt".to_string()),
            source_app: Some("explorer".to_string()),
            source_app_icon: None,
            pinned: false,
            alias: None,
            captured_at: 101,
            image_data_uri: None,
            paths: vec![r"C:\Docs\a.txt".to_string(), r"C:\Docs\b.pdf".to_string()],
            expires_at_ms: None,
            ocr_text: None,
            match_kind: None,
            match_excerpt: None,
        };
        let files_row_zh = clipboard_item_to_row(files_view.clone(), &[], true);
        assert_eq!(files_row_zh.category_badge.as_deref(), Some("文件"));
        assert_eq!(
            files_row_zh.path.as_deref(),
            Some("C:\\Docs\\a.txt\nC:\\Docs\\b.pdf")
        );
        let files_row_en = clipboard_item_to_row(files_view, &[], false);
        assert_eq!(files_row_en.category_badge.as_deref(), Some("FILES"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn command_discovery_triggers_on_bare_question_mark_and_not_qa() {
        let (root, _, engine) = setup_engine_fixture("cmd-discovery");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let mut settings = WinSettings::default();
        settings.set_folder_alias("proj", root.clone());
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        let zh_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("zh-CN"),
        };

        for q in ["?", "？", "  ?  ", "  ？ "] {
            assert!(!is_qa_command(q), "bare `{q}` must not trigger QA");
            let state = QueryState {
                query: q.to_string(),
                ..Default::default()
            };
            assert!(
                plan_lane2_query(&state, &settings, None).is_none(),
                "bare `{q}` must not schedule Lane 2 search"
            );
            let rows = evaluate_search_with_services(&state, &zh_services);
            assert!(
                !rows.is_empty() && rows.iter().all(|r| r.kind == ResultKind::CommandHint),
                "expected CommandHint rows for `{q}`: {rows:?}"
            );
            for expected_prefix in [
                "tr ", "qa ", "cb ", "sn ", "win ", "img ", "bm ", "s:", "m:", "kind:", "ext:",
                "g ", "bd ", "zh ", "gh ", "wiki ", "map ", "@proj ",
            ] {
                assert!(
                    rows.iter()
                        .any(|r| r.path.as_deref() == Some(expected_prefix)),
                    "missing prefix `{expected_prefix}` in command discovery"
                );
            }
            // All 4 filter discovery prefixes stay flush (no trailing space) so the completion bar opens immediately.
            for filter_prefix in ["s:", "m:", "kind:", "ext:"] {
                assert!(
                    has_query_filter_hints(filter_prefix),
                    "filter discovery prefix `{filter_prefix}` must trigger filter suggestions"
                );
            }
            let legend = rows
                .iter()
                .find(|r| r.id == "hint:shortcuts")
                .expect("expected shortcut legend row");
            assert_eq!(legend.path, None);
            assert!(legend.subtitle.contains("Ctrl+Shift+Enter"));
            assert!(legend.subtitle.contains("Ctrl+Shift+C"));
            assert!(legend.subtitle.contains("Ctrl+Alt+C"));
            assert!(legend.subtitle.contains("Space / Ctrl+Y"));
            assert!(legend.subtitle.contains("Ctrl+K"));
        }

        // English & multi-locale localization check (all 8 catalogs)
        let en_rows = match_command_discovery("?", &settings, false).unwrap();
        assert!(en_rows.iter().any(|r| r.title.contains("AI Translate")));
        assert!(
            en_rows
                .iter()
                .any(|r| r.id == "hint:filter:size" && r.title.contains("Filter by Size"))
        );
        assert!(en_rows.iter().any(|r| {
            r.id == "hint:shortcuts"
                && r.subtitle.contains("Run as Admin")
                && r.subtitle.contains("Copy Path")
        }));
        let ja_rows = match_command_discovery_for_locale("?", &settings, "ja").unwrap();
        assert!(
            ja_rows
                .iter()
                .any(|r| r.id == "hint:filter:size" && r.title.contains("サイズで絞り込み"))
        );
        assert!(
            ja_rows
                .iter()
                .any(|r| r.id == "hint:shortcuts" && r.subtitle.contains("Ctrl+Shift+Enter"))
        );

        // Inside a folder scope, `?` must NOT show unscoped command discovery.
        let scoped_rows = evaluate_search_with_services(
            &QueryState {
                query: "?".to_string(),
                scope_stack: vec![ScopeBreadcrumb {
                    path: root.to_string_lossy().into_owned(),
                    name: "root".to_string(),
                }],
                mode: None,
            },
            &zh_services,
        );
        assert!(
            !scoped_rows
                .iter()
                .any(|r| r.kind == ResultKind::CommandHint),
            "scoped `?` must not trigger command discovery"
        );

        // `? <question>` and `？ <question>` MUST still trigger QuickAnswer.
        for qa_q in ["? what is rust", "？ 什么是异步", "?rust"] {
            assert!(is_qa_command(qa_q), "`{qa_q}` should trigger QA");
            let qa_rows = evaluate_search_with_services(
                &QueryState {
                    query: qa_q.to_string(),
                    ..Default::default()
                },
                &zh_services,
            );
            assert_eq!(qa_rows.len(), 1);
            assert_eq!(qa_rows[0].kind, ResultKind::QuickAnswer);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_unscoped_query_returns_pinned_snippets_and_folders() {
        use crate::protocol::QuickSwitchFolder;

        let (root, _, engine) = setup_engine_fixture("home-pinned");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let rates = CurrencyRateSnapshot::fallback();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::with_sources(false, Vec::new());
        let scripts = ScriptCatalog::scan(None);

        let mut snippets =
            SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        snippets
            .upsert(None, "Pinned Snippet", "!pin", "hello pinned", true)
            .unwrap();
        snippets
            .upsert(None, "Regular Snippet", "!reg", "hello regular", false)
            .unwrap();

        let pinned_dir = root.join("PinnedDocs");
        let unpinned_dir = root.join("UnpinnedDocs");
        fs::create_dir_all(&pinned_dir).unwrap();
        fs::create_dir_all(&unpinned_dir).unwrap();

        let settings = WinSettings {
            quick_switch_folders: vec![
                QuickSwitchFolder {
                    name: "PinnedDocs".to_string(),
                    path: pinned_dir.to_string_lossy().into_owned(),
                    pinned: true,
                },
                QuickSwitchFolder {
                    name: "UnpinnedDocs".to_string(),
                    path: unpinned_dir.to_string_lossy().into_owned(),
                    pinned: false,
                },
            ],
            ..Default::default()
        };

        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en"),
        };

        let rows = evaluate_search_with_services(&QueryState::default(), &services);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, ResultKind::Snippet);
        assert_eq!(rows[0].title, "Pinned Snippet");
        assert_eq!(rows[1].kind, ResultKind::QuickSwitchFolder);
        assert_eq!(rows[1].title, "PinnedDocs");

        // When neither pinned snippets nor pinned folders exist, empty query returns empty.
        let empty_snippets =
            SnippetLibrary::load(root.join("SnippetsEmpty").join("snippets.json")).unwrap();
        let empty_settings = WinSettings::default();
        let empty_services = SearchServices {
            settings: &empty_settings,
            snippets: &empty_snippets,
            ..services
        };
        assert!(evaluate_search_with_services(&QueryState::default(), &empty_services).is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clipboard_command_returns_up_to_50_results() {
        let (root, _, engine) = setup_engine_fixture("clip-50");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let settings = WinSettings {
            clipboard_enabled: true,
            ..Default::default()
        };
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let bookmarks = BookmarkLibrary::with_sources(false, Vec::new());
        let scripts = ScriptCatalog::scan(None);

        let mut clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 60).unwrap();
        for idx in 0..55 {
            clipboard
                .record_text_with_source(&format!("clip entry {idx}"), 1_700_000_000 + idx, None)
                .unwrap();
        }

        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en"),
        };

        for prefix in ["cb", "clip"] {
            let rows = evaluate_search_with_services(
                &QueryState {
                    query: prefix.to_string(),
                    ..Default::default()
                },
                &services,
            );
            assert_eq!(rows.len(), 50, "expected 50 clipboard rows for `{prefix}`");
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parsed_file_query_and_filter_hints_support_shorthands() {
        let parsed = ParsedFileQuery::parse("report s:>10mb m:today", None);
        assert!(parsed.is_filtered());
        assert_eq!(parsed.words, "report");
        assert_eq!(parsed.structured, vec!["s:>10mb", "m:today"]);
        assert_eq!(parsed.engine_query(), "s:>10mb m:today report");

        let drive = ParsedFileQuery::parse(r"S:\Work\notes.md", None);
        assert!(drive.structured.is_empty());
        assert_eq!(drive.paths, vec![r"S:\Work\notes.md"]);

        assert!(has_query_filter_hints("s"));
        assert!(has_query_filter_hints("m"));
        assert!(has_query_filter_hints("report s:"));
        assert!(has_query_filter_hints("report m:t"));
        assert!(!has_query_filter_hints("m:today"));
        assert!(!has_query_filter_hints("tr m"));
        assert!(!has_query_filter_hints(r"S:\Work"));
    }

    #[test]
    fn custom_quicklinks_match_encode_override_discover_and_pin_with_apps_on_home() {
        let (root, _, engine) = setup_engine_fixture("custom-ql-home");
        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let mut settings = WinSettings::default();
        settings
            .upsert_custom_quicklink(
                None,
                "Rust Docs",
                "rs",
                "https://docs.rs/releases/latest?q={query}",
                true,
            )
            .unwrap();
        settings
            .upsert_custom_quicklink(
                None,
                "Custom GitHub",
                "gh",
                "https://github.example.com/search?q={query}",
                false,
            )
            .unwrap();
        settings
            .upsert_custom_quicklink(None, "Linear", "lin", "https://linear.app/", true)
            .unwrap();
        settings.pin_app(
            "Visual Studio Code",
            PathBuf::from(r"C:\Apps\Visual Studio Code.lnk"),
        );

        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en"),
        };

        // 1. `<keyword> <query>` substitutes URL-encoded query into `{query}`.
        let rs_rows = evaluate_search_with_services(
            &QueryState {
                query: "rs async traits".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(rs_rows.len(), 1);
        assert_eq!(rs_rows[0].kind, ResultKind::WebQuicklink);
        assert_eq!(
            rs_rows[0].path.as_deref(),
            Some("https://docs.rs/releases/latest?q=async%20traits")
        );

        // 2. Custom keyword takes precedence over built-in `gh`.
        let gh_override = evaluate_search_with_services(
            &QueryState {
                query: "gh lumen".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(
            gh_override[0].path.as_deref(),
            Some("https://github.example.com/search?q=lumen")
        );

        // 3. Static quicklink without `{query}` matches `<keyword>` directly and opens base URL.
        let lin_rows = evaluate_search_with_services(
            &QueryState {
                query: "lin".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert_eq!(lin_rows.len(), 1);
        assert_eq!(lin_rows[0].path.as_deref(), Some("https://linear.app/"));

        // 4. `?` discovery includes custom quicklinks.
        let discovery = evaluate_search_with_services(
            &QueryState {
                query: "?".to_string(),
                ..Default::default()
            },
            &services,
        );
        assert!(discovery.iter().any(|r| r.id == "hint:custom-quicklink:rs"));
        assert!(
            discovery
                .iter()
                .any(|r| r.id == "hint:custom-quicklink:lin")
        );

        // 5. Empty-panel home surfaces pinned custom quicklinks and pinned apps.
        let home = evaluate_search_with_services(&QueryState::default(), &services);
        assert!(home.iter().any(|r| {
            r.id == "custom-quicklink:rs"
                && r.kind == ResultKind::WebQuicklink
                && r.path.as_deref() == Some("https://docs.rs/releases/latest?q=")
        }));
        assert!(home.iter().any(|r| {
            r.id == "custom-quicklink:lin"
                && r.kind == ResultKind::WebQuicklink
                && r.path.as_deref() == Some("https://linear.app/")
        }));
        assert!(!home.iter().any(|r| r.id == "custom-quicklink:gh"));
        assert!(home.iter().any(|r| {
            r.kind == ResultKind::App
                && r.title == "Visual Studio Code"
                && r.path.as_deref() == Some(r"C:\Apps\Visual Studio Code.lnk")
        }));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lane2_qingsong_fusion_evicts_weak_paths_and_preserves_semantic_gate() {
        let root = unique_temp_dir("qingsong-win-fusion");
        let workspace = root.join("workspace");
        let crowded = workspace.join("青松月报");
        fs::create_dir_all(&crowded).unwrap();

        for i in 0..70 {
            fs::write(
                crowded.join(format!("file_{i:02}.txt")),
                format!("archive record {i}"),
            )
            .unwrap();
        }
        fs::write(
            workspace.join("青松月报清单.txt"),
            "本月青松月报清单，含交付明细。",
        )
        .unwrap();
        fs::write(
            workspace.join("会议纪要.md"),
            "# 会议纪要\n\n核对青松月报审校进度。\n",
        )
        .unwrap();

        let db = root.join("index.sqlite");
        scan(
            &db,
            &Scope {
                roots: vec![workspace.clone()],
                documents: true,
                content_roots: Some(vec![workspace.clone()]),
                ..Scope::default()
            },
        )
        .unwrap();
        lumen::index_content(&db, 200).unwrap();

        let engine = EngineHandle::open(&db).unwrap();
        let file_icons = FileIconCache::new();
        let apps = AppCatalog::new(Vec::new());
        let settings = WinSettings::default();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("zh-Hans"),
        };

        // Lane 1 (fast_lane_only = true) fills cap 24 with strong names + weak path filler.
        let mut lane1_rows = evaluate_search_with_options(
            &QueryState {
                query: "青松月报".to_string(),
                ..Default::default()
            },
            &services,
            SearchEvalOptions {
                cached_icons_only: true,
                fast_lane_only: true,
                ..Default::default()
            },
        );
        assert_eq!(lane1_rows.len(), MAX_RESULTS);
        assert!(
            !lane1_rows.iter().any(|r| r.title == "会议纪要.md"),
            "fast lane should not run text search"
        );
        // Simulate a hydrated icon on a Lane 1 row and an Ask AI trailing row to verify preservation.
        if let Some(list_row) = lane1_rows
            .iter_mut()
            .find(|r| r.title == "青松月报清单.txt")
        {
            list_row.icon_data_uri = Some("data:image/png;base64,CACHED".to_string());
        }
        lane1_rows.pop();
        lane1_rows.push(ResultRow {
            id: "ai:nl-suggest".to_string(),
            title: "问 AI：青松月报".to_string(),
            subtitle: "按 Enter 提问".to_string(),
            path: Some("青松月报".to_string()),
            kind: ResultKind::QuickAnswer,
            availability: None,
            category_badge: Some("AI".to_string()),
            icon_data_uri: None,
            symbol: Some("quick_answer".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });

        let name_hits = engine.search("青松月报", Mode::Name, MAX_RESULTS).unwrap();
        let text_hits = engine
            .search_lane_slow("青松月报", Mode::Text, MAX_RESULTS)
            .unwrap();

        let fused = fuse_lane2_lexical_rows(
            lane1_rows,
            name_hits,
            text_hits,
            &["青松月报".to_string()],
            &file_icons,
            true,
            None,
            0,
            MAX_RESULTS,
            SearchSort::Relevance,
        );

        assert_eq!(fused.rows.len(), MAX_RESULTS);
        assert_eq!(fused.rows.last().unwrap().id, "ai:nl-suggest");
        // Strong count counts ONLY strong names + body hits (never weak path filler -> < 5).
        assert!(
            fused.strong_lexical_count < 5,
            "weak path filler must not inflate strong_lexical_count: {}",
            fused.strong_lexical_count
        );
        assert!(!fused.weak_path_keys.is_empty());

        let strong_pos = fused
            .rows
            .iter()
            .position(|r| r.title == "青松月报清单.txt")
            .expect("missing 青松月报清单.txt");
        let body_pos = fused
            .rows
            .iter()
            .position(|r| r.title == "会议纪要.md")
            .expect("body hit 会议纪要.md must evict weak path filler at cap 24");
        let first_weak_pos = fused
            .rows
            .iter()
            .position(|r| {
                r.path
                    .as_deref()
                    .map(normalize_cmp_path)
                    .is_some_and(|k| fused.weak_path_keys.contains(&k))
            })
            .expect("expected trailing weak path filler");

        assert!(strong_pos < body_pos);
        assert!(body_pos < first_weak_pos);
        // Evidence merge + cached icon preservation on dual-matched strong name hit.
        assert!(
            fused.rows[strong_pos]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("青松月报"))
        );
        assert!(fused.rows[strong_pos].has_preview);
        assert_eq!(
            fused.rows[strong_pos].icon_data_uri.as_deref(),
            Some("data:image/png;base64,CACHED")
        );

        // Semantic arrival displaces weak path filler at cap 24 without displacing strong/body/AI rows.
        let mut merged_rows = fused.rows;
        let mut weak_keys = fused.weak_path_keys;
        let mut seen_paths: HashSet<String> = merged_rows
            .iter()
            .filter_map(|r| r.path.as_deref())
            .map(normalize_cmp_path)
            .collect();
        let mut seen_ids: HashSet<String> = merged_rows.iter().map(|r| r.id.clone()).collect();
        let sem_hit = Hit {
            path: workspace.join("年度规划.md").to_string_lossy().into_owned(),
            name: "年度规划.md".to_string(),
            kind: "file".to_string(),
            availability: "local".to_string(),
            matched_by: "semantic_candidate".to_string(),
            snippet: Some("相关月度复盘规划".to_string()),
            document_stamp: None,
            pdf_page: None,
            score: Some(0.82),
            mtime: None,
            size_bytes: None,
        };

        let changed = merge_semantic_hits_into_rows(
            vec![sem_hit],
            &mut merged_rows,
            &mut weak_keys,
            &mut seen_paths,
            &mut seen_ids,
            &["青松月报".to_string()],
            &file_icons,
            true,
            None,
            0,
            MAX_RESULTS,
        );
        assert!(changed);
        assert_eq!(merged_rows.len(), MAX_RESULTS);
        assert_eq!(merged_rows.last().unwrap().id, "ai:nl-suggest");
        let sem_pos = merged_rows
            .iter()
            .position(|r| r.title == "年度规划.md")
            .expect("semantic hit should displace a weak path row");
        let new_weak_pos = merged_rows
            .iter()
            .position(|r| {
                r.path
                    .as_deref()
                    .map(normalize_cmp_path)
                    .is_some_and(|k| weak_keys.contains(&k))
            })
            .expect("remaining weak paths should still trail semantic hit");
        assert!(body_pos < sem_pos && sem_pos < new_weak_pos);

        // When no weak path rows remain at cap 24, semantic hits must NOT displace strong rows.
        weak_keys.clear();
        let extra_sem = Hit {
            path: workspace
                .join("不会覆盖强命中.md")
                .to_string_lossy()
                .into_owned(),
            name: "不会覆盖强命中.md".to_string(),
            kind: "file".to_string(),
            availability: "local".to_string(),
            matched_by: "semantic_candidate".to_string(),
            snippet: Some("extra".to_string()),
            document_stamp: None,
            pdf_page: None,
            score: Some(0.75),
            mtime: None,
            size_bytes: None,
        };
        let changed_when_full = merge_semantic_hits_into_rows(
            vec![extra_sem],
            &mut merged_rows,
            &mut weak_keys,
            &mut seen_paths,
            &mut seen_ids,
            &["青松月报".to_string()],
            &file_icons,
            true,
            None,
            0,
            MAX_RESULTS,
        );
        assert!(!changed_when_full);
        assert!(!merged_rows.iter().any(|r| r.title == "不会覆盖强命中.md"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_lane2_query_requires_two_chars_for_text_lane_aligned_with_macos() {
        let settings = WinSettings::default();
        let plan_for = |query: &str| {
            let state = QueryState {
                query: query.to_string(),
                scope_stack: Vec::new(),
                mode: None,
            };
            plan_lane2_query(&state, &settings, None).expect("expected lane2 plan")
        };

        // 1-char queries must keep name search enabled but skip document text scan.
        assert!(!plan_for("a").allow_text);
        assert!(plan_for("a").allow_name);
        assert!(!plan_for("决").allow_text);
        assert!(!plan_for("kind:doc 决").allow_text);
        assert!(!plan_for("kind:doc").allow_text);
        assert!(!plan_for("kind:folder 决策").allow_text);

        // >= 2-char CJK bigrams and English words must keep full-text search enabled.
        assert!(plan_for("决策").allow_text);
        assert!(plan_for("go").allow_text);
        assert!(plan_for("kind:doc 决策").allow_text);
        assert!(plan_for("决策事").allow_text);
    }

    #[test]
    fn disambiguate_file_subtitles_computes_shortest_unique_parent_and_keeps_full_path() {
        let icons = FileIconCache::new();
        let make_hit = |path: &str, name: &str, pdf_page: Option<u32>| Hit {
            path: path.to_string(),
            name: name.to_string(),
            kind: "file".to_string(),
            availability: "local".to_string(),
            matched_by: "text".to_string(),
            snippet: Some("quarterly revenue summary".to_string()),
            document_stamp: None,
            pdf_page,
            score: None,
            mtime: None,
            size_bytes: None,
        };
        let mut rows = vec![
            hit_to_row_with_options(
                make_hit(
                    r"C:\Users\alice\Projects\Alpha\2026\report.pdf",
                    "report.pdf",
                    Some(4),
                ),
                &[],
                &icons,
                true,
                true,
            ),
            hit_to_row_with_options(
                make_hit(
                    r"C:\Users\alice\Projects\Beta\2026\report.pdf",
                    "report.pdf",
                    Some(9),
                ),
                &[],
                &icons,
                true,
                true,
            ),
            hit_to_row_with_options(
                make_hit(r"C:\Users\alice\Docs\unique.md", "unique.md", None),
                &[],
                &icons,
                true,
                true,
            ),
        ];

        assert_eq!(rows[0].pdf_page, Some(4));
        assert_eq!(rows[1].pdf_page, Some(9));
        assert_eq!(rows[2].pdf_page, None);

        disambiguate_file_subtitles(&mut rows);
        assert_eq!(rows[0].subtitle, r"…\Alpha\2026");
        assert_eq!(rows[1].subtitle, r"…\Beta\2026");
        // Unique filenames keep full parent display untouched and full path stays in `path`.
        assert_eq!(rows[2].subtitle, r"C:\Users\alice\Docs");
        assert_eq!(
            rows[0].path.as_deref(),
            Some(r"C:\Users\alice\Projects\Alpha\2026\report.pdf")
        );
    }

    #[test]
    fn diagnose_search_state_separates_error_indexing_restricted_and_normal_empty() {
        let ready = IndexStatusView {
            ready: true,
            indexing: false,
            total_items: 500,
            ..IndexStatusView::default()
        };
        // Normal empty query or normal zero-match on healthy catalog -> None.
        assert!(diagnose_search_state("", None, &ready, false, true).is_none());
        assert!(diagnose_search_state("nonexistent", None, &ready, false, true).is_none());

        // Engine error takes precedence even when partial non-file rows exist (`has_file_hits=false` or `true`).
        let err_diag = diagnose_search_state("report", Some("SQLITE_CORRUPT"), &ready, true, true)
            .expect("engine error must surface diagnostic");
        assert_eq!(err_diag.kind, SearchDiagnosticKind::EngineError);
        assert_eq!(err_diag.action_tab.as_deref(), Some("about"));

        // Initial indexing with 0 items -> Indexing diagnostic.
        let indexing = IndexStatusView {
            ready: false,
            indexing: true,
            total_items: 0,
            ..IndexStatusView::default()
        };
        let idx_diag = diagnose_search_state("report", None, &indexing, false, false)
            .expect("indexing empty catalog must surface Indexing diagnostic");
        assert_eq!(idx_diag.kind, SearchDiagnosticKind::Indexing);
        assert_eq!(idx_diag.action_tab.as_deref(), Some("index"));

        // Unreadable/permission gaps with no file hits -> ScopeRestricted diagnostic.
        let restricted = IndexStatusView {
            ready: true,
            indexing: false,
            total_items: 120,
            entries_unreadable: 14,
            ..IndexStatusView::default()
        };
        let res_diag = diagnose_search_state("secret", None, &restricted, false, true)
            .expect("unreadable gaps with 0 file hits must surface ScopeRestricted");
        assert_eq!(res_diag.kind, SearchDiagnosticKind::ScopeRestricted);
        assert!(res_diag.detail.contains("14"));
        // When file hits ARE present and no engine error occurred -> no noisy warning.
        assert!(diagnose_search_state("secret", None, &restricted, true, true).is_none());
    }

    #[test]
    fn highlight_ranges_map_pinyin_and_preserve_literal_priority_and_utf16_offsets() {
        // Initials "ht" -> "合同" at UTF-16 range (0, 2).
        assert_eq!(
            compute_highlight_ranges("合同.pdf", &["ht".into()]),
            vec![(0, 2)]
        );
        // Leading non-BMP emoji occupies 2 UTF-16 code units, so "合同" is at (2, 4).
        assert_eq!(
            compute_highlight_ranges("📄合同.pdf", &["ht".into()]),
            vec![(2, 4)]
        );
        // Full pinyin prefix "hetong" -> "合同".
        assert_eq!(
            compute_highlight_ranges("📄合同纪要.docx", &["hetong".into()]),
            vec![(2, 4)]
        );
        // Polyphonic initials "cq" -> "重庆" at (0, 2).
        assert_eq!(
            compute_highlight_ranges("重庆银行.pdf", &["cq".into()]),
            vec![(0, 2)]
        );
        // Literal match always takes priority over pinyin fallback.
        assert_eq!(
            compute_highlight_ranges("ht合同.pdf", &["ht".into()]),
            vec![(0, 2)]
        );
    }

    #[test]
    fn web_fallback_eligibility_guards_reject_filters_paths_and_oversize_queries() {
        assert!(is_eligible_web_fallback_query("rust tokio select"));
        assert!(is_eligible_web_fallback_query("c++ & rust+async"));
        assert!(is_eligible_web_fallback_query("异步运行时"));
        assert!(is_eligible_web_fallback_query(&"a".repeat(2048)));

        // Empty, control characters, command discovery, and oversize payloads.
        assert!(!is_eligible_web_fallback_query(""));
        assert!(!is_eligible_web_fallback_query("   \t "));
        assert!(!is_eligible_web_fallback_query("?"));
        assert!(!is_eligible_web_fallback_query("？"));
        assert!(!is_eligible_web_fallback_query("line1\nline2"));
        assert!(!is_eligible_web_fallback_query("line1\rline2"));
        assert!(!is_eligible_web_fallback_query("null\0byte"));
        assert!(!is_eligible_web_fallback_query(&"a".repeat(2049)));

        // Filesystem paths.
        assert!(!is_eligible_web_fallback_query("/usr/local/bin"));
        assert!(!is_eligible_web_fallback_query("~/Documents"));
        assert!(!is_eligible_web_fallback_query("~"));
        assert!(!is_eligible_web_fallback_query(r"\\server\share"));
        assert!(!is_eligible_web_fallback_query(r"\Windows\System32"));
        assert!(!is_eligible_web_fallback_query(r"C:\Users\alice"));
        assert!(!is_eligible_web_fallback_query("D:/Projects/Lumen"));

        // Structured file filters.
        assert!(!is_eligible_web_fallback_query("ext:pdf quarterly"));
        assert!(!is_eligible_web_fallback_query("kind:folder notes"));
        assert!(!is_eligible_web_fallback_query("s:>10mb archive"));
        assert!(!is_eligible_web_fallback_query("m:7d report"));
    }

    #[test]
    fn web_fallback_synthesizes_encoded_google_row_only_on_eligible_zero_match_without_diagnostic()
    {
        let root =
            std::env::temp_dir().join(format!("lumen-win-web-fallback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db = root.join("index.db");
        let engine = EngineHandle::open(&db).unwrap();
        let sample = root.join("alpha-report.txt");
        fs::write(&sample, b"alpha report body").unwrap();
        engine.index_directory(&root, false).unwrap();

        let apps = AppCatalog::new(vec![]);
        let file_icons = FileIconCache::new();
        let settings = WinSettings::default();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        let en_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en-US"),
        };

        // 1. Bare query with zero local matches emits selectable Google fallback row with strict encoding.
        let (rows, diag) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "rust tokio+select&foo=bar".to_string(),
                ..Default::default()
            },
            &en_services,
            SearchEvalOptions::default(),
        );
        assert!(diag.is_none());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, ResultKind::WebQuicklink);
        assert_eq!(rows[0].id, "web-fallback:google");
        assert_eq!(rows[0].symbol.as_deref(), Some("globe"));
        assert_eq!(rows[0].category_badge.as_deref(), Some("Web"));
        assert!(!rows[0].has_preview);
        assert!(frecency_key_for_row(&rows[0]).is_none());
        let expected_url = "https://www.google.com/search?q=rust%20tokio%2Bselect%26foo%3Dbar";
        assert_eq!(rows[0].path.as_deref(), Some(expected_url));
        assert!(crate::actions::validate_http_url(expected_url).is_ok());

        // 2. Chinese locale uses localized label and badge.
        let zh_services = SearchServices {
            resolved_locale: Some("zh-Hans"),
            ..en_services
        };
        let (zh_rows, zh_diag) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "rust tokio select".to_string(),
                ..Default::default()
            },
            &zh_services,
            SearchEvalOptions::default(),
        );
        assert!(zh_diag.is_none());
        assert_eq!(zh_rows.len(), 1);
        assert_eq!(zh_rows[0].category_badge.as_deref(), Some("网页"));
        assert!(zh_rows[0].title.starts_with("Google 搜索:"));

        // 3. Query with local match keeps existing ranking and emits zero fallback rows.
        let (matched_rows, matched_diag) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "alpha-report".to_string(),
                ..Default::default()
            },
            &en_services,
            SearchEvalOptions::default(),
        );
        assert!(matched_diag.is_none());
        assert!(!matched_rows.is_empty());
        assert!(!matched_rows.iter().any(is_web_fallback_row));

        // 4. Structured filters, filesystem paths, directory scopes, and image search emit zero fallback rows.
        for suppressed in [
            "ext:pdf nonexistent",
            "kind:folder nonexistent",
            "s:>10mb nonexistent",
            "m:7d nonexistent",
            r"C:\nonexistent\path",
            "/nonexistent/path",
            "~/nonexistent",
        ] {
            let (sup_rows, _) = evaluate_search_with_diagnostics(
                &QueryState {
                    query: suppressed.to_string(),
                    ..Default::default()
                },
                &en_services,
                SearchEvalOptions::default(),
            );
            assert!(
                !sup_rows.iter().any(is_web_fallback_row),
                "fallback must be suppressed for `{suppressed}`"
            );
        }

        let (scoped_rows, _) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "rust tokio select".to_string(),
                scope_stack: vec![crate::protocol::ScopeBreadcrumb {
                    path: root.to_string_lossy().into_owned(),
                    name: "root".to_string(),
                }],
                ..Default::default()
            },
            &en_services,
            SearchEvalOptions::default(),
        );
        assert!(!scoped_rows.iter().any(is_web_fallback_row));

        let (img_rows, _) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "img rust tokio".to_string(),
                ..Default::default()
            },
            &en_services,
            SearchEvalOptions::default(),
        );
        assert!(!img_rows.iter().any(is_web_fallback_row));

        // 5. Natural-language AI question keeps QuickAnswer row and emits zero fallback rows.
        let (nl_rows, _) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "how does tokio select work?".to_string(),
                ..Default::default()
            },
            &en_services,
            SearchEvalOptions::default(),
        );
        assert_eq!(nl_rows.len(), 1);
        assert_eq!(nl_rows[0].kind, ResultKind::QuickAnswer);

        // 6. Active search diagnostic on truly empty/unindexed catalog (`total_items == 0`) suppresses fallback web rows.
        let empty_db = root.join("empty-index.db");
        let empty_engine = EngineHandle::open(&empty_db).unwrap();
        let empty_services = SearchServices {
            engine: &empty_engine,
            ..en_services
        };
        let (diag_rows, active_diag) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "rust tokio select".to_string(),
                ..Default::default()
            },
            &empty_services,
            SearchEvalOptions::default(),
        );
        assert_eq!(
            active_diag.as_ref().map(|d| &d.kind),
            Some(&SearchDiagnosticKind::ScopeRestricted)
        );
        assert!(diag_rows.is_empty());

        // 6b. Populated catalog (`total_items > 0`) with routine protected NTFS unreadable entries
        // (`entries_unreadable > 0`) preserves PR #130 web search fallback while keeping the
        // non-destructive ScopeRestricted diagnostic for footer display (#158).
        let partial_db = root.join("partial-index.db");
        {
            let seed_engine = EngineHandle::open(&partial_db).unwrap();
            seed_engine.index_directory(&root, false).unwrap();
        }
        {
            let conn = rusqlite::Connection::open(&partial_db).unwrap();
            let scan_raw: String = conn
                .query_row("SELECT value FROM info WHERE key='scan'", [], |r| r.get(0))
                .unwrap();
            let mut scan_json: serde_json::Value = serde_json::from_str(&scan_raw).unwrap();
            scan_json["entries_unreadable"] = serde_json::json!(14);
            conn.execute(
                "UPDATE info SET value=?1 WHERE key='scan'",
                [serde_json::to_string(&scan_json).unwrap()],
            )
            .unwrap();
        }
        let partial_engine = EngineHandle::open(&partial_db).unwrap();
        let partial_status = partial_engine.cached_status();
        assert!(partial_status.total_items > 0);
        assert_eq!(partial_status.entries_unreadable, 14);
        let partial_services = SearchServices {
            engine: &partial_engine,
            ..en_services
        };
        let (partial_rows, partial_diag) = evaluate_search_with_diagnostics(
            &QueryState {
                query: "rust tokio select".to_string(),
                ..Default::default()
            },
            &partial_services,
            SearchEvalOptions::default(),
        );
        assert_eq!(
            partial_diag.as_ref().map(|d| &d.kind),
            Some(&SearchDiagnosticKind::ScopeRestricted)
        );
        assert_eq!(partial_rows.len(), 1);
        assert!(is_web_fallback_row(&partial_rows[0]));
        assert_eq!(partial_rows[0].id, "web-fallback:google");

        // 7. Lane 2 lexical fusion drops fallback row when real hits arrive, and keeps it when still empty.
        let fallback_row = rows[0].clone();
        let fused_empty = fuse_lane2_lexical_rows(
            vec![fallback_row.clone()],
            vec![],
            vec![],
            &[],
            &file_icons,
            false,
            None,
            0,
            MAX_RESULTS,
            SearchSort::Relevance,
        );
        assert_eq!(fused_empty.rows.len(), 1);
        assert!(is_web_fallback_row(&fused_empty.rows[0]));

        let real_hit = Hit {
            path: sample.to_string_lossy().into_owned(),
            name: "alpha-report.txt".to_string(),
            kind: "file".to_string(),
            matched_by: "text".to_string(),
            score: Some(1.0),
            snippet: Some("alpha report body".to_string()),
            pdf_page: None,
            availability: "local".to_string(),
            document_stamp: None,
            mtime: None,
            size_bytes: None,
        };
        let fused_with_hit = fuse_lane2_lexical_rows(
            vec![fallback_row],
            vec![],
            vec![real_hit],
            &["alpha".to_string()],
            &file_icons,
            false,
            None,
            0,
            MAX_RESULTS,
            SearchSort::Relevance,
        );
        assert_eq!(fused_with_hit.rows.len(), 1);
        assert_eq!(fused_with_hit.rows[0].kind, ResultKind::File);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn raw_image_command_detection_and_row_decoration() {
        for q in [
            "img",
            "img ",
            "IMG ",
            "图",
            "图 ",
            "img:鹿",
            "图：鹿鸣",
            "img 鹿",
        ] {
            assert!(
                is_raw_image_command(q, false, None),
                "expected `{q}` to trigger image command prewarm"
            );
        }
        for q in ["", "image-notes", "imgur", "@photos img 鹿", "budget"] {
            assert!(
                !is_raw_image_command(q, false, None),
                "did not expect `{q}` to trigger image command prewarm"
            );
        }
        assert!(!is_raw_image_command("img 鹿", true, None));
        assert!(!is_raw_image_command("img 鹿", false, Some("clipboard")));

        let file_icons = FileIconCache::new();
        let hit = Hit {
            path: "C:\\Photos\\deer.jpg".to_string(),
            name: "deer.jpg".to_string(),
            kind: "file".to_string(),
            matched_by: "image_embedding".to_string(),
            score: Some(0.91),
            snippet: None,
            pdf_page: None,
            availability: "local".to_string(),
            document_stamp: None,
            mtime: None,
            size_bytes: None,
        };
        let mut row = hit_to_row_with_options(hit, &[], &file_icons, true, true);
        assert!(!row.has_preview);
        decorate_image_hit_row(&mut row, true);
        assert!(row.has_preview);
        assert_eq!(row.category_badge.as_deref(), Some("图片"));
        assert_eq!(row.symbol.as_deref(), Some("image"));

        // Cloud placeholder image rows must keep `has_preview == false` so passive navigation never triggers cloud recall.
        let placeholder_hit = Hit {
            path: "C:\\OneDrive\\Photos\\cloud-deer.jpg".to_string(),
            name: "cloud-deer.jpg".to_string(),
            kind: "file".to_string(),
            matched_by: "image_embedding".to_string(),
            score: Some(0.88),
            snippet: None,
            pdf_page: None,
            availability: "placeholder".to_string(),
            document_stamp: None,
            mtime: None,
            size_bytes: None,
        };
        let mut placeholder_row =
            hit_to_row_with_options(placeholder_hit, &[], &file_icons, false, true);
        decorate_image_hit_row(&mut placeholder_row, false);
        assert!(!placeholder_row.has_preview);
        assert_eq!(placeholder_row.availability.as_deref(), Some("placeholder"));
        assert_eq!(placeholder_row.category_badge.as_deref(), Some("IMG"));
        assert_eq!(placeholder_row.symbol.as_deref(), Some("image"));
    }

    #[test]
    fn image_search_limit_tiers_and_has_more_computation() {
        assert_eq!(MAX_RESULTS, 24, "ordinary lexical MAX_RESULTS must stay 24");
        assert_eq!(IMAGE_SEARCH_LIMITS, &[48, 96, 160, 240]);
        assert_eq!(INITIAL_IMAGE_SEARCH_LIMIT, 48);

        assert_eq!(next_image_search_limit(0), Some(48));
        assert_eq!(next_image_search_limit(24), Some(48));
        assert_eq!(next_image_search_limit(48), Some(96));
        assert_eq!(next_image_search_limit(96), Some(160));
        assert_eq!(next_image_search_limit(160), Some(240));
        assert_eq!(next_image_search_limit(240), None);
        assert_eq!(next_image_search_limit(500), None);

        assert!(!has_more_image_results(0, 48));
        assert!(!has_more_image_results(47, 48));
        assert!(has_more_image_results(48, 48));
        assert!(has_more_image_results(96, 96));
        assert!(has_more_image_results(159, 96));
        assert!(!has_more_image_results(159, 160));
        assert!(has_more_image_results(160, 160));
        assert!(!has_more_image_results(239, 240));
        assert!(
            !has_more_image_results(240, 240),
            "terminal 240 tier must report has_more_images = false"
        );
    }

    #[test]
    fn command_palette_five_categories_live_examples_and_browser_tab_prefix_and_blending() {
        use crate::browser_tabs::{BrowserTabCache, PlatformBrowserTab};
        use lumen_domain::browser_tabs::BrowserTab;

        let (root, docs, engine) = setup_engine_fixture("rc2-palette-tabs");
        fs::write(docs.join("github_notes.md"), "github release checklist").unwrap();
        engine.index_directory(&root, false).unwrap();

        let apps = sample_apps();
        let file_icons = FileIconCache::new();
        let mut settings = WinSettings::default();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("Snippets").join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("clipboard.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(false);
        let scripts = ScriptCatalog::default();

        // 1. `?` groups CommandHint rows into 5 localized categories with live examples & prefill paths.
        let zh_services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("zh-CN"),
        };
        let palette_rows = evaluate_search_with_services(
            &QueryState {
                query: "?".to_string(),
                ..Default::default()
            },
            &zh_services,
        );
        assert!(
            palette_rows
                .iter()
                .all(|r| r.kind == ResultKind::CommandHint)
        );
        let headers: Vec<&str> = palette_rows
            .iter()
            .filter_map(|r| r.command_section_header())
            .collect();
        assert_eq!(
            headers,
            vec![
                "搜索与预览",
                "窗口平铺（win）",
                "剪贴板与文本片段",
                "本地 AI 与联网（ai / qa / img / tr）",
                "浏览器标签页、脚本与快捷链接",
            ]
        );
        for required_prefill in ["win 21", "win swap", "tab ", "img "] {
            assert!(
                palette_rows
                    .iter()
                    .any(|r| r.path.as_deref() == Some(required_prefill)),
                "`?` palette missing prefill `{required_prefill}`: {palette_rows:?}"
            );
        }

        // 2. `tab` / `标签页` dedicated prefix + private-filtered `BrowserTabCache`.
        let make_ptab = |hwnd: isize,
                         browser: &str,
                         win: u32,
                         idx: u32,
                         title: &str,
                         url: &str,
                         active: bool| PlatformBrowserTab {
            tab: BrowserTab {
                browser: browser.to_string(),
                window_index: win,
                tab_index: idx,
                title: title.to_string(),
                url: url.to_string(),
                active,
            },
            hwnd,
        };
        let tab_cache = BrowserTabCache::new();
        let now_ms = 1_000;
        tab_cache.store_snapshot(
            vec![
                make_ptab(
                    10,
                    "Microsoft Edge",
                    1,
                    0,
                    "Lumen PR #167 · GitHub",
                    "https://github.com/unicorn/lumen/pull/167",
                    true,
                ),
                make_ptab(
                    11,
                    "Google Chrome",
                    2,
                    0,
                    "GitHub Actions Run",
                    "https://github.com/unicorn/lumen/actions",
                    false,
                ),
                make_ptab(
                    12,
                    "Firefox",
                    3,
                    0,
                    "GitHub Security Advisory",
                    "https://github.com/advisories",
                    false,
                ),
                // Incognito window title must be strictly filtered out by BrowserTabCache::store_snapshot!
                make_ptab(
                    13,
                    "Google Chrome",
                    4,
                    0,
                    "GitHub Secret - Incognito",
                    "https://github.com/secret",
                    false,
                ),
            ],
            now_ms,
        );
        let all_cached = tab_cache
            .try_search_cached("", 10, false, now_ms)
            .expect("fresh snapshot");
        assert_eq!(all_cached.len(), 3);

        let tab_rows = match_browser_tab_command(
            "tab github",
            Some(&tab_cache),
            false,
            now_ms,
            "zh-Hans",
            true,
        )
        .expect("tab query");
        assert_eq!(tab_rows.len(), 3);
        assert!(tab_rows.iter().all(|r| r.kind == ResultKind::BrowserTab));
        assert_eq!(tab_rows[0].title, "Lumen PR #167 · GitHub");

        let empty_tab_rows = match_browser_tab_command(
            "标签页 nonexistent_xyz",
            Some(&tab_cache),
            false,
            now_ms,
            "zh-Hans",
            true,
        )
        .expect("empty tab query");
        assert_eq!(empty_tab_rows.len(), 1);
        assert_eq!(empty_tab_rows[0].id, "tab:empty");

        // 3. Main-search low-weight blending caps at 2 hits, stays below local files, and respects toggle.
        let base_rows = evaluate_search_with_services(
            &QueryState {
                query: "github".to_string(),
                ..Default::default()
            },
            &zh_services,
        );
        assert!(
            base_rows
                .iter()
                .any(|r| r.kind == ResultKind::File && r.title == "github_notes.md")
        );

        let blended_scored = blend_browser_tab_matches("github", &tab_cache, now_ms, true);
        assert_eq!(
            blended_scored.len(),
            2,
            "blended browser tabs must cap at 2 hits"
        );
        assert!(
            blended_scored.iter().all(|(_, s)| *s <= 66),
            "blended tab score must stay strictly below strong local file/app hits"
        );

        let ranked_for_merge = tab_cache
            .try_search_cached(
                "github",
                lumen_domain::browser_tabs::MAIN_SEARCH_MAX_TAB_HITS,
                true,
                now_ms,
            )
            .unwrap();
        let mut merged = base_rows.clone();
        let mut weak_keys = HashSet::new();
        assert!(merge_blended_tabs_into_rows(
            ranked_for_merge,
            &mut merged,
            &mut weak_keys,
            &["github".to_string()],
            true,
            MAX_RESULTS,
        ));
        let first_file_pos = merged
            .iter()
            .position(|r| r.kind == ResultKind::File && r.title == "github_notes.md")
            .expect("local file present");
        let first_tab_pos = merged
            .iter()
            .position(|r| r.kind == ResultKind::BrowserTab)
            .expect("blended tab present");
        assert!(
            first_file_pos < first_tab_pos,
            "blended browser tabs must never drown out matching local files: {merged:?}"
        );

        settings.browser_tabs_blend_enabled = false;
        let plan_off = plan_lane2_query(
            &QueryState {
                query: "github".to_string(),
                ..Default::default()
            },
            &settings,
            None,
        )
        .expect("lane2 plan");
        assert!(!plan_off.allow_tab_blend);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parsed_file_query_sort_tokens_last_wins_and_filter_hints() {
        let q1 = ParsedFileQuery::parse("report sort:time", None);
        assert_eq!(q1.words, "report");
        assert_eq!(q1.sort, SearchSort::TimeDesc);
        assert!(q1.is_filtered());
        assert_eq!(q1.engine_query(), "time:desc report");

        // Last-wins across multiple sort tokens and full-width colon.
        let q2 = ParsedFileQuery::parse("report sort:time sort：size-asc", None);
        assert_eq!(q2.words, "report");
        assert_eq!(q2.sort, SearchSort::SizeAsc);
        assert!(q2.is_filtered());
        assert_eq!(q2.engine_query(), "size:asc report");

        // Explicit sort:relevance overrides earlier sort token back to Relevance.
        let q3 = ParsedFileQuery::parse("report sort:size sort:relevance", None);
        assert_eq!(q3.words, "report");
        assert_eq!(q3.sort, SearchSort::Relevance);
        assert!(!q3.is_filtered());
        assert_eq!(q3.engine_query(), "report");

        // Scheme A reused filter prefixes compose cleanly with structured filters.
        let q_combo_1 = ParsedFileQuery::parse("m:7d s:desc", None);
        assert!(q_combo_1.words.is_empty());
        assert_eq!(q_combo_1.structured, vec!["m:7d"]);
        assert_eq!(q_combo_1.sort, SearchSort::SizeDesc);
        assert!(q_combo_1.is_filtered());
        assert_eq!(q_combo_1.engine_query(), "m:7d size:desc");

        let q_combo_2 = ParsedFileQuery::parse("s:>10mb time:desc", None);
        assert!(q_combo_2.words.is_empty());
        assert_eq!(q_combo_2.structured, vec!["s:>10mb"]);
        assert_eq!(q_combo_2.sort, SearchSort::TimeDesc);
        assert!(q_combo_2.is_filtered());
        assert_eq!(q_combo_2.engine_query(), "s:>10mb time:desc");

        let q_time_filter = ParsedFileQuery::parse("time:today", None);
        assert!(q_time_filter.words.is_empty());
        assert_eq!(q_time_filter.structured, vec!["time:today"]);
        assert_eq!(q_time_filter.sort, SearchSort::Relevance);
        assert!(q_time_filter.is_filtered());
        assert_eq!(q_time_filter.engine_query(), "time:today");

        let q_time_date = ParsedFileQuery::parse("report time:2026-01-01", None);
        assert_eq!(q_time_date.words, "report");
        assert_eq!(q_time_date.structured, vec!["time:2026-01-01"]);
        assert_eq!(q_time_date.sort, SearchSort::Relevance);
        assert!(q_time_date.is_filtered());

        // UI sort fallback applies when inline sort is absent, but inline explicit sort wins.
        let q_plain = ParsedFileQuery::parse("report", None);
        assert_eq!(
            q_plain.effective_sort(SearchSort::SizeDesc),
            SearchSort::SizeDesc
        );
        assert_eq!(
            q_plain.engine_query_with_sort(SearchSort::SizeDesc),
            "size:desc report"
        );
        assert_eq!(
            q1.effective_sort(SearchSort::SizeDesc),
            SearchSort::TimeDesc
        );

        // Bare sort token produces non-empty engine query without words.
        let q_bare = ParsedFileQuery::parse("s:desc", None);
        assert!(q_bare.words.is_empty());
        assert_eq!(q_bare.sort, SearchSort::SizeDesc);
        assert!(q_bare.is_filtered());
        assert_eq!(q_bare.engine_query(), "size:desc");

        // Strip inline sort tokens strips ONLY sort tokens and preserves filter tokens & quoted literals.
        assert_eq!(
            strip_inline_sort_tokens("report sort:time ext:pdf"),
            ("report ext:pdf".to_string(), true)
        );
        assert_eq!(
            strip_inline_sort_tokens("m:7d s:desc"),
            ("m:7d".to_string(), true)
        );
        assert_eq!(
            strip_inline_sort_tokens("s:>10mb time:desc"),
            ("s:>10mb".to_string(), true)
        );
        assert_eq!(
            strip_inline_sort_tokens("time:today report"),
            ("time:today report".to_string(), false)
        );
        assert_eq!(
            strip_inline_sort_tokens("\"sort:time\" report"),
            ("\"sort:time\" report".to_string(), false)
        );

        // Filter hints for HWND height expansion (Scheme A + quiet `sort:` colon fallback).
        for raw in [
            "ti",
            "tim",
            "time",
            "time:",
            "time：",
            "time:d",
            "time:a",
            "time:t",
            "m:d",
            "m:a",
            "s:d",
            "s:a",
            "size:d",
            "size:a",
            "report s:d",
            "report time:d",
            "sort:",
            "sort：",
            "report sort:t",
            "sort:s",
            "sort:time",
        ] {
            assert!(
                has_query_filter_hints(raw),
                "expected filter hints for `{raw}`"
            );
        }
        for raw in [
            "so",
            "sor",
            "sort",
            "report sort",
            "size:desc",
            "size:asc",
            "s:desc",
            "time:desc",
            "time:asc",
            "m:desc",
            "time:today",
            "sort:time-asc",
            "sort:size-asc",
            "cb sort:",
            "img sort:",
        ] {
            assert!(
                !has_query_filter_hints(raw),
                "did not expect filter hints for `{raw}`"
            );
        }
    }

    #[test]
    fn fuse_lane2_lexical_rows_explicit_sort_skips_frecency_and_enforces_nulls_last() {
        let root = unique_temp_dir("lumen-win-sort-lane2");
        let mut frecency = FrecencyStore::load(root.join("frecency.json"));
        let now_ms = 1_760_000_000_000u64;
        let file_icons = FileIconCache::new();

        let mk_hit = |path: &str,
                      name: &str,
                      kind: &str,
                      matched_by: &str,
                      mtime: Option<i64>,
                      size_bytes: Option<u64>,
                      snippet: Option<&str>| Hit {
            path: path.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            availability: "local".to_string(),
            matched_by: matched_by.to_string(),
            snippet: snippet.map(str::to_string),
            document_stamp: None,
            pdf_page: snippet.map(|_| 2),
            score: Some(1.0),
            mtime,
            size_bytes,
        };

        // Boost oldest/smallest file heavily in frecency; explicit sort MUST ignore frecency!
        for _ in 0..8 {
            frecency.record_activation("file:c:\\docs\\old_small.txt", now_ms);
        }

        let name_hits = vec![
            mk_hit(
                r"C:\Docs\old_small.txt",
                "old_small.txt",
                "file",
                "name",
                Some(100),
                Some(50),
                None,
            ),
            mk_hit(
                r"C:\Docs\folder_dir",
                "folder_dir",
                "directory",
                "name",
                Some(900),
                None,
                None,
            ),
            mk_hit(
                r"C:\Docs\no_meta.txt",
                "no_meta.txt",
                "file",
                "name",
                None,
                None,
                None,
            ),
            mk_hit(
                r"C:\Docs\sub\weak_newest.txt",
                "weak_newest.txt",
                "file",
                "path",
                Some(9999),
                Some(9999),
                None,
            ),
        ];
        let text_hits = vec![
            mk_hit(
                r"C:\Docs\mid_large.txt",
                "mid_large.txt",
                "file",
                "text",
                Some(500),
                Some(5000),
                Some("body hit"),
            ),
            // Dual-matched file enriches snippet + pdf_page without duplicating.
            mk_hit(
                r"C:\Docs\old_small.txt",
                "old_small.txt",
                "file",
                "text",
                Some(100),
                Some(50),
                Some("small body"),
            ),
        ];

        // TimeDesc: direct hits sorted by mtime DESC (folder_dir 900 -> mid_large 500 -> old_small 100 -> no_meta None),
        // weak path trailing after direct bucket.
        let fused_time = fuse_lane2_lexical_rows(
            Vec::new(),
            name_hits.clone(),
            text_hits.clone(),
            &["docs".to_string()],
            &file_icons,
            false,
            Some(&frecency),
            now_ms,
            MAX_RESULTS,
            SearchSort::TimeDesc,
        );
        let time_titles: Vec<&str> = fused_time.rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            time_titles,
            vec![
                "folder_dir",
                "mid_large.txt",
                "old_small.txt",
                "no_meta.txt",
                "weak_newest.txt"
            ]
        );
        let old_row = fused_time
            .rows
            .iter()
            .find(|r| r.title == "old_small.txt")
            .unwrap();
        assert_eq!(old_row.snippet.as_deref(), Some("small body"));
        assert_eq!(old_row.pdf_page, Some(2));
        assert_eq!(old_row.mtime, Some(100));
        assert_eq!(old_row.size_bytes, Some(50));

        // SizeDesc: direct files sorted by size DESC (mid_large 5000 -> old_small 50),
        // then directories & None sizes LAST (NULLS LAST), then weak path trailing.
        let fused_size = fuse_lane2_lexical_rows(
            Vec::new(),
            name_hits,
            text_hits,
            &["docs".to_string()],
            &file_icons,
            false,
            Some(&frecency),
            now_ms,
            MAX_RESULTS,
            SearchSort::SizeDesc,
        );
        let size_titles: Vec<&str> = fused_size.rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(size_titles[0], "mid_large.txt");
        assert_eq!(size_titles[1], "old_small.txt");
        assert_eq!(size_titles.last().copied(), Some("weak_newest.txt"));
        assert!(size_titles[2..4].contains(&"folder_dir"));
        assert!(size_titles[2..4].contains(&"no_meta.txt"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_file_sort_runs_bare_query_suppresses_non_files_and_populates_row_metadata() {
        let root = unique_temp_dir("lumen-win-sort-e2e");
        let docs = root.join("Docs");
        fs::create_dir_all(&docs).unwrap();
        let big = docs.join("alpha-huge.txt");
        let small = docs.join("alpha-tiny.txt");
        fs::write(&big, "x".repeat(8192)).unwrap();
        fs::write(&small, "x".repeat(32)).unwrap();
        let db = root.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            ..Scope::default()
        };
        scan(&db, &scope).unwrap();
        let engine = EngineHandle::open(&db).unwrap();

        let apps = sample_apps();
        let settings = WinSettings {
            gemma_semantic_enabled: true,
            browser_tabs_blend_enabled: true,
            ..WinSettings::default()
        };
        let file_icons = FileIconCache::new();
        let rates = CurrencyRateSnapshot::fallback();
        let snippets = SnippetLibrary::load(root.join("snippets.json")).unwrap();
        let clipboard = ClipboardHistoryStore::load(root.join("cb.json"), 50).unwrap();
        let bookmarks = BookmarkLibrary::new(true);
        let scripts = ScriptCatalog::default();
        let services = SearchServices {
            engine: &engine,
            apps: &apps,
            file_icons: &file_icons,
            settings: &settings,
            currency_rates: &rates,
            snippets: &snippets,
            clipboard: &clipboard,
            bookmarks: &bookmarks,
            scripts: &scripts,
            captured_context: None,
            resolved_locale: Some("en"),
        };

        // 1. Bare `sort:size` returns indexed files ordered largest-first with size_bytes & mtime populated.
        let bare_rows = evaluate_search_with_options(
            &QueryState {
                query: "sort:size".to_string(),
                ..Default::default()
            },
            &services,
            SearchEvalOptions::default(),
        );
        assert!(!bare_rows.is_empty());
        assert!(bare_rows.iter().all(|r| r.kind == ResultKind::File));
        let huge_idx = bare_rows
            .iter()
            .position(|r| r.title == "alpha-huge.txt")
            .unwrap();
        let tiny_idx = bare_rows
            .iter()
            .position(|r| r.title == "alpha-tiny.txt")
            .unwrap();
        assert!(
            huge_idx < tiny_idx,
            "SizeDesc must rank 8KB file before 32B file"
        );
        assert_eq!(bare_rows[huge_idx].size_bytes, Some(8192));
        assert!(bare_rows[huge_idx].mtime.is_some());

        // 2. Bare empty query with UI `file_sort: SizeAsc` also executes global file search (smallest first).
        let ui_asc_rows = evaluate_search_with_options(
            &QueryState::default(),
            &services,
            SearchEvalOptions {
                file_sort: SearchSort::SizeAsc,
                ..Default::default()
            },
        );
        let tiny_asc = ui_asc_rows
            .iter()
            .position(|r| r.title == "alpha-tiny.txt")
            .unwrap();
        let huge_asc = ui_asc_rows
            .iter()
            .position(|r| r.title == "alpha-huge.txt")
            .unwrap();
        assert!(
            tiny_asc < huge_asc,
            "SizeAsc must rank 32B file before 8KB file"
        );

        // 3. Explicit sort suppresses calc, apps, AI suggest, and web fallback.
        let calc_suppressed = evaluate_search_with_options(
            &QueryState {
                query: "2+2".to_string(),
                ..Default::default()
            },
            &services,
            SearchEvalOptions {
                file_sort: SearchSort::TimeDesc,
                ..Default::default()
            },
        );
        assert!(calc_suppressed.iter().all(|r| r.kind == ResultKind::File));

        // 4. Lane 2 plan skips Mode::Text for bare `sort:size` and disables semantic & tab blend.
        let bare_plan = plan_lane2_query_with_sort(
            &QueryState {
                query: "sort:size".to_string(),
                ..Default::default()
            },
            SearchSort::Relevance,
            &settings,
            None,
        )
        .expect("bare sort:size produces Lane 2 plan");
        assert_eq!(bare_plan.engine_query, "size:desc");
        assert_eq!(bare_plan.effective_sort, SearchSort::SizeDesc);
        assert!(bare_plan.allow_name);
        assert!(!bare_plan.allow_text);
        assert!(!bare_plan.allow_semantic);
        assert!(!bare_plan.allow_tab_blend);

        let _ = fs::remove_dir_all(&root);
    }
}
