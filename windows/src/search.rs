//! Unified search query orchestration across calculator, apps, actions, and files.

use crate::apps::{AppCatalog, normalize_text, score_candidate};
use crate::calc;
use crate::engine::EngineHandle;
use crate::protocol::{ResultKind, ResultRow, ScopeBreadcrumb};
use crate::settings::WinSettings;
use lumen::{Hit, Mode};
use std::collections::HashSet;

const MAX_RESULTS: usize = 24;

/// Current query text, folder scope breadcrumbs, and optional explicit search mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryState {
    pub query: String,
    pub scope_stack: Vec<ScopeBreadcrumb>,
    pub mode: Option<String>,
}

/// Evaluates `state` against the engine, app catalog, and settings to produce ranked `ResultRow`s.
pub fn evaluate_search(
    state: &QueryState,
    engine: &EngineHandle,
    apps: &AppCatalog,
    settings: &WinSettings,
) -> Vec<ResultRow> {
    let raw_trimmed = state.query.trim();
    let is_zh = settings
        .locale
        .as_deref()
        .is_some_and(|loc| loc.to_ascii_lowercase().starts_with("zh"));

    let active_scope = state.scope_stack.last().map(|c| c.path.as_str());

    if raw_trimmed.is_empty() && active_scope.is_none() {
        return Vec::new();
    }

    // 1. Folder alias expansion (`@alias` or exact `<alias>` when unscoped).
    let mut alias_folder_row: Option<ResultRow> = None;
    let (effective_raw, effective_scope) = if let Some(scope) = active_scope {
        (raw_trimmed.to_string(), Some(scope.to_string()))
    } else if let Some((folder_path, remainder)) = resolve_folder_alias(raw_trimmed, settings) {
        if remainder.is_empty() {
            alias_folder_row = Some(build_alias_folder_row(&folder_path));
        }
        (remainder, Some(folder_path))
    } else {
        (raw_trimmed.to_string(), None)
    };

    let scoped_mode = effective_scope.is_some();

    // 2. Explicit web quicklinks (`g <q>`, `gh <q>`, `wiki <q>`, `map <q>`, `bd <q>`).
    if let Some(quicklink) = match_web_quicklink(raw_trimmed, is_zh) {
        return vec![quicklink];
    }

    // 3. Inline calculator and unit conversions.
    let calc_row = if !raw_trimmed.is_empty() {
        calc::evaluate(raw_trimmed).map(|res| ResultRow {
            id: "calculation".to_string(),
            title: res.display.clone(),
            subtitle: res
                .detail
                .unwrap_or_else(|| format!("{raw_trimmed} = {}", res.copy_value)),
            path: Some(res.copy_value),
            kind: ResultKind::Calculation,
            availability: None,
            category_badge: Some("Calc".to_string()),
            icon_data_uri: None,
            symbol: Some("calculator".to_string()),
            snippet: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
        })
    } else {
        None
    };

    // 4. Normalize path/kind/ext qualifiers before invoking the lexical engine.
    let file_query = ParsedFileQuery::parse(&effective_raw, effective_scope.as_deref());
    let engine_query = file_query.engine_query();
    let mode = parse_mode(state.mode.as_deref());
    let hits = if engine_query.is_empty() {
        Vec::new()
    } else {
        engine
            .search(&engine_query, mode, MAX_RESULTS)
            .unwrap_or_default()
    };

    // Inside a directory scope or alias folder, keep focus on files/folders in that subtree
    // (plus optional top calculation when user types math).
    if scoped_mode {
        let mut rows = Vec::new();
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
        let highlight_terms = file_query.highlight_terms();
        for hit in hits {
            if rows.len() >= MAX_RESULTS {
                break;
            }
            rows.push(hit_to_row(hit, &highlight_terms));
        }
        return rows;
    }

    // 5. Unscoped unified ranking across System Actions, Installed Apps, and Files.
    let mut ranked: Vec<(i32, usize, ResultRow)> = Vec::new();
    let mut seq = 0usize;

    let app_filter_only = file_query.single_kind() == Some("app");
    let allow_apps_and_actions = !file_query.is_filtered() || app_filter_only;
    let highlight_terms = file_query.highlight_terms();

    let mut matched_app_paths = HashSet::new();
    if allow_apps_and_actions {
        if !file_query.is_filtered() {
            for (action_row, score) in match_system_actions(raw_trimmed, is_zh) {
                ranked.push((score, seq, action_row));
                seq += 1;
            }
        }

        let app_query = if app_filter_only {
            file_query.words.as_str()
        } else {
            raw_trimmed
        };
        if app_filter_only && app_query.is_empty() {
            for entry in apps.entries().iter().take(8) {
                matched_app_paths.insert(normalize_cmp_path(&entry.launch_path.to_string_lossy()));
                ranked.push((90, seq, app_to_row(entry, apps, &highlight_terms)));
                seq += 1;
            }
        } else {
            for (entry, score) in apps.search_scored(app_query, 8) {
                matched_app_paths.insert(normalize_cmp_path(&entry.launch_path.to_string_lossy()));
                ranked.push((score, seq, app_to_row(entry, apps, &highlight_terms)));
                seq += 1;
            }
        }
    }

    for hit in hits {
        if matched_app_paths.contains(&normalize_cmp_path(&hit.path)) {
            continue;
        }
        let score = if hit.matched_by == "path" { 62 } else { 79 };
        ranked.push((score, seq, hit_to_row(hit, &highlight_terms)));
        seq += 1;
    }

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut out = Vec::with_capacity(MAX_RESULTS);
    if let Some(calc) = calc_row {
        out.push(calc);
    }
    for (_, _, row) in ranked {
        if out.len() >= MAX_RESULTS {
            break;
        }
        out.push(row);
    }
    out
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

fn build_alias_folder_row(folder_path: &str) -> ResultRow {
    let name = folder_path
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(folder_path)
        .to_string();
    ResultRow {
        id: folder_path.to_string(),
        title: name,
        subtitle: folder_path.to_string(),
        path: Some(folder_path.to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("Folder".to_string()),
        icon_data_uri: None,
        symbol: Some("folder".to_string()),
        snippet: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
    }
}

fn match_web_quicklink(query: &str, is_zh: bool) -> Option<ResultRow> {
    let split = query.find([' ', '\t'])?;
    let keyword = &query[..split];
    if keyword.is_empty() || keyword.len() > 8 || !keyword.is_ascii() {
        return None;
    }
    let payload = query[split + 1..].trim();
    if payload.is_empty()
        || payload.len() > 2048
        || payload.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
    {
        return None;
    }

    let encoded = percent_encode_query(payload);
    let lower_kw = keyword.to_ascii_lowercase();
    let (id, label, url) = match lower_kw.as_str() {
        "g" => (
            "quicklink:google",
            if is_zh {
                "Google 搜索"
            } else {
                "Search Google"
            },
            format!("https://www.google.com/search?q={encoded}"),
        ),
        "gh" => (
            "quicklink:github",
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
                "quicklink:wikipedia",
                if is_zh {
                    "维基百科搜索"
                } else {
                    "Search Wikipedia"
                },
                format!("https://{host}/w/index.php?search={encoded}"),
            )
        }
        "map" => (
            "quicklink:maps",
            if is_zh { "地图搜索" } else { "Search Maps" },
            format!("https://www.google.com/maps/search/?api=1&query={encoded}"),
        ),
        "bd" => (
            "quicklink:baidu",
            if is_zh {
                "百度搜索"
            } else {
                "Search Baidu"
            },
            format!("https://www.baidu.com/s?wd={encoded}"),
        ),
        _ => return None,
    };

    let title = format!("{label}: {payload}");
    let prefix_utf16 = format!("{label}: ").encode_utf16().count();
    let payload_utf16 = payload.encode_utf16().count();

    Some(ResultRow {
        id: id.to_string(),
        title,
        subtitle: url.clone(),
        path: Some(url),
        kind: ResultKind::WebQuicklink,
        availability: None,
        category_badge: Some("Web".to_string()),
        icon_data_uri: None,
        symbol: Some("globe".to_string()),
        snippet: None,
        has_preview: false,
        highlight_ranges: vec![(prefix_utf16, prefix_utf16 + payload_utf16)],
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
    english: &'static str,
    chinese: &'static str,
    symbol: &'static str,
    aliases: &'static [&'static str],
}

const SYSTEM_ACTIONS: &[SystemActionSpec] = &[
    SystemActionSpec {
        id: "system:lock",
        english: "Lock Screen",
        chinese: "锁定屏幕",
        symbol: "lock",
        aliases: &["lock", "lock screen", "锁屏", "锁定屏幕", "suoping"],
    },
    SystemActionSpec {
        id: "system:sleep",
        english: "Sleep",
        chinese: "睡眠",
        symbol: "moon",
        aliases: &["sleep", "休眠", "睡眠", "xiumian", "shuimian"],
    },
    SystemActionSpec {
        id: "system:empty_trash",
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
        english: "Mute Audio",
        chinese: "静音",
        symbol: "volume-x",
        aliases: &["mute", "mute audio", "静音", "jingyin"],
    },
    SystemActionSpec {
        id: "system:unmute",
        english: "Unmute Audio",
        chinese: "取消静音",
        symbol: "volume-2",
        aliases: &["unmute", "unmute audio", "取消静音", "quxiaojingyin"],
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
                    format!("系统操作 · {}", spec.english),
                )
            } else {
                (
                    spec.english.to_string(),
                    format!("System Action · {}", spec.chinese),
                )
            };
            let highlight_ranges = compute_highlight_ranges(&title, &query_terms);
            out.push((
                ResultRow {
                    id: spec.id.to_string(),
                    title,
                    subtitle,
                    path: Some(spec.id.to_string()),
                    kind: ResultKind::SystemAction,
                    availability: None,
                    category_badge: Some("System".to_string()),
                    icon_data_uri: None,
                    symbol: Some(spec.symbol.to_string()),
                    snippet: None,
                    has_preview: false,
                    highlight_ranges,
                },
                best,
            ));
        }
    }
    out
}

#[derive(Debug, Default)]
struct ParsedFileQuery {
    words: String,
    kinds: Vec<String>,
    paths: Vec<String>,
    extensions: Vec<String>,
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
            } else {
                words.push(token);
            }
        }
        parsed.words = words.join(" ");
        parsed
    }

    fn is_filtered(&self) -> bool {
        !self.kinds.is_empty() || !self.paths.is_empty() || !self.extensions.is_empty()
    }

    fn single_kind(&self) -> Option<&str> {
        let first = self.kinds.first()?;
        if self.kinds.iter().all(|k| k == first) {
            Some(first.as_str())
        } else {
            None
        }
    }

    fn engine_query(&self) -> String {
        let mut tokens: Vec<String> = self.paths.iter().map(|p| format_engine_path(p)).collect();
        tokens.extend(self.kinds.iter().map(|k| format!("kind:{k}")));
        tokens.extend(self.extensions.iter().cloned());
        if !self.words.is_empty() {
            tokens.push(self.words.clone());
        }
        tokens.join(" ")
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
) -> ResultRow {
    let icon_data_uri = entry.icon_data_uri.clone().or_else(|| apps.icon_for(entry));
    let highlight_ranges = compute_highlight_ranges(&entry.name, highlight_terms);
    ResultRow {
        id: entry.id.clone(),
        title: entry.name.clone(),
        subtitle: entry.subtitle.clone(),
        path: Some(entry.launch_path.to_string_lossy().into_owned()),
        kind: ResultKind::App,
        availability: Some("local".to_string()),
        category_badge: Some("App".to_string()),
        icon_data_uri,
        symbol: Some("app".to_string()),
        snippet: None,
        has_preview: false,
        highlight_ranges,
    }
}

fn hit_to_row(hit: Hit, highlight_terms: &[String]) -> ResultRow {
    let is_dir = hit.kind == "directory";
    let category_badge = if is_dir {
        Some("Folder".to_string())
    } else if let Some(ext) = extension_of(&hit.name).or_else(|| extension_of(&hit.path)) {
        Some(ext.to_ascii_uppercase())
    } else {
        Some("File".to_string())
    };
    let symbol = symbol_for_hit(&hit.name, &hit.path, is_dir).to_string();
    let has_preview =
        hit.availability != "placeholder" && hit.snippet.as_ref().is_some_and(|s| !s.is_empty());
    let subtitle = parent_display(&hit.path);
    let highlight_ranges = compute_highlight_ranges(&hit.name, highlight_terms);

    ResultRow {
        id: hit.path.clone(),
        title: hit.name,
        subtitle,
        path: Some(hit.path),
        kind: ResultKind::File,
        availability: Some(hit.availability),
        category_badge,
        icon_data_uri: None,
        symbol: Some(symbol),
        snippet: hit.snippet,
        has_preview,
        highlight_ranges,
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
    for term in terms.iter().take(16) {
        let needle: Vec<char> = term.chars().flat_map(|c| c.to_lowercase()).collect();
        if needle.is_empty() || needle.len() > lower_chars.len() {
            continue;
        }
        let mut i = 0usize;
        while i + needle.len() <= lower_chars.len() {
            if lower_chars[i..i + needle.len()] == needle[..] {
                ranges.push((utf16_offsets[i], utf16_offsets[i + needle.len()]));
                i += needle.len();
            } else {
                i += 1;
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

fn normalize_cmp_path(path: &str) -> String {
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
}
