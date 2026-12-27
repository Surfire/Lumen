//! Cross-platform browser tab scoring, private-window filtering, main-search
//! blending caps, and Markdown link formatting (`#167`).

use serde::{Deserialize, Serialize};

/// Maximum number of open browser tabs blended into main search results.
pub const MAIN_SEARCH_MAX_TAB_HITS: usize = 2;

/// Minimum relevance score required for an open tab to appear in main search blending.
pub const MAIN_SEARCH_MIN_TAB_SCORE: i32 = 70;

/// Snapshot of a single open browser tab collected by the platform shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserTab {
    pub browser: String,
    pub window_index: u32,
    pub tab_index: u32,
    pub title: String,
    pub url: String,
    pub active: bool,
}

/// Ranked browser tab paired with its relevance score.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoredBrowserTab {
    pub tab: BrowserTab,
    pub score: i32,
}

/// Detects Incognito / InPrivate / Private Browsing / 无痕 / 隐私 / 隐身 window markers
/// (case-insensitive) so private tabs are never surfaced or persisted.
pub fn is_private_window_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.contains("incognito")
        || lower.contains("inprivate")
        || lower.contains("private browsing")
        || lower.contains("private window")
        || lower.contains("无痕")
        || lower.contains("無痕")
        || lower.contains("隐私")
        || lower.contains("隱私")
        || lower.contains("隐身")
        || lower.contains("隱身")
}

/// Ranks `tabs` against `query` for either explicit `tab <query>` search (`main_search_blend = false`)
/// or low-noise main search blending (`main_search_blend = true`).
///
/// - Private/incognito tabs matching [`is_private_window_title`] are always excluded.
/// - When `main_search_blend == true`, requires `query.trim().chars().count() >= 2`,
///   filters to `score >= MAIN_SEARCH_MIN_TAB_SCORE`, and caps results to
///   `max_results.min(MAIN_SEARCH_MAX_TAB_HITS)`.
/// - When `main_search_blend == false` and `query.trim()` is empty, returns all non-private
///   tabs ordered by `active` first, then original order, capped to `max_results`.
pub fn rank_browser_tabs(
    tabs: &[BrowserTab],
    query: &str,
    max_results: usize,
    main_search_blend: bool,
) -> Vec<ScoredBrowserTab> {
    let cap = if main_search_blend {
        max_results.min(MAIN_SEARCH_MAX_TAB_HITS)
    } else {
        max_results
    };
    if cap == 0 || tabs.is_empty() {
        return Vec::new();
    }

    let trimmed = query.trim();
    if trimmed.is_empty() {
        if main_search_blend {
            return Vec::new();
        }
        let mut indexed: Vec<(usize, ScoredBrowserTab)> = tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| {
                !is_private_window_title(&tab.title) && !is_private_window_title(&tab.browser)
            })
            .map(|(idx, tab)| {
                (
                    idx,
                    ScoredBrowserTab {
                        tab: tab.clone(),
                        score: if tab.active { 60 } else { 50 },
                    },
                )
            })
            .collect();
        indexed.sort_by(|(lhs_idx, lhs), (rhs_idx, rhs)| {
            rhs.tab
                .active
                .cmp(&lhs.tab.active)
                .then_with(|| lhs_idx.cmp(rhs_idx))
        });
        return indexed
            .into_iter()
            .take(cap)
            .map(|(_, item)| item)
            .collect();
    }

    let query_char_count = trimmed.chars().count();
    if main_search_blend && query_char_count < 2 {
        return Vec::new();
    }

    let query_lower = trimmed.to_lowercase();
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let mut matched: Vec<(usize, ScoredBrowserTab)> = Vec::new();
    for (idx, tab) in tabs.iter().enumerate() {
        if is_private_window_title(&tab.title) || is_private_window_title(&tab.browser) {
            continue;
        }
        let Some(score) = score_tab(tab, &query_lower, &tokens, query_char_count) else {
            continue;
        };
        if main_search_blend && score < MAIN_SEARCH_MIN_TAB_SCORE {
            continue;
        }
        matched.push((
            idx,
            ScoredBrowserTab {
                tab: tab.clone(),
                score,
            },
        ));
    }

    matched.sort_by(|(lhs_idx, lhs), (rhs_idx, rhs)| {
        rhs.score
            .cmp(&lhs.score)
            .then_with(|| rhs.tab.active.cmp(&lhs.tab.active))
            .then_with(|| lhs_idx.cmp(rhs_idx))
    });
    matched
        .into_iter()
        .take(cap)
        .map(|(_, item)| item)
        .collect()
}

/// Formats `[Title](url)` cleanly, escaping `[` and `]` in `title`, percent-encoding
/// `(`, `)`, and spaces in `url`, and collapsing/stripping newlines.
pub fn format_markdown_link(title: &str, url: &str) -> String {
    let mut clean_url = String::with_capacity(url.len() + 8);
    for ch in url.trim().chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '(' => clean_url.push_str("%28"),
            ')' => clean_url.push_str("%29"),
            ' ' => clean_url.push_str("%20"),
            _ => clean_url.push(ch),
        }
    }

    let normalized_title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let raw_label = if normalized_title.is_empty() {
        if clean_url.is_empty() {
            "Link"
        } else {
            clean_url.as_str()
        }
    } else {
        normalized_title.as_str()
    };

    let mut escaped_title = String::with_capacity(raw_label.len() + 4);
    for ch in raw_label.chars() {
        match ch {
            '[' => escaped_title.push_str("\\["),
            ']' => escaped_title.push_str("\\]"),
            _ => escaped_title.push(ch),
        }
    }

    format!("[{escaped_title}]({clean_url})")
}

struct PreparedTab<'a> {
    title_lower: String,
    title_words: Vec<String>,
    host_lower: String,
    host_stem: String,
    host_tokens: Vec<String>,
    path_lower: String,
    path_tokens: Vec<String>,
    url_lower: String,
    browser_lower: String,
    active: bool,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a> PreparedTab<'a> {
    fn from_tab(tab: &'a BrowserTab) -> Self {
        let title_lower = tab.title.to_lowercase();
        let title_words: Vec<String> = title_lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let url_lower = tab.url.trim().to_lowercase();
        let (host_lower, path_lower) = split_url_host_and_path(&url_lower);
        let host_stem = host_lower.split('.').next().unwrap_or("").to_string();
        let host_tokens: Vec<String> = host_lower
            .split(['.', '-', ':'])
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let path_tokens: Vec<String> = path_lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let browser_lower = tab.browser.to_lowercase();
        Self {
            title_lower,
            title_words,
            host_lower,
            host_stem,
            host_tokens,
            path_lower,
            path_tokens,
            url_lower,
            browser_lower,
            active: tab.active,
            _marker: std::marker::PhantomData,
        }
    }
}

fn split_url_host_and_path(url_lower: &str) -> (String, String) {
    let Some((_, rest)) = url_lower.split_once("://") else {
        return (String::new(), url_lower.to_string());
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let mut authority = &rest[..authority_end];
    if let Some((_, after_at)) = authority.rsplit_once('@') {
        authority = after_at;
    }
    let host_only = if let Some(after_bracket) = authority.strip_prefix('[') {
        after_bracket
            .split_once(']')
            .map_or(authority, |(ip, _)| ip)
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let host_clean = host_only
        .strip_prefix("www.")
        .filter(|h| !h.is_empty())
        .unwrap_or(host_only)
        .to_string();
    let path = rest[authority_end..].to_string();
    (host_clean, path)
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| (0x3400..=0x9FFF).contains(&(c as u32)))
}

fn fuzzy_subsequence_score(needle: &str, haystack: &str) -> Option<i32> {
    let n_chars: Vec<char> = needle.chars().collect();
    if n_chars.len() < 2 || haystack.is_empty() {
        return None;
    }
    let h_chars: Vec<char> = haystack.chars().collect();
    if n_chars.len() > h_chars.len() {
        return None;
    }

    let mut n_idx = 0usize;
    let mut first_pos = 0usize;
    let mut prev_pos: Option<usize> = None;
    let mut consecutive = 0i32;
    let mut boundary_hits = 0i32;

    for (h_idx, &hc) in h_chars.iter().enumerate() {
        if hc == n_chars[n_idx] {
            if n_idx == 0 {
                first_pos = h_idx;
            }
            if prev_pos == Some(h_idx.saturating_sub(1)) && h_idx > 0 {
                consecutive += 1;
            }
            let at_boundary = h_idx == 0 || !h_chars[h_idx - 1].is_alphanumeric();
            if at_boundary {
                boundary_hits += 1;
            }
            prev_pos = Some(h_idx);
            n_idx += 1;
            if n_idx == n_chars.len() {
                break;
            }
        }
    }

    if n_idx < n_chars.len() {
        return None;
    }
    let last_pos = prev_pos?;
    let span = (last_pos - first_pos + 1) as i32;
    let n_len = n_chars.len() as i32;
    if span > n_len * 6 && boundary_hits < n_len {
        return None;
    }
    let gap_penalty = (span - n_len).min(20);
    let raw = 46 + consecutive * 4 + boundary_hits * 5 - gap_penalty;
    Some(raw.clamp(35, 65))
}

fn score_single_token(prep: &PreparedTab<'_>, tok: &str, allow_fuzzy: bool) -> Option<(i32, bool)> {
    let tok_chars = tok.chars().count();
    if prep.title_lower == tok {
        return Some((100, false));
    }
    if !prep.host_lower.is_empty() && (prep.host_lower == tok || prep.host_stem == tok) {
        return Some((95, false));
    }
    if prep.title_lower.starts_with(tok) {
        return Some((90, false));
    }
    if prep.title_words.iter().any(|w| w == tok) {
        return Some((86, false));
    }
    if !prep.host_lower.is_empty()
        && (prep.host_lower.starts_with(tok) || prep.host_tokens.iter().any(|h| h == tok))
    {
        return Some((84, false));
    }
    if prep.title_words.iter().any(|w| w.starts_with(tok)) {
        return Some((80, false));
    }
    if tok_chars >= 2 && prep.host_tokens.iter().any(|h| h.starts_with(tok)) {
        return Some((78, false));
    }
    if (tok_chars >= 2 || contains_cjk(tok)) && prep.title_lower.contains(tok) {
        return Some((74, false));
    }
    if tok_chars >= 3
        && prep
            .path_tokens
            .iter()
            .any(|p| p == tok || p.starts_with(tok))
    {
        return Some((72, false));
    }
    if prep.browser_lower == tok {
        return Some((64, false));
    }
    if !prep.path_lower.is_empty() && prep.path_lower.contains(tok) || prep.url_lower.contains(tok)
    {
        return Some((60, false));
    }
    if prep.browser_lower.starts_with(tok) || (tok_chars >= 2 && prep.browser_lower.contains(tok)) {
        return Some((56, false));
    }
    if prep.title_lower.contains(tok) {
        return Some((54, false));
    }
    if allow_fuzzy && tok_chars >= 2 {
        let best_fuzzy = [
            fuzzy_subsequence_score(tok, &prep.title_lower),
            fuzzy_subsequence_score(tok, &prep.host_lower),
            fuzzy_subsequence_score(tok, &prep.path_lower),
        ]
        .into_iter()
        .flatten()
        .max();
        if let Some(fs) = best_fuzzy {
            return Some((fs, true));
        }
    }
    None
}

fn score_tab(
    tab: &BrowserTab,
    query_lower: &str,
    tokens: &[&str],
    query_char_count: usize,
) -> Option<i32> {
    let prep = PreparedTab::from_tab(tab);
    let allow_fuzzy = query_char_count >= 2;

    let mut base = if tokens.len() == 1 {
        score_single_token(&prep, tokens[0], allow_fuzzy)?.0
    } else {
        let mut sum = 0i32;
        let mut any_fuzzy = false;
        let mut all_ok = true;
        for &tok in tokens {
            match score_single_token(&prep, tok, allow_fuzzy) {
                Some((s, is_fuzzy)) => {
                    sum += s;
                    any_fuzzy |= is_fuzzy;
                }
                None => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            let avg = sum / (tokens.len() as i32);
            let synergy = if any_fuzzy { 2 } else { 4 };
            let phrase_bonus = if prep.title_lower.contains(query_lower) {
                6
            } else {
                0
            };
            (avg + synergy + phrase_bonus).min(100)
        } else if allow_fuzzy {
            let compact: String = tokens.join("");
            fuzzy_subsequence_score(&compact, &prep.title_lower)?
        } else {
            return None;
        }
    };

    if prep.active {
        base = (base + 2).min(105);
    }
    Some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(browser: &str, win: u32, idx: u32, title: &str, url: &str, active: bool) -> BrowserTab {
        BrowserTab {
            browser: browser.to_string(),
            window_index: win,
            tab_index: idx,
            title: title.to_string(),
            url: url.to_string(),
            active,
        }
    }

    #[test]
    fn private_window_title_detects_all_incognito_markers_case_insensitively() {
        let private_titles = [
            "New Tab - Google Chrome (Incognito)",
            "docs - INCOGNITO",
            "Microsoft Edge - [InPrivate]",
            "inprivate browsing",
            "Safari — Private Browsing",
            "Mozilla Firefox (Private Window)",
            "新标签页 - 无痕模式",
            "無痕視窗 - Chrome",
            "Firefox 隐私浏览",
            "Safari 隱私瀏覽",
            "隐身窗口",
            "隱身模式",
        ];
        for title in private_titles {
            assert!(
                is_private_window_title(title),
                "expected private marker in: {title}"
            );
        }

        assert!(!is_private_window_title("Surfire/Lumen: Pull Requests"));
        assert!(!is_private_window_title(
            "Private Repository Settings - GitHub"
        ));
        assert!(!is_private_window_title(
            "Rust std::sync::Mutex Documentation"
        ));
    }

    #[test]
    fn empty_query_in_explicit_tab_mode_orders_active_first_and_excludes_private() {
        let tabs = vec![
            tab(
                "Chrome",
                1,
                1,
                "Rust Docs",
                "https://doc.rust-lang.org",
                false,
            ),
            tab(
                "Chrome",
                2,
                1,
                "Secret (Incognito)",
                "https://secret.example",
                true,
            ),
            tab(
                "Safari",
                1,
                2,
                "Lumen Repo",
                "https://github.com/Surfire/Lumen",
                true,
            ),
            tab(
                "Chrome",
                1,
                2,
                "Hacker News",
                "https://news.ycombinator.com",
                true,
            ),
        ];

        // Main search blend must return empty for empty or 1-char query.
        assert!(rank_browser_tabs(&tabs, "", 10, true).is_empty());
        assert!(rank_browser_tabs(&tabs, "r", 10, true).is_empty());

        // Explicit `tab` mode returns active non-private tabs first in original order.
        let ranked = rank_browser_tabs(&tabs, "  ", 10, false);
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0].tab.title, "Lumen Repo");
        assert_eq!(ranked[1].tab.title, "Hacker News");
        assert_eq!(ranked[2].tab.title, "Rust Docs");
    }

    #[test]
    fn multi_token_matching_fuzzy_fallback_and_main_search_blend_cap() {
        let mut tabs: Vec<BrowserTab> = (0..55)
            .map(|i| {
                tab(
                    "Chrome",
                    1,
                    i,
                    &format!("Lumen Issue #{i} Discussion"),
                    &format!("https://github.com/Surfire/Lumen/issues/{i}"),
                    i == 12,
                )
            })
            .collect();
        tabs.push(tab(
            "Safari",
            1,
            1,
            "GitHub Pull Requests",
            "https://github.com/pulls",
            false,
        ));

        // 55+ matching open tabs in main_search_blend must cap to MAIN_SEARCH_MAX_TAB_HITS (2)
        // and enforce score >= MAIN_SEARCH_MIN_TAB_SCORE (70).
        let blended = rank_browser_tabs(&tabs, "lumen", 20, true);
        assert_eq!(blended.len(), MAIN_SEARCH_MAX_TAB_HITS);
        assert!(blended.iter().all(|s| s.score >= MAIN_SEARCH_MIN_TAB_SCORE));
        // Active tab (#12) ranks first on tied lexical score.
        assert_eq!(blended[0].tab.tab_index, 12);

        // Multi-token across browser + host + title:
        let multi = rank_browser_tabs(&tabs, "safari github pulls", 10, false);
        assert!(!multi.is_empty());
        assert_eq!(multi[0].tab.title, "GitHub Pull Requests");

        // Subsequence / fuzzy fallback (`ghpr` -> `GitHub Pull Requests`) works in explicit tab mode
        // without polluting main_search_blend.
        let fuzzy_tab = rank_browser_tabs(&tabs, "ghpr", 5, false);
        assert!(!fuzzy_tab.is_empty());
        assert_eq!(fuzzy_tab[0].tab.title, "GitHub Pull Requests");
        assert!(rank_browser_tabs(&tabs, "ghpr", 5, true).is_empty());

        // Browser-only query (`chrome`) lists Chrome tabs in explicit `tab chrome`,
        // but does NOT drown out Chrome.app in `main_search_blend`.
        assert_eq!(rank_browser_tabs(&tabs, "chrome", 10, false).len(), 10);
        assert!(rank_browser_tabs(&tabs, "chrome", 10, true).is_empty());
    }

    #[test]
    fn format_markdown_link_escapes_brackets_parens_and_newlines_cleanly() {
        assert_eq!(
            format_markdown_link(
                "  [PR #167]\nBrowser Tabs (Draft)  ",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)\n"
            ),
            "[\\[PR #167\\] Browser Tabs (Draft)](https://en.wikipedia.org/wiki/Rust_%28programming_language%29)"
        );
        assert_eq!(
            format_markdown_link(" \n\t ", "https://example.com/a b"),
            "[https://example.com/a%20b](https://example.com/a%20b)"
        );
    }
}
