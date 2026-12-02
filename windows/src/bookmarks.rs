//! Zero-hydration local Chromium & Firefox bookmark discovery, caching, and search.

use crate::preview::{
    FILE_ATTRIBUTE_REPARSE_POINT, is_disallowed_reparse, is_path_cloud_placeholder_or_disallowed,
    is_verified_local_directory, is_windows_placeholder_attrs,
};

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const MAX_BOOKMARK_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_URL_BYTES: usize = 4096;
const MAX_JSON_DEPTH: usize = 64;
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(30);

/// Supported browser bookmark storage formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BookmarkSourceKind {
    ChromiumJson,
    FirefoxSqlite,
}

/// Discovered local browser bookmark source file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BookmarkSource {
    pub browser: String,
    pub kind: BookmarkSourceKind,
    pub path: PathBuf,
}

/// Parsed and searchable bookmark record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedBookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub domain: String,
    pub browser: String,
    pub folder_path: String,
}

#[derive(Clone, Debug)]
struct SearchableBookmark {
    entry: IndexedBookmark,
    lower_title: String,
    title_words: Vec<String>,
    lower_domain: String,
    domain_stem: String,
    lower_url: String,
    lower_folder: String,
    lower_browser: String,
}

impl SearchableBookmark {
    fn new(entry: IndexedBookmark) -> Self {
        let lower_title = entry.title.to_lowercase();
        let title_words = lower_title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let lower_domain = entry.domain.to_lowercase();
        let domain_stem = lower_domain
            .split('.')
            .next()
            .unwrap_or(&lower_domain)
            .to_string();
        let lower_url = entry.url.to_lowercase();
        let lower_folder = entry.folder_path.to_lowercase();
        let lower_browser = entry.browser.to_lowercase();
        Self {
            entry,
            lower_title,
            title_words,
            lower_domain,
            domain_stem,
            lower_url,
            lower_folder,
            lower_browser,
        }
    }
}

/// Returns `true` when synthetic Win32 attributes/reparse info represent a resident regular file.
pub fn is_resident_attrs(
    attrs: u32,
    reparse_tag: Option<u32>,
    is_symlink: bool,
    is_dir: bool,
) -> bool {
    if is_symlink || is_dir || (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return false;
    }
    if is_windows_placeholder_attrs(attrs) {
        return false;
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        match reparse_tag {
            Some(tag) => !is_disallowed_reparse(attrs, tag),
            None => false,
        }
    } else {
        true
    }
}

/// Verifies `path` is an existing, non-symlink, resident regular file without triggering cloud hydration.
pub fn is_resident_local_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    !is_path_cloud_placeholder_or_disallowed(path)
}

fn resident_file_mtime(path: &Path) -> Option<SystemTime> {
    if !is_resident_local_file(path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.len() > MAX_BOOKMARK_FILE_BYTES {
        return None;
    }
    meta.modified().ok()
}

fn read_resident_bytes(path: &Path) -> Option<(Vec<u8>, SystemTime)> {
    if !is_resident_local_file(path) {
        return None;
    }
    let pre_meta = fs::symlink_metadata(path).ok()?;
    if pre_meta.len() > MAX_BOOKMARK_FILE_BYTES {
        return None;
    }

    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_NO_RECALL;
        opts.custom_flags(FILE_FLAG_OPEN_NO_RECALL.0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc_o_nofollow());
    }

    let mut file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BOOKMARK_FILE_BYTES {
        return None;
    }
    let mtime = meta.modified().ok()?;
    let mut bytes = Vec::with_capacity(meta.len().min(MAX_BOOKMARK_FILE_BYTES) as usize);
    (&mut file)
        .take(MAX_BOOKMARK_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BOOKMARK_FILE_BYTES {
        return None;
    }
    Some((bytes, mtime))
}

#[cfg(unix)]
fn libc_o_nofollow() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x0100
    }
    #[cfg(not(target_os = "macos"))]
    {
        0x20000
    }
}

impl BookmarkSource {
    /// Discovers local resident Chromium and Firefox bookmark stores on Windows.
    pub fn discover_default() -> Vec<Self> {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let roaming_app_data = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self::discover_in(local_app_data.as_deref(), roaming_app_data.as_deref())
    }

    /// Discovers Chromium & Firefox bookmark sources under explicit `local_app_data` / `roaming_app_data` roots.
    pub fn discover_in(
        local_app_data: Option<&Path>,
        roaming_app_data: Option<&Path>,
    ) -> Vec<Self> {
        let mut sources = Vec::new();
        let mut seen = HashSet::new();

        let mut push_if_resident = |browser: &str, kind: BookmarkSourceKind, path: PathBuf| {
            let key = path.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) && is_resident_local_file(&path) {
                sources.push(Self {
                    browser: browser.to_string(),
                    kind,
                    path,
                });
            }
        };

        if let Some(local) = local_app_data {
            let chromium_roots: [(&str, PathBuf); 6] = [
                (
                    "Chrome",
                    local.join("Google").join("Chrome").join("User Data"),
                ),
                (
                    "Chrome Canary",
                    local.join("Google").join("Chrome SxS").join("User Data"),
                ),
                (
                    "Edge",
                    local.join("Microsoft").join("Edge").join("User Data"),
                ),
                (
                    "Brave",
                    local
                        .join("BraveSoftware")
                        .join("Brave-Browser")
                        .join("User Data"),
                ),
                ("Vivaldi", local.join("Vivaldi").join("User Data")),
                ("Arc", local.join("Arc").join("User Data")),
            ];

            for (browser, root) in chromium_roots {
                collect_chromium_profiles(browser, &root, &mut push_if_resident);
            }

            // Windows Store Arc packages live under `%LOCALAPPDATA%\Packages\TheBrowserCompany.Arc_*`.
            let packages_dir = local.join("Packages");
            if is_verified_local_directory(&packages_dir)
                && let Ok(entries) = fs::read_dir(&packages_dir)
            {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if name_str.starts_with("TheBrowserCompany.Arc_") {
                        let arc_root = entry
                            .path()
                            .join("LocalCache")
                            .join("Local")
                            .join("Arc")
                            .join("User Data");
                        collect_chromium_profiles("Arc", &arc_root, &mut push_if_resident);
                    }
                }
            }
        }

        if let Some(roaming) = roaming_app_data {
            let ff_profiles = roaming.join("Mozilla").join("Firefox").join("Profiles");
            if is_verified_local_directory(&ff_profiles)
                && let Ok(entries) = fs::read_dir(&ff_profiles)
            {
                let mut profile_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| is_verified_local_directory(p))
                    .collect();
                profile_dirs.sort();
                for dir in profile_dirs {
                    push_if_resident(
                        "Firefox",
                        BookmarkSourceKind::FirefoxSqlite,
                        dir.join("places.sqlite"),
                    );
                }
            }
        }

        sources
    }
}

fn collect_chromium_profiles<F>(browser: &str, root: &Path, push: &mut F)
where
    F: FnMut(&str, BookmarkSourceKind, PathBuf),
{
    if !is_verified_local_directory(root) {
        return;
    }
    let default_dir = root.join("Default");
    if is_verified_local_directory(&default_dir) {
        push(
            browser,
            BookmarkSourceKind::ChromiumJson,
            default_dir.join("Bookmarks"),
        );
    }
    let Ok(children) = fs::read_dir(root) else {
        return;
    };
    let mut profile_dirs: Vec<PathBuf> = children
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("Profile "))
        .map(|entry| entry.path())
        .filter(|p| is_verified_local_directory(p))
        .collect();
    profile_dirs.sort();
    for dir in profile_dirs {
        push(
            browser,
            BookmarkSourceKind::ChromiumJson,
            dir.join("Bookmarks"),
        );
    }
}

/// Validates bookmark URLs, strictly permitting only `http://` and `https://`.
pub fn validate_bookmark_url(raw: &str) -> Option<(String, String)> {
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
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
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
        authority.split(':').next()?
    };
    let lower_host = host_part.to_ascii_lowercase();
    if lower_host.is_empty() {
        return None;
    }
    let domain = lower_host
        .strip_prefix("www.")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(&lower_host)
        .to_string();
    Some((trimmed.to_string(), domain))
}

fn stable_bookmark_id(browser: &str, url: &str, folder_path: &str) -> String {
    // Stable FNV-1a 64-bit hex ID avoiding external hash dependencies.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in [browser.to_ascii_lowercase().as_str(), url, folder_path] {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Parses Chromium `Bookmarks` JSON payload into normalized bookmark entries.
pub fn parse_chromium_bookmarks_json(bytes: &[u8], browser: &str) -> Vec<IndexedBookmark> {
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
        folders: &[String],
        depth: usize,
        seen_urls: &mut HashSet<String>,
        out: &mut Vec<IndexedBookmark>,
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
            let Some((clean_url, domain)) = validate_bookmark_url(raw_url) else {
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
            out.push(IndexedBookmark {
                id,
                title,
                url: clean_url,
                domain,
                browser: browser.to_string(),
                folder_path,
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
                walk(child, browser, &next_folders, depth + 1, seen_urls, out);
            }
        }
    }

    for key in ordered_keys {
        if let Some(branch) = roots.get(key) {
            walk(branch, browser, &[], 0, &mut seen_urls, &mut out);
        }
    }
    out
}

/// Reads Firefox `places.sqlite` bookmarks in read-only mode, skipping gracefully if locked/busy.
pub fn read_firefox_places_sqlite(db_path: &Path, browser: &str) -> Vec<IndexedBookmark> {
    if !is_resident_local_file(db_path) {
        return Vec::new();
    }
    // Check SQLite WAL/SHM sidecars if present so opening SQLite cannot trigger cloud hydration.
    for suffix in ["-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        let sidecar = PathBuf::from(os);
        if fs::symlink_metadata(&sidecar).is_ok() && !is_resident_local_file(&sidecar) {
            return Vec::new();
        }
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db_path, flags) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::ZERO);

    let mut folders: HashMap<i64, (i64, String)> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id, parent, title FROM moz_bookmarks WHERE type = 2")
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
    {
        for row in rows.flatten() {
            let name = row.2.unwrap_or_default().trim().to_string();
            folders.insert(row.0, (row.1, name));
        }
    }

    let Ok(mut stmt) = conn.prepare(
        "SELECT b.parent, b.title, p.url \
         FROM moz_bookmarks b \
         JOIN moz_places p ON b.fk = p.id \
         WHERE b.type = 1 AND p.url IS NOT NULL",
    ) else {
        return Vec::new();
    };

    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, String>(2)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut seen_urls = HashSet::new();
    for item in rows.flatten() {
        let (parent_id, raw_title, raw_url) = item;
        let Some((clean_url, domain)) = validate_bookmark_url(&raw_url) else {
            continue;
        };
        if !seen_urls.insert(clean_url.clone()) {
            continue;
        }
        let folder_path = build_firefox_folder_path(parent_id, &folders);
        let trimmed_title = raw_title.as_deref().map(str::trim).unwrap_or("");
        let title = if trimmed_title.is_empty() {
            domain.clone()
        } else {
            trimmed_title.to_string()
        };
        let id = stable_bookmark_id(browser, &clean_url, &folder_path);
        out.push(IndexedBookmark {
            id,
            title,
            url: clean_url,
            domain,
            browser: browser.to_string(),
            folder_path,
        });
    }
    out
}

fn build_firefox_folder_path(mut current_id: i64, folders: &HashMap<i64, (i64, String)>) -> String {
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    while current_id > 1 && visited.insert(current_id) && chain.len() < 16 {
        let Some((parent, title)) = folders.get(&current_id) else {
            break;
        };
        if !title.is_empty() && title != "root________" {
            let display = match title.as_str() {
                "toolbar" => "Bookmarks Toolbar",
                "menu" => "Bookmarks Menu",
                "unfiled" => "Other Bookmarks",
                "mobile" => "Mobile Bookmarks",
                other => other,
            };
            chain.push(display.to_string());
        }
        current_id = *parent;
    }
    chain.reverse();
    chain.join(" / ")
}

/// Incrementally cached local browser bookmark index.
#[derive(Clone, Debug)]
pub struct BookmarkLibrary {
    enabled: bool,
    custom_sources: Option<Vec<BookmarkSource>>,
    active_sources: Vec<BookmarkSource>,
    file_mtimes: HashMap<PathBuf, SystemTime>,
    file_entries: HashMap<PathBuf, Vec<SearchableBookmark>>,
    entries: Vec<SearchableBookmark>,
    last_discovery: Option<Instant>,
    parsed_file_count: usize,
}

impl Default for BookmarkLibrary {
    fn default() -> Self {
        Self::new(true)
    }
}

impl BookmarkLibrary {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            custom_sources: None,
            active_sources: Vec::new(),
            file_mtimes: HashMap::new(),
            file_entries: HashMap::new(),
            entries: Vec::new(),
            last_discovery: None,
            parsed_file_count: 0,
        }
    }

    pub fn with_sources(enabled: bool, sources: Vec<BookmarkSource>) -> Self {
        Self {
            enabled,
            custom_sources: Some(sources),
            active_sources: Vec::new(),
            file_mtimes: HashMap::new(),
            file_entries: HashMap::new(),
            entries: Vec::new(),
            last_discovery: None,
            parsed_file_count: 0,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.file_mtimes.clear();
            self.file_entries.clear();
            self.entries.clear();
            self.last_discovery = None;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn parsed_file_count(&self) -> usize {
        self.parsed_file_count
    }

    /// Incrementally reloads any bookmark sources whose `mtime` changed since the last sync.
    pub fn refresh_if_needed(&mut self) {
        if !self.enabled {
            return;
        }
        let sources = if let Some(custom) = &self.custom_sources {
            custom.clone()
        } else {
            let needs_discovery = self
                .last_discovery
                .is_none_or(|t| t.elapsed() >= DISCOVERY_INTERVAL)
                || self.active_sources.is_empty();
            if needs_discovery {
                self.last_discovery = Some(Instant::now());
                BookmarkSource::discover_default()
            } else {
                self.active_sources.clone()
            }
        };

        let mut next_mtimes = HashMap::new();
        let mut next_entries = HashMap::new();
        let mut changed = sources != self.active_sources;

        for source in &sources {
            let Some(live_mtime) = resident_file_mtime(&source.path) else {
                if self.file_mtimes.contains_key(&source.path) {
                    changed = true;
                }
                continue;
            };

            if self.file_mtimes.get(&source.path) == Some(&live_mtime)
                && let Some(cached) = self.file_entries.get(&source.path)
            {
                next_mtimes.insert(source.path.clone(), live_mtime);
                next_entries.insert(source.path.clone(), cached.clone());
                continue;
            }

            let parsed_items: Vec<IndexedBookmark> = match source.kind {
                BookmarkSourceKind::ChromiumJson => {
                    let Some((bytes, mtime)) = read_resident_bytes(&source.path) else {
                        if self.file_mtimes.contains_key(&source.path) {
                            changed = true;
                        }
                        continue;
                    };
                    next_mtimes.insert(source.path.clone(), mtime);
                    parse_chromium_bookmarks_json(&bytes, &source.browser)
                }
                BookmarkSourceKind::FirefoxSqlite => {
                    next_mtimes.insert(source.path.clone(), live_mtime);
                    read_firefox_places_sqlite(&source.path, &source.browser)
                }
            };

            let indexed: Vec<SearchableBookmark> = parsed_items
                .into_iter()
                .map(SearchableBookmark::new)
                .collect();
            next_entries.insert(source.path.clone(), indexed);
            self.parsed_file_count += 1;
            changed = true;
        }

        if next_mtimes.len() != self.file_mtimes.len() {
            changed = true;
        }
        self.active_sources = sources;
        if changed {
            let mut merged = Vec::new();
            let mut seen_global = HashSet::new();
            for source in &self.active_sources {
                if let Some(items) = next_entries.get(&source.path) {
                    for item in items {
                        let key = format!("{}\0{}", item.lower_browser, item.entry.url);
                        if seen_global.insert(key) {
                            merged.push(item.clone());
                        }
                    }
                }
            }
            self.file_mtimes = next_mtimes;
            self.file_entries = next_entries;
            self.entries = merged;
        }
    }

    /// Searches indexed bookmarks matching `query`, returning up to `limit` hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<IndexedBookmark> {
        if !self.enabled || limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let trimmed = query.trim();
        if trimmed.is_empty() || trimmed.len() > 128 {
            return Vec::new();
        }
        let has_cjk = trimmed
            .chars()
            .any(|ch| ('\u{3400}'..='\u{9FFF}').contains(&ch));
        if trimmed.chars().count() < 2 && !has_cjk {
            return Vec::new();
        }

        let lowered = trimmed.to_lowercase();
        let tokens: Vec<&str> = lowered.split_whitespace().collect();
        if tokens.is_empty() {
            return Vec::new();
        }

        let mut scored: Vec<(&IndexedBookmark, i32)> = Vec::new();
        for item in &self.entries {
            if let Some(score) = score_bookmark(item, &lowered, &tokens) {
                scored.push((&item.entry, score));
            }
        }

        scored.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.title.len().cmp(&b.0.title.len()))
                .then_with(|| a.0.id.cmp(&b.0.id))
        });
        scored
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry.clone())
            .collect()
    }
}

fn score_bookmark(item: &SearchableBookmark, lower_query: &str, tokens: &[&str]) -> Option<i32> {
    if tokens.len() == 1 {
        return single_token_score(item, lower_query, false);
    }

    let mut sum = 0i32;
    let mut title_or_domain_hits = 0usize;
    for tok in tokens {
        let s = single_token_score(item, tok, true)?;
        sum += s;
        if s >= 62 {
            title_or_domain_hits += 1;
        }
    }
    let avg = sum / tokens.len() as i32;
    let bonus = if title_or_domain_hits == tokens.len() {
        4
    } else {
        0
    };
    Some((avg + bonus).clamp(45, 84))
}

fn single_token_score(
    item: &SearchableBookmark,
    token: &str,
    allow_single_char: bool,
) -> Option<i32> {
    let has_cjk = token
        .chars()
        .any(|ch| ('\u{3400}'..='\u{9FFF}').contains(&ch));
    if !allow_single_char && token.chars().count() < 2 && !has_cjk {
        return None;
    }

    if item.lower_title == token {
        return Some(84);
    }
    if item.lower_domain == token || item.domain_stem == token {
        return Some(82);
    }
    if item.lower_title.starts_with(token) {
        return Some(78);
    }
    if item.lower_domain.starts_with(token) || item.domain_stem.starts_with(token) {
        return Some(76);
    }
    if item.title_words.iter().any(|w| w.starts_with(token)) {
        return Some(72);
    }
    if item.lower_title.contains(token) {
        return Some(68);
    }
    if item.lower_domain.contains(token) {
        return Some(65);
    }
    if token.len() >= 2 && item.lower_url.contains(token) {
        return Some(56);
    }
    if !item.lower_folder.is_empty() && item.lower_folder.contains(token) {
        return Some(50);
    }
    if token.len() >= 2 && (item.lower_browser == token || item.lower_browser.starts_with(token)) {
        return Some(46);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, IO_REPARSE_TAG_ONEDRIVE,
    };
    use std::time::UNIX_EPOCH;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-bookmarks-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn chromium_json_parses_and_filters_unsafe_urls() {
        let fixture = br#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "name": "Bookmarks Bar",
                    "children": [
                        { "type": "url", "name": "Rust Lang", "url": "https://www.rust-lang.org/learn" },
                        { "type": "url", "name": "XSS", "url": "javascript:alert(1)" },
                        { "type": "url", "name": "Local File", "url": "file:///C:/Windows/win.ini" },
                        {
                            "type": "folder",
                            "name": "Docs",
                            "children": [
                                { "type": "url", "name": "SQLite Docs", "url": "http://sqlite.org/docs.html" }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let parsed = parse_chromium_bookmarks_json(fixture, "Edge");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "Rust Lang");
        assert_eq!(parsed[0].domain, "rust-lang.org");
        assert_eq!(parsed[0].folder_path, "Bookmarks Bar");
        assert_eq!(parsed[1].title, "SQLite Docs");
        assert_eq!(parsed[1].folder_path, "Bookmarks Bar / Docs");
        assert!(parsed.iter().all(|b| b.url.starts_with("http")));
    }

    #[test]
    fn cloud_placeholder_attrs_and_mtime_cache_behave_correctly() {
        assert!(is_resident_attrs(0x20, None, false, false));
        assert!(!is_resident_attrs(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            Some(IO_REPARSE_TAG_ONEDRIVE),
            false,
            false
        ));
        assert!(!is_resident_attrs(
            FILE_ATTRIBUTE_OFFLINE,
            None,
            false,
            false
        ));
        assert!(!is_resident_attrs(0x20, None, true, false));
        assert!(!is_resident_attrs(
            FILE_ATTRIBUTE_REPARSE_POINT,
            Some(0xA000_0003), // mount point / junction
            false,
            false
        ));

        let dir = unique_temp_dir("cache");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Bookmarks");
        fs::write(
            &file,
            br#"{"roots":{"bookmark_bar":{"type":"folder","name":"Bar","children":[{"type":"url","name":"GitHub","url":"https://github.com/rust-lang/rust"}]}}}"#,
        )
        .unwrap();

        let mut lib = BookmarkLibrary::with_sources(
            true,
            vec![BookmarkSource {
                browser: "Chrome".to_string(),
                kind: BookmarkSourceKind::ChromiumJson,
                path: file.clone(),
            }],
        );
        lib.refresh_if_needed();
        assert_eq!(lib.len(), 1);
        assert_eq!(lib.parsed_file_count(), 1);

        // Second refresh with unchanged mtime skips re-parsing.
        lib.refresh_if_needed();
        assert_eq!(lib.parsed_file_count(), 1);
        let hits = lib.search("github", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "GitHub");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn firefox_places_sqlite_reads_readonly_and_filters_schemes() {
        let dir = unique_temp_dir("firefox");
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("places.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT);
                 CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, title TEXT);
                 INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 'root________');
                 INSERT INTO moz_bookmarks VALUES (2, 2, NULL, 1, 'toolbar');
                 INSERT INTO moz_places VALUES (10, 'https://docs.rs/rusqlite');
                 INSERT INTO moz_places VALUES (11, 'file:///etc/passwd');
                 INSERT INTO moz_bookmarks VALUES (3, 1, 10, 2, 'Rusqlite Docs');
                 INSERT INTO moz_bookmarks VALUES (4, 1, 11, 2, 'Blocked File');",
            )
            .unwrap();
        }

        let items = read_firefox_places_sqlite(&db_path, "Firefox");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Rusqlite Docs");
        assert_eq!(items[0].domain, "docs.rs");
        assert_eq!(items[0].folder_path, "Bookmarks Toolbar");

        let _ = fs::remove_dir_all(&dir);
    }
}
