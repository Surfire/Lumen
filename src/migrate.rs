//! Cross-platform migration importer & config bundle serializer for Lumen.
//!
//! Supports zero-runtime static parsing of:
//! - Alfred `.alfredsnippets` ZIP archives & snippet JSON directories
//! - Alfred custom Web Searches (XML plist / JSON)
//! - Raycast exported Snippets JSON, Quicklinks JSON, and `@raycast.schemaVersion 1` Script Commands
//! - Portable Lumen Config Bundles (`lumen-config-bundle-v1`, strictly excluding secrets and indexes)

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::Path,
};

pub const BUNDLE_SCHEMA_VERSION: u32 = 1;
const MAX_IMPORT_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 2000;
const MAX_SINGLE_ENTRY_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MigratedSnippet {
    pub title: String,
    pub keyword: String,
    pub content: String,
    pub pinned: bool,
    pub auto_expand: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MigratedQuicklink {
    pub name: String,
    pub keyword: String,
    pub url_template: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MigratedFolderAlias {
    pub alias: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MigratedScript {
    pub name: String,
    pub keyword: String,
    pub filename: String,
    pub content: String,
    pub description: String,
    pub mode: String,
    pub needs_argument: bool,
    pub argument_placeholder: String,
    pub source: String,
}

/// Portable, secret-free cross-platform Lumen configuration bundle.
/// Never stores API keys, Keychain/DPAPI secrets, or local file indexes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LumenConfigBundle {
    pub schema_version: u32,
    pub source: String,
    pub snippets: Vec<MigratedSnippet>,
    pub quicklinks: Vec<MigratedQuicklink>,
    pub folder_aliases: Vec<MigratedFolderAlias>,
    pub scripts: Vec<MigratedScript>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keybindings_macos: std::collections::BTreeMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keybindings_windows: std::collections::BTreeMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl Default for LumenConfigBundle {
    fn default() -> Self {
        Self {
            schema_version: BUNDLE_SCHEMA_VERSION,
            source: "lumen".to_string(),
            snippets: Vec::new(),
            quicklinks: Vec::new(),
            folder_aliases: Vec::new(),
            scripts: Vec::new(),
            keybindings_macos: std::collections::BTreeMap::new(),
            keybindings_windows: std::collections::BTreeMap::new(),
            warnings: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub source: String,
    pub snippets: usize,
    pub quicklinks: usize,
    pub folder_aliases: usize,
    pub scripts: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
}

impl LumenConfigBundle {
    /// Deduplicates items in-place and returns counts of retained vs skipped duplicates.
    pub fn dedupe(&mut self) -> ImportSummary {
        let mut skipped = 0usize;

        let mut seen_snippets = HashSet::new();
        self.snippets.retain(|s| {
            let key = (
                s.keyword.trim().to_ascii_lowercase(),
                s.content.trim().to_string(),
            );
            if s.content.trim().is_empty() || !seen_snippets.insert(key) {
                skipped += 1;
                false
            } else {
                true
            }
        });

        let mut seen_links = HashSet::new();
        self.quicklinks.retain(|q| {
            let key = (
                q.keyword.trim().to_ascii_lowercase(),
                q.url_template.trim().to_string(),
            );
            if q.url_template.trim().is_empty() || !seen_links.insert(key) {
                skipped += 1;
                false
            } else {
                true
            }
        });

        let mut seen_aliases = HashSet::new();
        self.folder_aliases.retain(|a| {
            let key = a.alias.trim().to_ascii_lowercase();
            if key.is_empty() || a.path.trim().is_empty() || !seen_aliases.insert(key) {
                skipped += 1;
                false
            } else {
                true
            }
        });

        let mut seen_scripts = HashSet::new();
        self.scripts.retain(|sc| {
            let key = sc.filename.trim().to_ascii_lowercase();
            if key.is_empty() || sc.content.trim().is_empty() || !seen_scripts.insert(key) {
                skipped += 1;
                false
            } else {
                true
            }
        });

        ImportSummary {
            source: self.source.clone(),
            snippets: self.snippets.len(),
            quicklinks: self.quicklinks.len(),
            folder_aliases: self.folder_aliases.len(),
            scripts: self.scripts.len(),
            skipped,
            warnings: self.warnings.clone(),
        }
    }

    pub fn to_pretty_json(&self) -> Result<String> {
        let mut clean = self.clone();
        clean.schema_version = BUNDLE_SCHEMA_VERSION;
        Ok(serde_json::to_string_pretty(&clean)?)
    }
}

/// Normalizes Alfred/Raycast dynamic snippet variables to Lumen `{{var}}` syntax.
pub fn normalize_snippet_placeholders(raw: &str) -> String {
    let mut out = raw.to_string();
    // Convert single-brace variables while preserving existing Lumen double-brace variables.
    for (needle, replacement) in [
        ("{date}", "{{date}}"),
        ("{date:short}", "{{date}}"),
        ("{date:medium}", "{{date}}"),
        ("{date:long}", "{{date}}"),
        ("{time}", "{{time}}"),
        ("{time:short}", "{{time}}"),
        ("{datetime}", "{{datetime}}"),
        ("{clipboard}", "{{clipboard}}"),
        ("{cursor}", ""),
        ("$|$", "{{cursor}}"),
    ] {
        // Avoid doubling `{{date}}` into `{{{date}}}` by temporarily shielding double braces.
        let shielded = out
            .replace("{{date}}", "\x01DATE\x01")
            .replace("{{time}}", "\x01TIME\x01")
            .replace("{{datetime}}", "\x01DATETIME\x01")
            .replace("{{clipboard}}", "\x01CLIPBOARD\x01")
            .replace("{{cursor}}", "\x01CURSOR\x01");
        out = shielded
            .replace(needle, replacement)
            .replace("\x01DATE\x01", "{{date}}")
            .replace("\x01TIME\x01", "{{time}}")
            .replace("\x01DATETIME\x01", "{{datetime}}")
            .replace("\x01CLIPBOARD\x01", "{{clipboard}}")
            .replace("\x01CURSOR\x01", "{{cursor}}");
    }
    out
}

/// Normalizes Raycast `{argument}` / `{argument name="..."}` URL tokens to Lumen `{query}`.
pub fn normalize_quicklink_url(raw: &str) -> String {
    let mut out = raw.trim().to_string();
    while let Some(start) = out.find("{argument") {
        if let Some(rel_end) = out[start..].find('}') {
            out.replace_range(start..=start + rel_end, "{query}");
        } else {
            break;
        }
    }
    out
}

fn sanitize_script_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("imported-script.sh");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        "imported-script.sh".to_string()
    } else {
        cleaned
    }
}

fn derive_keyword(explicit: &str, fallback_title: &str) -> String {
    let trimmed = explicit.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    fallback_title
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Auto-detects and imports Alfred `.alfredsnippets`, Alfred Web Searches,
/// Raycast Snippets / Quicklinks / Script Commands, or a Lumen Config Bundle.
pub fn import_auto(path: &Path) -> Result<LumenConfigBundle> {
    let meta = fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    if meta.is_dir() {
        return import_directory(path);
    }
    if meta.len() > MAX_IMPORT_FILE_BYTES {
        bail!(
            "import file exceeds {} MiB safety limit",
            MAX_IMPORT_FILE_BYTES / (1024 * 1024)
        );
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "alfredsnippets" || ext == "zip" {
        return import_alfred_snippets_zip(path);
    }

    let text = fs::read_to_string(path)
        .with_context(|| format!("import file is not UTF-8 text: {}", path.display()))?;

    if let Some(script) = parse_raycast_script_command(
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script.sh"),
        &text,
    ) {
        let mut bundle = LumenConfigBundle {
            source: "raycast-script".to_string(),
            ..Default::default()
        };
        bundle.scripts.push(script);
        return Ok(bundle);
    }

    if ext == "plist" || text.trim_start().starts_with("<?xml") || text.contains("<plist") {
        return import_alfred_web_searches_plist(&text);
    }

    import_json_text(&text)
}

fn import_directory(dir: &Path) -> Result<LumenConfigBundle> {
    let mut combined = LumenConfigBundle {
        source: "directory".to_string(),
        ..Default::default()
    };
    let mut count = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match fs::read_dir(&current) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(p);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            count += 1;
            if count > MAX_ARCHIVE_ENTRIES {
                combined
                    .warnings
                    .push("Stopped scanning directory at safety entry cap.".into());
                break;
            }
            if let Ok(sub) = import_auto(&p) {
                combined.snippets.extend(sub.snippets);
                combined.quicklinks.extend(sub.quicklinks);
                combined.folder_aliases.extend(sub.folder_aliases);
                combined.scripts.extend(sub.scripts);
                combined.warnings.extend(sub.warnings);
            }
        }
    }
    if combined.snippets.is_empty()
        && combined.quicklinks.is_empty()
        && combined.folder_aliases.is_empty()
        && combined.scripts.is_empty()
    {
        bail!("no supported Alfred, Raycast, or Lumen items found in directory");
    }
    let _ = combined.dedupe();
    Ok(combined)
}

/// Parses an `.alfredsnippets` ZIP archive (JSON files inside, optional collection prefix/suffix).
pub fn import_alfred_snippets_zip(path: &Path) -> Result<LumenConfigBundle> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).context("invalid .alfredsnippets ZIP archive")?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        bail!("archive contains too many entries (>{MAX_ARCHIVE_ENTRIES})");
    }

    let mut bundle = LumenConfigBundle {
        source: "alfred".to_string(),
        ..Default::default()
    };
    let mut prefix = String::new();
    let mut suffix = String::new();

    // First pass: look for optional info.plist collection prefix/suffix.
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() || entry.size() as usize > MAX_SINGLE_ENTRY_BYTES {
            continue;
        }
        let name = entry.name()?.to_ascii_lowercase();
        if name == "info.plist" || name.ends_with("/info.plist") {
            let mut xml = String::new();
            if entry.read_to_string(&mut xml).is_ok() {
                let (p, s) = parse_alfred_collection_plist(&xml);
                prefix = p;
                suffix = s;
            }
            break;
        }
    }

    // Second pass: read every *.json snippet.
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() || entry.size() as usize > MAX_SINGLE_ENTRY_BYTES {
            continue;
        }
        if !entry.name()?.to_ascii_lowercase().ends_with(".json") {
            continue;
        }
        let mut raw = String::new();
        if entry.read_to_string(&mut raw).is_err() {
            continue;
        }
        if let Some(mut snip) = parse_alfred_snippet_json(&raw) {
            if !snip.keyword.is_empty() && (!prefix.is_empty() || !suffix.is_empty()) {
                snip.keyword = format!("{prefix}{}{suffix}", snip.keyword);
            }
            bundle.snippets.push(snip);
        }
    }

    if bundle.snippets.is_empty() {
        bail!("no Alfred snippets found inside archive");
    }
    let _ = bundle.dedupe();
    Ok(bundle)
}

fn parse_alfred_collection_plist(xml: &str) -> (String, String) {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut current_tag = String::new();
    let mut current_key = String::new();
    let mut prefix = String::new();
    let mut suffix = String::new();
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                current_tag = e.name().as_ref().to_owned();
            }
            Ok(quick_xml::events::Event::End(_)) => {
                current_tag.clear();
            }
            Ok(quick_xml::events::Event::Text(e)) => {
                let text = e.xml10_content().into_owned();
                if current_tag == "key" {
                    current_key = text;
                } else if current_tag == "string" {
                    match current_key.as_str() {
                        "snippetkeywordprefix" => prefix = text,
                        "snippetkeywordsuffix" => suffix = text,
                        _ => {}
                    }
                    current_key.clear();
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    (prefix, suffix)
}

#[derive(Deserialize)]
struct AlfredSnippetWrapper {
    alfredsnippet: AlfredSnippetBody,
}

#[derive(Deserialize)]
struct AlfredSnippetBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    keyword: String,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    dontautoexpand: bool,
}

fn parse_alfred_snippet_json(raw: &str) -> Option<MigratedSnippet> {
    let parsed: AlfredSnippetWrapper = serde_json::from_str(raw).ok()?;
    let body = parsed.alfredsnippet;
    let content = normalize_snippet_placeholders(&body.snippet);
    if content.trim().is_empty() {
        return None;
    }
    let title = if body.name.trim().is_empty() {
        content
            .lines()
            .next()
            .unwrap_or("Snippet")
            .trim()
            .to_string()
    } else {
        body.name.trim().to_string()
    };
    let keyword = body.keyword.trim().to_string();
    let auto_expand = !keyword.is_empty() && !body.dontautoexpand;
    Some(MigratedSnippet {
        title,
        keyword,
        content,
        pinned: false,
        auto_expand,
    })
}

/// Parses Alfred Custom Web Searches from XML plist (`customSites` dictionary).
pub fn import_alfred_web_searches_plist(xml: &str) -> Result<LumenConfigBundle> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut bundle = LumenConfigBundle {
        source: "alfred-web-searches".to_string(),
        ..Default::default()
    };
    let mut tag = String::new();
    let mut key = String::new();
    let mut cur_title = String::new();
    let mut cur_keyword = String::new();
    let mut cur_url = String::new();
    let mut dict_depth = 0usize;

    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                tag = e.name().as_ref().to_owned();
                if tag == "dict" {
                    dict_depth += 1;
                    if dict_depth >= 2 {
                        cur_title.clear();
                        cur_keyword.clear();
                        cur_url.clear();
                    }
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                if e.name().as_ref() == "dict" {
                    if !cur_url.trim().is_empty() {
                        let url_template = normalize_quicklink_url(&cur_url);
                        let name = if cur_title.trim().is_empty() {
                            cur_keyword.trim().to_string()
                        } else {
                            cur_title.trim().to_string()
                        };
                        let keyword = derive_keyword(&cur_keyword, &name);
                        bundle.quicklinks.push(MigratedQuicklink {
                            name,
                            keyword,
                            url_template,
                        });
                        cur_title.clear();
                        cur_keyword.clear();
                        cur_url.clear();
                    }
                    dict_depth = dict_depth.saturating_sub(1);
                }
                tag.clear();
            }
            Ok(quick_xml::events::Event::Text(e)) => {
                let text = e.xml10_content().into_owned();
                if tag == "key" {
                    key = text;
                } else if tag == "string" {
                    match key.as_str() {
                        "text" | "title" | "name" => cur_title = text,
                        "keyword" => cur_keyword = text,
                        "url" => cur_url = text,
                        _ => {}
                    }
                    key.clear();
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(err) => bail!("invalid XML plist: {err}"),
            _ => {}
        }
    }

    if bundle.quicklinks.is_empty() {
        bail!("no Alfred custom web searches found in plist");
    }
    let _ = bundle.dedupe();
    Ok(bundle)
}

/// Parses Lumen Config Bundle JSON, Raycast Snippets JSON, Raycast Quicklinks JSON, or Alfred single snippet JSON.
pub fn import_json_text(raw: &str) -> Result<LumenConfigBundle> {
    let val: serde_json::Value = serde_json::from_str(raw).context("invalid JSON")?;

    // 1. Lumen Config Bundle v1
    if val.get("schema_version").is_some()
        && (val.get("snippets").is_some()
            || val.get("quicklinks").is_some()
            || val.get("folder_aliases").is_some()
            || val.get("scripts").is_some())
    {
        let mut bundle: LumenConfigBundle = serde_json::from_value(val)?;
        if bundle.source.trim().is_empty() {
            bundle.source = "lumen-bundle".to_string();
        }
        let _ = bundle.dedupe();
        return Ok(bundle);
    }

    // 2. Single Alfred snippet JSON
    if val.get("alfredsnippet").is_some()
        && let Some(snip) = parse_alfred_snippet_json(raw)
    {
        let mut bundle = LumenConfigBundle {
            source: "alfred".to_string(),
            ..Default::default()
        };
        bundle.snippets.push(snip);
        return Ok(bundle);
    }

    // 3. Raycast exported array of Snippets (`name`, `text`, `keyword`) or Quicklinks (`name`, `link`)
    if let Some(arr) = val.as_array() {
        let mut bundle = LumenConfigBundle {
            source: "raycast".to_string(),
            ..Default::default()
        };
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            if let Some(text) = obj.get("text").and_then(|v| v.as_str()) {
                let content = normalize_snippet_placeholders(text);
                if content.trim().is_empty() {
                    continue;
                }
                let name = obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let keyword = obj
                    .get("keyword")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let auto_expand = obj
                    .get("auto_expand")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(!keyword.is_empty());
                bundle.snippets.push(MigratedSnippet {
                    title: if name.is_empty() {
                        content
                            .lines()
                            .next()
                            .unwrap_or("Snippet")
                            .trim()
                            .to_string()
                    } else {
                        name
                    },
                    keyword,
                    content,
                    pinned: false,
                    auto_expand,
                });
            } else if let Some(link) = obj
                .get("link")
                .or_else(|| obj.get("url"))
                .and_then(|v| v.as_str())
            {
                let url_template = normalize_quicklink_url(link);
                if url_template.is_empty() {
                    continue;
                }
                let name = obj
                    .get("name")
                    .or_else(|| obj.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Quicklink")
                    .trim()
                    .to_string();
                let keyword = derive_keyword(
                    obj.get("keyword")
                        .or_else(|| obj.get("alias"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                    &name,
                );
                bundle.quicklinks.push(MigratedQuicklink {
                    name,
                    keyword,
                    url_template,
                });
            }
        }
        if !bundle.snippets.is_empty() || !bundle.quicklinks.is_empty() {
            let _ = bundle.dedupe();
            return Ok(bundle);
        }
    }

    bail!(
        "unrecognized JSON format (expected Lumen bundle, Raycast snippets/quicklinks, or Alfred snippet)"
    )
}

/// Parses a Raycast Script Command (`# @raycast.schemaVersion 1`) statically without executing it.
pub fn parse_raycast_script_command(filename: &str, content: &str) -> Option<MigratedScript> {
    let mut schema_version: Option<String> = None;
    let mut title = String::new();
    let mut mode = "fullOutput".to_string();
    let mut description = String::new();
    let mut needs_argument = false;
    let mut argument_placeholder = String::new();

    for line in content.lines().take(60) {
        let trimmed = line.trim();
        let meta = trimmed
            .strip_prefix('#')
            .or_else(|| trimmed.strip_prefix("//"))
            .map(str::trim)
            .and_then(|s| s.strip_prefix("@raycast."));
        let Some(meta) = meta else {
            continue;
        };
        let mut parts = meta.splitn(2, char::is_whitespace);
        let key = parts.next().unwrap_or("").trim();
        let val = parts.next().unwrap_or("").trim();
        match key {
            "schemaVersion" => schema_version = Some(val.to_string()),
            "title" => title = val.to_string(),
            "mode" => mode = val.to_string(),
            "description" => description = val.to_string(),
            "argument1" => {
                needs_argument = true;
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(val)
                    && let Some(ph) = v.get("placeholder").and_then(|x| x.as_str())
                {
                    argument_placeholder = ph.to_string();
                }
            }
            _ => {}
        }
    }

    if schema_version.as_deref() != Some("1") || title.is_empty() {
        return None;
    }

    let safe_name = sanitize_script_filename(filename);
    let keyword = derive_keyword("", &title);
    Some(MigratedScript {
        name: title,
        keyword,
        filename: safe_name,
        content: content.to_string(),
        description,
        mode,
        needs_argument,
        argument_placeholder,
        source: "raycast".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn normalizes_alfred_and_raycast_placeholders_without_double_wrapping() {
        assert_eq!(
            normalize_snippet_placeholders("Today {date} at {time} -> {clipboard}{cursor}"),
            "Today {{date}} at {{time}} -> {{clipboard}}"
        );
        assert_eq!(
            normalize_snippet_placeholders("Already {{date}} and {date:short}"),
            "Already {{date}} and {{date}}"
        );
        assert_eq!(
            normalize_quicklink_url("https://github.com/search?q={argument name=\"Query\"}"),
            "https://github.com/search?q={query}"
        );
    }

    #[test]
    fn imports_alfredsnippets_zip_with_collection_prefix() {
        let dir = std::env::temp_dir().join(format!("lumen-migrate-alfred-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("work.alfredsnippets");
        let f = File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("info.plist", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <plist version="1.0"><dict>
              <key>snippetkeywordprefix</key><string>!</string>
              <key>snippetkeywordsuffix</key><string></string>
            </dict></plist>"#,
        )
        .unwrap();
        zip.start_file("Daily [1234].json", opts).unwrap();
        zip.write_all(
            br#"{"alfredsnippet":{"uid":"1234","name":"Daily Standup","keyword":"daily","snippet":"Date: {date}\nNotes: {clipboard}"}}"#,
        )
        .unwrap();
        zip.finish().unwrap();

        let bundle = import_auto(&zip_path).unwrap();
        assert_eq!(bundle.source, "alfred");
        assert_eq!(bundle.snippets.len(), 1);
        assert_eq!(bundle.snippets[0].title, "Daily Standup");
        assert_eq!(bundle.snippets[0].keyword, "!daily");
        assert_eq!(
            bundle.snippets[0].content,
            "Date: {{date}}\nNotes: {{clipboard}}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn imports_raycast_snippets_quicklinks_and_script_commands() {
        let snips_json = r#"[
            {"name":"Email Sig","keyword":"sig","text":"Best,\nAlice ({date})"},
            {"name":"Email Sig Dup","keyword":"sig","text":"Best,\nAlice ({date})"}
        ]"#;
        let b1 = import_json_text(snips_json).unwrap();
        assert_eq!(b1.snippets.len(), 1);
        assert_eq!(b1.snippets[0].content, "Best,\nAlice ({{date}})");

        let links_json = r#"[
            {"name":"Crates.io","link":"https://crates.io/search?q={argument name=\"Crate\"}","alias":"crate"}
        ]"#;
        let b2 = import_json_text(links_json).unwrap();
        assert_eq!(b2.quicklinks.len(), 1);
        assert_eq!(b2.quicklinks[0].keyword, "crate");
        assert_eq!(
            b2.quicklinks[0].url_template,
            "https://crates.io/search?q={query}"
        );

        let script_src = "#!/bin/bash\n# @raycast.schemaVersion 1\n# @raycast.title Flush DNS\n# @raycast.mode compact\n# @raycast.argument1 { \"type\": \"text\", \"placeholder\": \"Domain\" }\necho ok\n";
        let sc = parse_raycast_script_command("flush-dns.sh", script_src).unwrap();
        assert_eq!(sc.name, "Flush DNS");
        assert_eq!(sc.mode, "compact");
        assert!(sc.needs_argument);
        assert_eq!(sc.argument_placeholder, "Domain");
    }

    #[test]
    fn imports_alfred_web_searches_plist_and_roundtrips_lumen_bundle() {
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict><key>customSites</key><dict>
          <key>ABC</key><dict>
            <key>keyword</key><string>mdn</string>
            <key>text</key><string>Search MDN</string>
            <key>url</key><string>https://developer.mozilla.org/search?q={query}</string>
          </dict>
        </dict></dict></plist>"#;
        let mut bundle = import_alfred_web_searches_plist(plist).unwrap();
        assert_eq!(bundle.quicklinks.len(), 1);
        assert_eq!(bundle.quicklinks[0].keyword, "mdn");
        bundle.folder_aliases.push(MigratedFolderAlias {
            alias: "proj".to_string(),
            path: "/Users/demo/Projects".to_string(),
        });
        let serialized = bundle.to_pretty_json().unwrap();
        let reloaded = import_json_text(&serialized).unwrap();
        assert_eq!(reloaded.quicklinks, bundle.quicklinks);
        assert_eq!(reloaded.folder_aliases, bundle.folder_aliases);
    }
}
