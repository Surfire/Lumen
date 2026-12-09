//! Unified Chromium JSON bookmark parser, SHA-256 stable IDs, URL safety policy,
//! and searchable title/host token indexing.

use crate::crypto::{hex_encode, sha256};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

const MAX_URL_BYTES: usize = 4096;
const MAX_JSON_DEPTH: usize = 64;

/// URL scheme allowlist policy for bookmark ingestion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlSchemePolicy {
    /// Permit `http://`, `https://`, and `file://` URLs (macOS parity).
    #[default]
    HttpHttpsAndFile,
    /// Permit strictly `http://` and `https://` URLs.
    HttpHttpsOnly,
}

/// Normalized, searchable bookmark record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkEntry {
    pub id: String,
    pub title: String,
    pub url: String,
    pub domain: String,
    pub browser: String,
    pub folder_path: String,
    pub title_tokens: Vec<String>,
    pub host_tokens: Vec<String>,
}

/// Computes a deterministic 16-hex-character SHA-256 prefix ID matching macOS `LauncherBookmarks`.
pub fn stable_bookmark_id(browser: &str, url: &str, folder_path: &str) -> String {
    let mut payload = String::with_capacity(browser.len() + url.len() + folder_path.len() + 2);
    payload.push_str(&browser.to_ascii_lowercase());
    payload.push('\0');
    payload.push_str(url);
    payload.push('\0');
    payload.push_str(folder_path);
    let digest = sha256(payload.as_bytes());
    hex_encode(&digest[..8])
}

/// Validates and normalizes a bookmark URL under `policy`, returning `(clean_url, domain_or_label)`.
///
/// Rejects empty/oversized URLs, control/whitespace characters, dangerous schemes
/// (`javascript:`, `data:`, `vbscript:`, `blob:`), and embedded userinfo (`user:pass@host`)
/// on `http`/`https`.
pub fn normalize_bookmark_url(raw: &str, policy: UrlSchemePolicy) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_URL_BYTES
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }

    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();

    match scheme_lower.as_str() {
        "http" | "https" => {
            if rest.is_empty() {
                return None;
            }
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let authority = &rest[..authority_end];
            if authority.is_empty() || authority.contains('@') {
                return None;
            }
            let host_part = if let Some(after_open) = authority.strip_prefix('[') {
                let close = after_open.find(']')?;
                &after_open[..close]
            } else {
                if authority.contains('[') || authority.contains(']') {
                    return None;
                }
                authority.split(':').next()?
            };
            let lower_host = host_part.to_ascii_lowercase();
            if lower_host.is_empty() {
                return None;
            }
            let domain = lower_host
                .strip_prefix("www.")
                .filter(|r| !r.is_empty())
                .unwrap_or(&lower_host)
                .to_string();
            Some((trimmed.to_string(), domain))
        }
        "file" if policy == UrlSchemePolicy::HttpHttpsAndFile => {
            let path_part = rest.split(['?', '#']).next().unwrap_or(rest);
            let leaf = path_part
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("file");
            Some((trimmed.to_string(), leaf.to_string()))
        }
        _ => None,
    }
}

/// Tokenizes a bookmark title into lowercase alphanumeric words for fast prefix/word matching.
pub fn extract_title_tokens(title: &str) -> Vec<String> {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Tokenizes a bookmark domain/host into lowercase dot/hyphen-delimited tokens.
pub fn extract_host_tokens(domain: &str) -> Vec<String> {
    domain
        .to_ascii_lowercase()
        .split(['.', '-', ':'])
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Parses a Chromium `Bookmarks` JSON payload into normalized, deduplicated [`BookmarkEntry`] records.
pub fn parse_chromium_bookmarks_json(
    bytes: &[u8],
    browser: &str,
    policy: UrlSchemePolicy,
) -> Vec<BookmarkEntry> {
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    let Some(roots) = root.get("roots").and_then(Value::as_object) else {
        return Vec::new();
    };

    let preferred = ["bookmark_bar", "other", "synced"];
    let mut ordered_keys: Vec<&str> = preferred
        .iter()
        .copied()
        .filter(|k| roots.contains_key(*k))
        .collect();
    let mut extras: Vec<&str> = roots
        .keys()
        .map(String::as_str)
        .filter(|k| !preferred.contains(k))
        .collect();
    extras.sort_unstable();
    ordered_keys.extend(extras);

    let mut out = Vec::new();
    let mut seen_urls = HashSet::new();

    fn walk(
        node: &Value,
        browser: &str,
        policy: UrlSchemePolicy,
        folders: &[String],
        depth: usize,
        seen_urls: &mut HashSet<String>,
        out: &mut Vec<BookmarkEntry>,
    ) {
        if depth >= MAX_JSON_DEPTH {
            return;
        }
        let Some(obj) = node.as_object() else {
            return;
        };
        let node_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if node_type == "url" {
            let Some(raw_url) = obj.get("url").and_then(Value::as_str) else {
                return;
            };
            let Some((clean_url, domain)) = normalize_bookmark_url(raw_url, policy) else {
                return;
            };
            if !seen_urls.insert(clean_url.clone()) {
                return;
            }
            let raw_title = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let title = if raw_title.is_empty() {
                if domain.is_empty() {
                    clean_url.clone()
                } else {
                    domain.clone()
                }
            } else {
                raw_title.to_string()
            };
            let folder_path = folders.join(" / ");
            let id = stable_bookmark_id(browser, &clean_url, &folder_path);
            let title_tokens = extract_title_tokens(&title);
            let host_tokens = extract_host_tokens(&domain);
            out.push(BookmarkEntry {
                id,
                title,
                url: clean_url,
                domain,
                browser: browser.to_string(),
                folder_path,
                title_tokens,
                host_tokens,
            });
            return;
        }

        if let Some(children) = obj.get("children").and_then(Value::as_array) {
            let folder_name = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let mut next_folders = folders.to_vec();
            if !folder_name.is_empty() {
                next_folders.push(folder_name.to_string());
            }
            for child in children {
                walk(
                    child,
                    browser,
                    policy,
                    &next_folders,
                    depth + 1,
                    seen_urls,
                    out,
                );
            }
        }
    }

    for key in ordered_keys {
        if let Some(branch) = roots.get(key) {
            walk(branch, browser, policy, &[], 0, &mut seen_urls, &mut out);
        }
    }
    out
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| (0x3400..=0x9FFF).contains(&(c as u32)))
}

fn single_token_score(entry: &BookmarkEntry, token: &str, allow_single_char: bool) -> Option<f64> {
    if !allow_single_char && token.chars().count() < 2 && !contains_cjk(token) {
        return None;
    }
    let lower_title = entry.title.to_lowercase();
    let lower_domain = entry.domain.to_ascii_lowercase();
    let domain_stem = lower_domain.split('.').next().unwrap_or(&lower_domain);

    if lower_title == token {
        return Some(84.0);
    }
    if lower_domain == token || domain_stem == token {
        return Some(82.0);
    }
    if lower_title.starts_with(token) {
        return Some(78.0);
    }
    if lower_domain.starts_with(token) || domain_stem.starts_with(token) {
        return Some(76.0);
    }
    if entry.title_tokens.iter().any(|w| w.starts_with(token)) {
        return Some(72.0);
    }
    if lower_title.contains(token) {
        return Some(68.0);
    }
    if lower_domain.contains(token) || entry.host_tokens.iter().any(|h| h.starts_with(token)) {
        return Some(65.0);
    }
    if token.chars().count() >= 2 && entry.url.to_lowercase().contains(token) {
        return Some(56.0);
    }
    if !entry.folder_path.is_empty() && entry.folder_path.to_lowercase().contains(token) {
        return Some(50.0);
    }
    let lower_browser = entry.browser.to_ascii_lowercase();
    if token.chars().count() >= 2 && (lower_browser == token || lower_browser.starts_with(token)) {
        return Some(46.0);
    }
    None
}

/// Scores and ranks bookmarks against a multi-token query.
pub fn search_bookmarks<'a>(
    entries: &'a [BookmarkEntry],
    query: &str,
    limit: usize,
) -> Vec<(&'a BookmarkEntry, f64)> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || limit == 0 || entries.is_empty() {
        return Vec::new();
    }
    if trimmed.chars().count() < 2 && !contains_cjk(trimmed) {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(&'a BookmarkEntry, f64)> = Vec::new();
    for entry in entries {
        let score = if tokens.len() == 1 {
            single_token_score(entry, tokens[0], false)
        } else {
            let mut sum = 0.0;
            let mut strong_hits = 0usize;
            let mut all_matched = true;
            for tok in &tokens {
                if let Some(s) = single_token_score(entry, tok, true) {
                    sum += s;
                    if s >= 62.0 {
                        strong_hits += 1;
                    }
                } else {
                    all_matched = false;
                    break;
                }
            }
            if all_matched {
                let avg = sum / tokens.len() as f64;
                let bonus = if strong_hits == tokens.len() {
                    4.0
                } else {
                    0.0
                };
                Some((avg + bonus).clamp(45.0, 84.0))
            } else {
                None
            }
        };

        if let Some(s) = score {
            scored.push((entry, s));
        }
    }

    scored.sort_by(|(lhs, ls), (rhs, rs)| {
        rs.total_cmp(ls)
            .then_with(|| lhs.title.len().cmp(&rhs.title.len()))
            .then_with(|| lhs.id.cmp(&rhs.id))
    });
    scored.truncate(limit);
    scored
}
