use crate::{
    Hit, Mode, Result, document_stamp_sql, fts_phrase, name_fast, norm, pinyin,
    read_document_stamp, row_hit, short_snippet, short_snippet_at,
};
use rusqlite::{Connection, params};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NumRange<T> {
    pub min: Option<T>,
    pub max: Option<T>,
}

impl<T: Ord + Copy> NumRange<T> {
    fn intersect(self, other: Self) -> (Self, bool) {
        let min = match (self.min, other.min) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let max = match (self.max, other.max) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let conflicting = matches!((min, max), (Some(lo), Some(hi)) if lo > hi);
        (Self { min, max }, conflicting)
    }

    #[inline]
    pub(super) fn matches(self, value: T) -> bool {
        self.min.is_none_or(|lo| value >= lo) && self.max.is_none_or(|hi| value <= hi)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Terms {
    pub words: Vec<String>,
    pub suffix: Option<String>,
    pub kind: Option<Kind>,
    pub paths: Vec<String>,
    pub modified: Option<NumRange<i64>>,
    pub size: Option<NumRange<u64>>,
    pub sort: lumen_domain::SearchSort,
    pub conflicting: bool,
    quoted: bool,
}

impl Terms {
    /// The single unquoted token path retains its existing ranking and fast indexes.
    pub(super) fn parse(query: &str) -> Option<Self> {
        let now_epoch = current_unix_secs();
        Self::parse_at(query, now_epoch)
    }

    pub(super) fn parse_at(query: &str, now_epoch: i64) -> Option<Self> {
        if !query
            .chars()
            .any(|c| c.is_whitespace() || quote(c) || c == '/' || (cfg!(windows) && c == '\\'))
            && explicit_extension(query).is_none()
            && Kind::parse(query).is_none()
            && path_prefix(query).is_none()
            && parse_modified_filter_at(query, now_epoch).is_none()
            && parse_size_filter(query).is_none()
            && lumen_domain::SearchSort::parse_token(query).is_none()
            && pinyin::legacy(query).is_none()
        {
            return None;
        }
        let mut terms = Self::default();
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut push = |current: &mut String, quoted| {
            if !current.trim().is_empty() {
                tokens.push((std::mem::take(current), quoted));
            } else {
                current.clear();
            }
        };
        let mut in_quote = false;
        let mut chars = query.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && chars
                    .peek()
                    .is_some_and(|&next| quote(next) || next == '\\')
            {
                current.push(chars.next().unwrap());
            } else if quote(c) {
                push(&mut current, in_quote);
                in_quote = !in_quote;
                terms.quoted = true;
            } else if c.is_whitespace() && !in_quote {
                push(&mut current, false);
            } else {
                current.push(c);
            }
        }
        // During typing, an opening quote treats the remaining input as a phrase.
        push(&mut current, in_quote);
        // Bare extensions are shorthand only alongside a search term. In
        // particular `json` must search names/text, not list every JSON file.
        let has_search_word = tokens.iter().any(|(word, quoted)| {
            *quoted
                || (Kind::parse(word).is_none()
                    && path_prefix(word).is_none()
                    && parse_modified_filter_at(word, now_epoch).is_none()
                    && parse_size_filter(word).is_none()
                    && lumen_domain::SearchSort::parse_token(word).is_none()
                    && explicit_extension(word).is_none()
                    && !common_extension(word))
        });
        for (word, quoted) in tokens {
            if !quoted && let Some(kind) = Kind::parse(&word) {
                terms.conflicting |= terms.kind.replace(kind).is_some_and(|prior| prior != kind);
                continue;
            }
            if !quoted && let Some(path) = path_prefix(&word) {
                terms.paths.push(path);
                continue;
            }
            if !quoted && let Some(range) = parse_modified_filter_at(&word, now_epoch) {
                if let Some(prev) = terms.modified {
                    let (merged, conflict) = prev.intersect(range);
                    terms.modified = Some(merged);
                    terms.conflicting |= conflict;
                } else {
                    terms.modified = Some(range);
                }
                continue;
            }
            if !quoted && let Some(range) = parse_size_filter(&word) {
                if let Some(prev) = terms.size {
                    let (merged, conflict) = prev.intersect(range);
                    terms.size = Some(merged);
                    terms.conflicting |= conflict;
                } else {
                    terms.size = Some(range);
                }
                continue;
            }
            if !quoted && let Some(sort) = lumen_domain::SearchSort::parse_token(&word) {
                terms.sort = sort;
                continue;
            }
            let ext = if quoted {
                None
            } else {
                explicit_extension(&word).or_else(|| {
                    (has_search_word && common_extension(&word)).then_some(word.as_str())
                })
            };
            if let Some(ext) = ext {
                let suffix = format!(".{}", ext.to_ascii_lowercase());
                if let Some(previous) = &terms.suffix {
                    terms.conflicting |= previous != &suffix;
                } else {
                    terms.suffix = Some(suffix);
                }
            } else if !terms.words.contains(&word) {
                terms.words.push(word);
            }
        }
        Some(terms)
    }

    pub(crate) fn is_quoted(&self) -> bool {
        self.quoted
    }

    pub(super) fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.suffix.is_none()
            && self.kind.is_none()
            && self.paths.is_empty()
            && self.modified.is_none()
            && self.size.is_none()
            && !self.sort.is_explicit()
    }

    pub(super) fn permits_semantic(&self) -> bool {
        self.suffix.is_none()
            && self.kind.is_none()
            && self.paths.is_empty()
            && self.modified.is_none()
            && self.size.is_none()
            && !self.sort.is_explicit()
            && !self.quoted
    }

    #[cfg(test)]
    fn filters(&self) -> String {
        self.filters_sql_with_caps(cfg!(windows), true, true)
    }

    fn filters_for_conn(&self, conn: &Connection, windows_sep: bool) -> Result<String> {
        let has_mtime = self.modified.is_none() || name_fast::has_mtime(conn)?;
        let has_size = self.size.is_none() || name_fast::has_item_size(conn)?;
        Ok(self.filters_sql_with_caps(windows_sep, has_mtime, has_size))
    }

    fn filters_sql_with_caps(
        &self,
        windows_sep: bool,
        has_mtime: bool,
        has_item_size: bool,
    ) -> String {
        let mut sql = self.kind.map_or_else(String::new, Kind::sql_filter);
        if !self.paths.is_empty() {
            if windows_sep {
                sql.push_str(
                    " AND NOT EXISTS (SELECT 1 FROM json_each(?5) p WHERE
                    instr(replace(i.searchable_path,'/','\\'),replace(p.value,'/','\\'))<>1 OR
                    (substr(p.value,-1) NOT IN ('/','\\')
                     AND replace(i.searchable_path,'/','\\')<>replace(p.value,'/','\\')
                     AND substr(i.searchable_path,length(p.value)+1,1) NOT IN ('/','\\')))",
                );
            } else {
                sql.push_str(
                    " AND NOT EXISTS (SELECT 1 FROM json_each(?5) p WHERE
                    instr(i.searchable_path,p.value)<>1 OR
                    (substr(p.value,-1) NOT IN ('/','\\') AND i.searchable_path<>p.value
                     AND substr(i.searchable_path,length(p.value)+1,1) NOT IN ('/','\\')))",
                );
            }
        }
        if let Some(modified) = self.modified {
            if has_mtime {
                sql.push_str(" AND i.mtime>0");
                if let Some(lo) = modified.min {
                    sql.push_str(&format!(" AND i.mtime>={lo}"));
                }
                if let Some(hi) = modified.max {
                    sql.push_str(&format!(" AND i.mtime<={hi}"));
                }
            } else {
                sql.push_str(" AND 0");
            }
        }
        if let Some(size) = self.size {
            if has_item_size {
                sql.push_str(
                    " AND i.kind='file' AND EXISTS (SELECT 1 FROM item_size s WHERE s.id=i.id",
                );
                if let Some(lo) = size.min {
                    let lo_i = i64::try_from(lo).unwrap_or(i64::MAX);
                    sql.push_str(&format!(" AND s.bytes>={lo_i}"));
                }
                if let Some(hi) = size.max {
                    let hi_i = i64::try_from(hi).unwrap_or(i64::MAX);
                    sql.push_str(&format!(" AND s.bytes<={hi_i}"));
                }
                sql.push(')');
            } else {
                sql.push_str(" AND 0");
            }
        }
        sql
    }
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Howard Hinnant's civil-to-days formula (UTC midnight epoch seconds).
fn parse_iso_date_epoch(raw: &str) -> Option<i64> {
    let mut parts = raw.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some()
        || !(1970..=2100).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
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
    Some(days * 86_400)
}

pub(super) fn parse_modified_filter_at(word: &str, now_epoch: i64) -> Option<NumRange<i64>> {
    if is_windows_drive_prefix(word) {
        return None;
    }
    let raw = word
        .strip_prefix("modified:")
        .or_else(|| word.strip_prefix("mtime:"))
        .or_else(|| word.strip_prefix("time:"))
        .or_else(|| word.strip_prefix("date:"))
        .or_else(|| word.strip_prefix("mod:"))
        .or_else(|| word.strip_prefix("m:"))?;
    if raw.is_empty() {
        return None;
    }
    let start_of_today = now_epoch.div_euclid(86_400) * 86_400;
    match raw {
        "today" => {
            return Some(NumRange {
                min: Some(start_of_today),
                max: None,
            });
        }
        "yesterday" => {
            return Some(NumRange {
                min: Some(start_of_today - 86_400),
                max: Some(start_of_today - 1),
            });
        }
        "week" => {
            return Some(NumRange {
                min: Some(now_epoch.saturating_sub(7 * 86_400)),
                max: None,
            });
        }
        "month" => {
            return Some(NumRange {
                min: Some(now_epoch.saturating_sub(30 * 86_400)),
                max: None,
            });
        }
        _ => {}
    }
    if let Some((left, right)) = raw.split_once("..") {
        let min = if left.is_empty() {
            None
        } else {
            Some(parse_iso_date_epoch(left)?)
        };
        let max = if right.is_empty() {
            None
        } else {
            Some(parse_iso_date_epoch(right)?.saturating_add(86_399))
        };
        if min.is_none() && max.is_none() {
            return None;
        }
        return Some(NumRange { min, max });
    }
    if let Some(rest) = raw.strip_prefix(">=") {
        return Some(NumRange {
            min: Some(parse_iso_date_epoch(rest)?),
            max: None,
        });
    }
    if let Some(rest) = raw.strip_prefix("<=") {
        return Some(NumRange {
            min: None,
            max: Some(parse_iso_date_epoch(rest)?.saturating_add(86_399)),
        });
    }
    if let Some(rest) = raw.strip_prefix('>') {
        return Some(NumRange {
            min: Some(parse_iso_date_epoch(rest)?.saturating_add(86_400)),
            max: None,
        });
    }
    if let Some(rest) = raw.strip_prefix('<') {
        return Some(NumRange {
            min: None,
            max: Some(parse_iso_date_epoch(rest)?.saturating_sub(1)),
        });
    }
    if let Some(day_start) = parse_iso_date_epoch(raw) {
        return Some(NumRange {
            min: Some(day_start),
            max: Some(day_start.saturating_add(86_399)),
        });
    }
    // Relative window: e.g. 24h, 7d, 2w, 3m, 1y
    let unit = raw.as_bytes().last().copied()?;
    let count: i64 = raw[..raw.len() - 1].parse().ok()?;
    if count <= 0 || count > 10_000 {
        return None;
    }
    let unit_secs: i64 = match unit {
        b'h' => 3_600,
        b'd' => 86_400,
        b'w' => 7 * 86_400,
        b'm' => 30 * 86_400,
        b'y' => 365 * 86_400,
        _ => return None,
    };
    Some(NumRange {
        min: Some(now_epoch.saturating_sub(count.saturating_mul(unit_secs))),
        max: None,
    })
}

fn parse_byte_size(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = &trimmed[..split];
    let unit_str = trimmed[split..].trim();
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

pub(super) fn parse_size_filter(word: &str) -> Option<NumRange<u64>> {
    if is_windows_drive_prefix(word) {
        return None;
    }
    let raw = word
        .strip_prefix("size:")
        .or_else(|| word.strip_prefix("sz:"))
        .or_else(|| word.strip_prefix("s:"))?;
    if raw.is_empty() {
        return None;
    }
    if let Some((left, right)) = raw.split_once("..") {
        let min = if left.is_empty() {
            None
        } else {
            Some(parse_byte_size(left)?)
        };
        let max = if right.is_empty() {
            None
        } else {
            Some(parse_byte_size(right)?)
        };
        if min.is_none() && max.is_none() {
            return None;
        }
        return Some(NumRange { min, max });
    }
    if let Some(rest) = raw.strip_prefix(">=") {
        return Some(NumRange {
            min: Some(parse_byte_size(rest)?),
            max: None,
        });
    }
    if let Some(rest) = raw.strip_prefix("<=") {
        return Some(NumRange {
            min: None,
            max: Some(parse_byte_size(rest)?),
        });
    }
    if let Some(rest) = raw.strip_prefix('>') {
        return Some(NumRange {
            min: Some(parse_byte_size(rest)?.saturating_add(1)),
            max: None,
        });
    }
    if let Some(rest) = raw.strip_prefix('<') {
        let bound = parse_byte_size(rest)?;
        return Some(NumRange {
            min: None,
            max: Some(bound.saturating_sub(1)),
        });
    }
    let exact = parse_byte_size(raw.strip_prefix('=').unwrap_or(raw))?;
    Some(NumRange {
        min: Some(exact),
        max: Some(exact),
    })
}

fn is_windows_drive_prefix(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn path_prefix(word: &str) -> Option<String> {
    path_prefix_with_sep(word, cfg!(windows))
}

fn path_prefix_with_sep(word: &str, windows_sep: bool) -> Option<String> {
    if word.starts_with('/') || (windows_sep && word.starts_with('\\')) {
        #[cfg(target_os = "macos")]
        if !windows_sep
            && ["/tmp", "/var"].iter().any(|alias| {
                word == *alias
                    || word
                        .strip_prefix(alias)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        {
            return Some(format!("/private{word}"));
        }
        return Some(if windows_sep {
            word.replace('/', "\\")
        } else {
            word.to_owned()
        });
    }
    #[cfg(any(windows, test))]
    if windows_sep && is_windows_drive_prefix(word) {
        return Some(word.replace('/', "\\"));
    }
    let relative = if windows_sep {
        word.strip_prefix("~/")
            .or_else(|| word.strip_prefix("~\\"))?
    } else {
        word.strip_prefix("~/")?
    };
    let home = crate::platform::home_env()?;
    let home = crate::absolute(std::path::Path::new(&home)).ok()?;
    let home_norm = norm(home.to_str()?.trim_end_matches(['/', '\\']));
    if windows_sep {
        Some(format!("{home_norm}\\{}", relative.replace('/', "\\")))
    } else {
        Some(format!("{home_norm}/{relative}"))
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    App,
    Folder,
    Doc,
    Image,
    Video,
    Audio,
    Code,
    Archive,
    Other,
}

impl Kind {
    const FILE_KINDS: [Kind; 6] = [
        Self::Doc,
        Self::Image,
        Self::Video,
        Self::Audio,
        Self::Code,
        Self::Archive,
    ];

    fn parse(word: &str) -> Option<Self> {
        Some(match word.strip_prefix("kind:")? {
            "doc" => Self::Doc,
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            "code" => Self::Code,
            "archive" => Self::Archive,
            "folder" => Self::Folder,
            "app" => Self::App,
            _ => return None,
        })
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Doc => &[
                "pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx", "txt", "md", "markdown", "rtf",
                "odt", "ods", "odp", "csv", "tsv", "pages", "numbers", "key", "epub",
            ],
            Self::Image => &[
                "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "svg", "tiff", "tif", "bmp",
                "ico", "raw", "dng", "avif",
            ],
            Self::Video => &[
                "mp4", "mov", "mkv", "avi", "webm", "m4v", "mpeg", "mpg", "wmv",
            ],
            Self::Audio => &[
                "mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff", "aif", "opus", "caf",
            ],
            Self::Code => &[
                "rs", "swift", "py", "js", "ts", "jsx", "tsx", "c", "h", "cpp", "hpp", "m", "mm",
                "go", "rb", "java", "kt", "sh", "zsh", "html", "htm", "css", "scss", "json",
                "yaml", "yml", "xml", "toml", "sql", "php", "lua",
            ],
            Self::Archive => &[
                "zip", "rar", "7z", "gz", "tar", "dmg", "bz2", "xz", "tgz", "pkg",
            ],
            _ => &[],
        }
    }

    pub fn classify(name: &str, directory: bool) -> Self {
        if directory {
            return if name.ends_with(".app") {
                Self::App
            } else {
                Self::Folder
            };
        }
        if let Some((_, extension)) = name.rsplit_once('.') {
            #[cfg(windows)]
            if is_windows_app_extension(extension) {
                return Self::App;
            }
            return Self::FILE_KINDS
                .into_iter()
                .find(|kind| kind.extensions().contains(&extension))
                .unwrap_or(Self::Other);
        }
        Self::Other
    }

    fn sql_filter(self) -> String {
        match self {
            #[cfg(windows)]
            Self::App => " AND ((i.kind='directory' AND i.name GLOB '*.app') OR (i.kind='file' AND (i.name GLOB '*.lnk' OR i.name GLOB '*.exe' OR i.name GLOB '*.appref-ms')))".to_owned(),
            #[cfg(not(windows))]
            Self::App => " AND i.kind='directory' AND i.name GLOB '*.app'".to_owned(),
            Self::Folder => " AND i.kind='directory' AND i.name NOT GLOB '*.app'".to_owned(),
            _ => {
                let tests = self
                    .extensions()
                    .iter()
                    .map(|ext| format!("i.name GLOB '*.{ext}'"))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                format!(" AND i.kind='file' AND ({tests})")
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_windows_app_extension(extension: &str) -> bool {
    extension.eq_ignore_ascii_case("lnk")
        || extension.eq_ignore_ascii_case("exe")
        || extension.eq_ignore_ascii_case("appref-ms")
}

fn quote(c: char) -> bool {
    matches!(c, '"' | '“' | '”')
}

fn explicit_extension(word: &str) -> Option<&str> {
    let ext = word
        .strip_prefix('.')
        .or_else(|| word.strip_prefix("ext:"))?;
    (!ext.is_empty() && ext.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(ext)
}

fn common_extension(word: &str) -> bool {
    matches!(
        word,
        "pdf"
            | "doc"
            | "docx"
            | "ppt"
            | "pptx"
            | "xls"
            | "xlsx"
            | "txt"
            | "md"
            | "markdown"
            | "rtf"
            | "odt"
            | "ods"
            | "odp"
            | "csv"
            | "tsv"
            | "json"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "heic"
            | "svg"
            | "tiff"
            | "tif"
            | "bmp"
            | "mp3"
            | "wav"
            | "m4a"
            | "aac"
            | "flac"
            | "mp4"
            | "mov"
            | "mkv"
            | "avi"
            | "webm"
            | "zip"
            | "rar"
            | "7z"
            | "gz"
            | "tar"
            | "dmg"
    )
}

pub fn allows_semantic(query: &str) -> bool {
    Terms::parse(&norm(query.trim())).is_none_or(|terms| terms.permits_semantic())
}

const SUFFIX_FILTER: &str = "(?2 IS NULL OR (i.kind='file' AND length(i.name)>length(?2)
                             AND substr(i.name,-length(?2))=?2))";

fn push_anchor_phrases(
    phrases: &mut Vec<String>,
    word: &str,
    legacy: Option<&pinyin::LegacyReading>,
    windows_sep: bool,
) {
    if word.contains('/') || (windows_sep && word.contains('\\')) {
        for segment in word.split(|c| c == '/' || (windows_sep && c == '\\')) {
            if segment.chars().count() >= 3 && !segment.contains('\0') {
                phrases.push(fts_phrase(segment));
            }
        }
        return;
    }
    if word.chars().count() >= 3 && !word.contains('\0') {
        let phrase = fts_phrase(word);
        if let Some(legacy) = legacy {
            phrases.push(format!("({phrase} OR {})", fts_phrase(&legacy.key)));
        } else {
            phrases.push(phrase);
        }
    }
}

pub(super) fn anchors_for_word(word: &str, windows_sep: bool) -> String {
    let mut phrases = Vec::new();
    push_anchor_phrases(&mut phrases, word, None, windows_sep);
    phrases.sort_unstable();
    phrases.join(" AND ")
}

fn anchors(terms: impl Iterator<Item = impl AsRef<str>>) -> String {
    let mut phrases = Vec::new();
    for term in terms {
        push_anchor_phrases(&mut phrases, term.as_ref(), None, false);
    }
    // Stable FTS evaluation and ranking for permutations of the same words.
    phrases.sort_unstable();
    phrases.join(" AND ")
}

pub(super) fn search(
    conn: &Connection,
    terms: &Terms,
    mode: Mode,
    limit: usize,
    cached_names: Option<Vec<Hit>>,
) -> Result<Vec<Hit>> {
    if terms.conflicting || terms.is_empty() {
        return Ok(Vec::new());
    }
    // Across the two lexical lanes, use the same committed availability
    // snapshot. Reusing a caller's transaction avoids nested BEGIN failures.
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let snapshot = tx.as_deref().unwrap_or(conn);
    let name_hits = if let Some(names) = cached_names {
        names
    } else if matches!(mode, Mode::Name | Mode::All) {
        find_names(snapshot, terms, limit)?
    } else {
        Vec::new()
    };
    let text_hits = if matches!(mode, Mode::Text | Mode::All)
        && !terms.words.is_empty()
        && terms.kind != Some(Kind::Folder)
    {
        let words = serde_json::to_string(&terms.words)?;
        find_text(snapshot, terms, &words, limit)?
    } else {
        Vec::new()
    };
    let hits = match mode {
        Mode::Name => name_hits,
        Mode::Text => text_hits,
        Mode::All => crate::fuse_lexical_hits(name_hits, text_hits, terms.sort, limit),
        Mode::Semantic => Vec::new(),
    };
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(hits)
}

fn find_names(conn: &Connection, terms: &Terms, limit: usize) -> Result<Vec<Hit>> {
    find_names_with_sep(conn, terms, limit, cfg!(windows))
}

fn find_names_with_sep(
    conn: &Connection,
    terms: &Terms,
    limit: usize,
    windows_sep: bool,
) -> Result<Vec<Hit>> {
    #[derive(serde::Serialize)]
    struct Word<'a> {
        word: &'a str,
        legacy: Option<pinyin::LegacyReading>,
        slash_dir: Option<&'a str>,
        slash_leaf: Option<&'a str>,
    }
    let aliases: Vec<_> = terms
        .words
        .iter()
        .map(|word| {
            let (slash_dir, slash_leaf) = word
                .rfind(|c| c == '/' || (windows_sep && c == '\\'))
                .and_then(|idx| {
                    let leaf = &word[idx + 1..];
                    (!leaf.is_empty()).then_some((&word[..idx], leaf))
                })
                .unzip();
            Word {
                word,
                legacy: pinyin::legacy(word),
                slash_dir,
                slash_leaf,
            }
        })
        .collect();
    let has_alias = aliases.iter().any(|term| term.legacy.is_some());
    let has_slash = aliases.iter().any(|term| term.slash_leaf.is_some());
    let structured = has_alias || has_slash;
    let words = if structured {
        serde_json::to_string(&aliases)?
    } else {
        serde_json::to_string(&terms.words)?
    };
    let anchor = {
        let mut phrases = Vec::new();
        for term in &aliases {
            push_anchor_phrases(&mut phrases, term.word, term.legacy.as_ref(), windows_sep);
        }
        if let Some(suffix) = &terms.suffix {
            push_anchor_phrases(&mut phrases, suffix, None, false);
        }
        phrases.sort_unstable();
        phrases.join(" AND ")
    };
    let (from, input) = if !anchor.is_empty() {
        (
            "name_fts CROSS JOIN item i ON i.id=name_fts.rowid AND name_fts MATCH ?3",
            anchor,
        )
    } else if let Some(paths) = name_fast::short_han_seed(conn, &terms.words)? {
        (
            "json_each(?3) c CROSS JOIN item i ON i.path=c.value",
            serde_json::to_string(&paths)?,
        )
    } else {
        ("item i", anchor)
    };
    let term = if structured {
        "(t.value ->> '$.word')"
    } else {
        "t.value"
    };
    let legacy = if has_alias {
        " OR ((CASE WHEN (t.value ->> '$.legacy.initials') THEN
                  instr(i.initials, t.value ->> '$.legacy.key') ELSE
                  instr(i.full, t.value ->> '$.legacy.key') END) > 0
               AND NOT EXISTS (SELECT 1 FROM json_each(t.value,'$.legacy.phrases') c
                               WHERE instr(i.name,c.value)=0))"
    } else {
        ""
    };
    let path_norm = if windows_sep {
        "replace(i.searchable_path,'/','\\')"
    } else {
        "i.searchable_path"
    };
    let term_norm = if windows_sep {
        format!("replace({term},'/','\\')")
    } else {
        term.to_owned()
    };
    let path_match = format!("instr({path_norm},{term_norm})>0");
    let slash_clause = if has_slash {
        let dir_norm = if windows_sep {
            "replace(t.value ->> '$.slash_dir','/','\\')"
        } else {
            "(t.value ->> '$.slash_dir')"
        };
        let sep_lit = if windows_sep { "'\\'" } else { "'/'" };
        let parent_expr = format!("substr({path_norm},1,length({path_norm})-length(i.name))");
        format!(
            " WHEN (t.value ->> '$.slash_leaf') IS NOT NULL
                   AND instr(i.name, t.value ->> '$.slash_leaf')>0
                   AND ({dir_norm}=''
                        OR ({parent_expr} = ({dir_norm} || {sep_lit}))
                        OR (length({parent_expr}) > length({dir_norm}) + 1
                            AND substr({parent_expr}, -(length({dir_norm}) + 2)) = ({sep_lit} || {dir_norm} || {sep_lit})))
              THEN 2"
        )
    } else {
        String::new()
    };
    let field_rank = format!(
        "CASE
        WHEN i.name={term} THEN 0
        WHEN instr(i.name,{term})=1 THEN 1
        WHEN instr(i.name,{term})>0 THEN 2
        WHEN instr(i.full,{term})>0 OR instr(i.initials,{term})>0{legacy} THEN 3{slash_clause}
        WHEN {path_match} THEN 4
        ELSE 5 END"
    );
    let leaf_rank = if has_slash {
        format!(
            "CASE
            WHEN (t.value ->> '$.slash_leaf') IS NOT NULL AND ({field_rank}) IN (2,4)
                 AND instr(i.name, t.value ->> '$.slash_leaf')>0 THEN
                CASE
                WHEN i.name=(t.value ->> '$.slash_leaf') THEN 0
                WHEN instr(i.name, t.value ->> '$.slash_leaf')=1 THEN 1
                ELSE 2 END
            ELSE ({field_rank}) END"
        )
    } else {
        field_rank.clone()
    };
    let has_mtime = name_fast::has_mtime(conn)?;
    let has_item_size = name_fast::has_item_size(conn)?;
    let mtime_select = if has_mtime { "i.mtime" } else { "0" };
    let (size_select, size_join) = if has_item_size {
        ("s.bytes", "LEFT JOIN item_size s ON s.id=i.id")
    } else {
        ("NULL", "")
    };
    let order_by = match terms.sort {
        lumen_domain::SearchSort::Relevance => {
            let mtime_order = if has_mtime { "i.mtime DESC," } else { "" };
            format!("(best>=4),worst,best,total,{mtime_order}length(i.display),i.path")
        }
        lumen_domain::SearchSort::TimeDesc => {
            if has_mtime {
                "(best>=4),CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,length(i.display),i.path"
                    .to_owned()
            } else {
                "(best>=4),length(i.display),i.path".to_owned()
            }
        }
        lumen_domain::SearchSort::TimeAsc => {
            if has_mtime {
                "(best>=4),CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime ASC,length(i.display),i.path"
                    .to_owned()
            } else {
                "(best>=4),length(i.display),i.path".to_owned()
            }
        }
        lumen_domain::SearchSort::SizeDesc => {
            let mtime_tie = if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,"
            } else {
                ""
            };
            if has_item_size {
                format!(
                    "(best>=4),CASE WHEN i.kind='file' AND s.bytes IS NOT NULL THEN 0 ELSE 1 END,CASE WHEN i.kind='file' THEN s.bytes END DESC,{mtime_tie}length(i.display),i.path"
                )
            } else {
                format!("(best>=4),{mtime_tie}length(i.display),i.path")
            }
        }
        lumen_domain::SearchSort::SizeAsc => {
            let mtime_tie = if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,"
            } else {
                ""
            };
            if has_item_size {
                format!(
                    "(best>=4),CASE WHEN i.kind='file' AND s.bytes IS NOT NULL THEN 0 ELSE 1 END,CASE WHEN i.kind='file' THEN s.bytes END ASC,{mtime_tie}length(i.display),i.path"
                )
            } else {
                format!("(best>=4),{mtime_tie}length(i.display),i.path")
            }
        }
    };
    let filters = terms.filters_for_conn(conn, windows_sep)?;
    let paths = serde_json::to_string(&terms.paths)?;
    let sql = format!(
        "SELECT i.path,i.display,i.kind,i.availability,
                coalesce((SELECT max({field_rank}) FROM json_each(?1) t),0) AS worst,
                coalesce((SELECT min({leaf_rank}) FROM json_each(?1) t),0) AS best,
                coalesce((SELECT sum({field_rank}) FROM json_each(?1) t),0) AS total,
                {mtime_select},
                {size_select}
         FROM {from} {size_join}
         WHERE ?3 IS NOT NULL AND ?5 IS NOT NULL AND i.availability<>'unverified' AND {SUFFIX_FILTER}
           {filters} AND NOT EXISTS (SELECT 1 FROM json_each(?1) t WHERE {field_rank}=5)
         ORDER BY {order_by} LIMIT ?4"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(
        params![words, terms.suffix, input, limit as i64, paths],
        |row| {
            let worst = row.get::<_, i64>(4)?;
            let best = row.get::<_, i64>(5)?;
            let reason = if best >= 4 {
                "path"
            } else if worst == 3 || best == 3 {
                "pinyin"
            } else {
                "name"
            };
            let mut hit = row_hit(row, reason)?;
            let mtime: i64 = row.get(7)?;
            let size_bytes: Option<i64> = row.get(8)?;
            crate::apply_hit_meta(&mut hit, mtime, size_bytes);
            Ok(hit)
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn find_text(conn: &Connection, terms: &Terms, words: &str, limit: usize) -> Result<Vec<Hit>> {
    let anchor = anchors(terms.words.iter());
    let (stamp, state_join) = document_stamp_sql(conn)?;
    let cjk_bigrams: Vec<&str> = if anchor.is_empty() && crate::cjk_bigram_ready(conn)? {
        let mut grams: Vec<&str> = terms
            .words
            .iter()
            .map(String::as_str)
            .filter(|w| crate::index::is_cjk_bigram(w))
            .collect();
        grams.sort_unstable();
        grams.dedup();
        grams
    } else {
        Vec::new()
    };
    let (from, order, gram_clause, drive_param, extra_grams_json) = if !anchor.is_empty() {
        (
            "content_fts CROSS JOIN document d ON d.id=content_fts.rowid
             CROSS JOIN item i ON i.id=d.id AND content_fts MATCH ?3",
            "rank,i.path",
            "",
            anchor.as_str(),
            None,
        )
    } else if let Some(&first_gram) = cjk_bigrams.first() {
        let extra = if cjk_bigrams.len() > 1 {
            Some(serde_json::to_string(&cjk_bigrams[1..])?)
        } else {
            None
        };
        let gram_filter = if extra.is_some() {
            " AND cb.gram=?3 AND NOT EXISTS (
                SELECT 1 FROM json_each(?6) g
                WHERE NOT EXISTS (
                    SELECT 1 FROM content_cjk_bigram cb2
                    WHERE cb2.gram=g.value AND cb2.doc_id=d.id
                )
            )"
        } else {
            " AND cb.gram=?3"
        };
        (
            "content_cjk_bigram cb CROSS JOIN document d ON d.id=cb.doc_id
             CROSS JOIN item i ON i.id=d.id",
            "i.path",
            gram_filter,
            first_gram,
            extra,
        )
    } else {
        // Start at documents, even when an index on item.path could satisfy ORDER BY.
        (
            "document d CROSS JOIN item i ON i.id=d.id",
            "i.path",
            "",
            anchor.as_str(),
            None,
        )
    };
    let has_mtime = name_fast::has_mtime(conn)?;
    let has_item_size = name_fast::has_item_size(conn)?;
    let mtime_select = if has_mtime { "i.mtime" } else { "0" };
    let (size_select, size_join) = if has_item_size {
        ("s.bytes", "LEFT JOIN item_size s ON s.id=i.id")
    } else {
        ("NULL", "")
    };
    let order_by = match terms.sort {
        lumen_domain::SearchSort::Relevance => order.to_owned(),
        lumen_domain::SearchSort::TimeDesc => {
            if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,i.path".to_owned()
            } else {
                "i.path".to_owned()
            }
        }
        lumen_domain::SearchSort::TimeAsc => {
            if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime ASC,i.path".to_owned()
            } else {
                "i.path".to_owned()
            }
        }
        lumen_domain::SearchSort::SizeDesc => {
            let mtime_tie = if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,"
            } else {
                ""
            };
            if has_item_size {
                format!(
                    "CASE WHEN i.kind='file' AND s.bytes IS NOT NULL THEN 0 ELSE 1 END,CASE WHEN i.kind='file' THEN s.bytes END DESC,{mtime_tie}i.path"
                )
            } else {
                format!("{mtime_tie}i.path")
            }
        }
        lumen_domain::SearchSort::SizeAsc => {
            let mtime_tie = if has_mtime {
                "CASE WHEN i.mtime>0 THEN 0 ELSE 1 END,i.mtime DESC,"
            } else {
                ""
            };
            if has_item_size {
                format!(
                    "CASE WHEN i.kind='file' AND s.bytes IS NOT NULL THEN 0 ELSE 1 END,CASE WHEN i.kind='file' THEN s.bytes END ASC,{mtime_tie}i.path"
                )
            } else {
                format!("{mtime_tie}i.path")
            }
        }
    };
    let filters = terms.filters_for_conn(conn, cfg!(windows))?;
    let paths = serde_json::to_string(&terms.paths)?;
    let sql = format!(
        "SELECT i.path,i.display,i.kind,i.availability,d.body,{stamp} AS document_stamp,d.id,{mtime_select},{size_select}
         FROM {from} {state_join} {size_join}
         WHERE ?3 IS NOT NULL AND ?5 IS NOT NULL{gram_clause} AND i.availability<>'unverified' AND {SUFFIX_FILTER}
           {filters} AND NOT EXISTS (SELECT 1 FROM json_each(?1) t WHERE instr(d.normalized,t.value)=0)
         ORDER BY {order_by} LIMIT ?4"
    );
    type PendingPdfRow = (Hit, Option<(i64, String)>);
    let mut stmt = conn.prepare_cached(&sql)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<PendingPdfRow> {
        let mut hit = row_hit(row, "text")?;
        let text: String = row.get(4)?;
        hit.document_stamp = read_document_stamp(row)?;
        let mtime: i64 = row.get(7)?;
        let size_bytes: Option<i64> = row.get(8)?;
        crate::apply_hit_meta(&mut hit, mtime, size_bytes);
        let is_stamped_pdf = hit.document_stamp.is_some()
            && crate::index::DocumentKind::for_path(std::path::Path::new(&hit.path))
                == Some(crate::index::DocumentKind::Pdf);
        if is_stamped_pdf {
            Ok((hit, Some((row.get::<_, i64>(6)?, text))))
        } else {
            hit.snippet = Some(short_snippet(&text, &terms.words[0]));
            Ok((hit, None))
        }
    };
    let collected: rusqlite::Result<Vec<PendingPdfRow>> =
        if let Some(extra_grams) = extra_grams_json.as_deref() {
            stmt.query_map(
                params![
                    words,
                    terms.suffix,
                    drive_param,
                    limit as i64,
                    paths,
                    extra_grams
                ],
                map_row,
            )?
            .collect()
        } else {
            stmt.query_map(
                params![words, terms.suffix, drive_param, limit as i64, paths],
                map_row,
            )?
            .collect()
        };
    let rows = match collected {
        Ok(rows) => rows,
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            return Ok(Vec::new());
        }
        Err(err) => return Err(err.into()),
    };
    let mut hits = Vec::with_capacity(rows.len());
    let mut pending_pdfs: Vec<(usize, i64, String)> = Vec::new();
    for (hit, pdf_pending) in rows {
        if let Some((doc_id, text)) = pdf_pending {
            pending_pdfs.push((hits.len(), doc_id, text));
        }
        hits.push(hit);
    }
    if !pending_pdfs.is_empty() {
        let doc_ids: Vec<i64> = pending_pdfs.iter().map(|(_, doc_id, _)| *doc_id).collect();
        let spans_by_doc = match crate::content::pages_for_documents(conn, &doc_ids) {
            Ok(spans) => spans,
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                return Ok(Vec::new());
            }
            Err(err) => return Err(err.into()),
        };
        let mut norm_buf = String::new();
        for (hit_idx, doc_id, text) in pending_pdfs {
            let spans = spans_by_doc.get(&doc_id).map_or(&[][..], Vec::as_slice);
            if let Some((number, page, match_pos)) = crate::content::matching_page_in_spans_with_buf(
                spans,
                &text,
                &terms.words,
                &mut norm_buf,
            ) {
                hits[hit_idx].pdf_page = Some(number);
                hits[hit_idx].snippet = Some(short_snippet_at(page, Some(match_pos)));
            } else {
                hits[hit_idx].snippet = Some(short_snippet(&text, &terms.words[0]));
            }
        }
    }
    Ok(hits)
}

#[cfg(test)]
pub(crate) mod test_api {
    use super::*;

    pub(crate) fn parse_kind(word: &str) -> Option<Kind> {
        Kind::parse(word)
    }

    pub(crate) fn is_quoted(terms: &Terms) -> bool {
        terms.quoted
    }

    pub(crate) fn explicit_extension_test(word: &str) -> Option<&str> {
        explicit_extension(word)
    }

    pub(crate) fn common_extension_test(word: &str) -> bool {
        common_extension(word)
    }

    pub(crate) fn path_prefix_test(word: &str) -> Option<String> {
        path_prefix(word)
    }

    pub(crate) fn find_names_test(
        conn: &Connection,
        terms: &Terms,
        limit: usize,
        windows_sep: bool,
    ) -> Result<Vec<Hit>> {
        find_names_with_sep(conn, terms, limit, windows_sep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_filters_support_slash_and_backslash_path_boundaries() {
        let terms = Terms::parse("~/desktop/ draft").unwrap();
        let sql = terms.filters();
        assert!(sql.contains("NOT IN ('/','\\')"));
        assert_eq!(terms.words, vec!["draft"]);
        assert_eq!(terms.paths.len(), 1);
    }

    #[test]
    fn inv18_quoted_tokens_stay_literal_search_words() {
        let quoted_path = Terms::parse("\"/a\"").unwrap();
        assert!(quoted_path.paths.is_empty());
        assert_eq!(quoted_path.words, vec!["/a"]);
        assert!(quoted_path.kind.is_none());
        assert!(quoted_path.suffix.is_none());

        let quoted_home = Terms::parse("\"~/desktop/\" pdf").unwrap();
        assert!(quoted_home.paths.is_empty());
        assert_eq!(quoted_home.words, vec!["~/desktop/"]);
        assert_eq!(quoted_home.suffix.as_deref(), Some(".pdf"));

        let quoted_filters = Terms::parse("\"kind:doc\" \"ext:pdf\" \"pdf\"").unwrap();
        assert!(quoted_filters.kind.is_none());
        assert!(quoted_filters.suffix.is_none());
        assert!(quoted_filters.paths.is_empty());
        assert_eq!(quoted_filters.words, vec!["kind:doc", "ext:pdf", "pdf"]);
    }

    #[test]
    fn inv19_bare_extensions_require_search_word_not_filters() {
        let pdf_kind = Terms::parse("pdf kind:doc").unwrap();
        assert_eq!(pdf_kind.kind, Some(Kind::Doc));
        assert!(pdf_kind.suffix.is_none());
        assert_eq!(pdf_kind.words, vec!["pdf"]);

        let pdf_path = Terms::parse("pdf /tmp").unwrap();
        assert!(pdf_path.suffix.is_none());
        assert_eq!(pdf_path.words, vec!["pdf"]);
        assert_eq!(pdf_path.paths.len(), 1);

        let pdf_explicit = Terms::parse("pdf .txt").unwrap();
        assert!(!pdf_explicit.conflicting);
        assert_eq!(pdf_explicit.suffix.as_deref(), Some(".txt"));
        assert_eq!(pdf_explicit.words, vec!["pdf"]);

        let with_word = Terms::parse("report pdf kind:doc").unwrap();
        assert_eq!(with_word.kind, Some(Kind::Doc));
        assert_eq!(with_word.suffix.as_deref(), Some(".pdf"));
        assert_eq!(with_word.words, vec!["report"]);
    }

    #[test]
    fn inv20_and_inv21_sqlite_and_windows_separators_nfkc_parity() -> Result<()> {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-query-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false)?;
        let rows = [
            ("/scope/foo\u{2024}pdf", "foo\u{2024}pdf", "file"),
            ("/scope/MyApp\u{2024}app", "MyApp\u{2024}app", "directory"),
            ("/scope/.pdf", ".pdf", "file"),
            ("/scope/docs", "docs", "directory"),
            (r"c:\work\nested\report.txt", "report.txt", "file"),
            (r"c:/work/alt/draft.txt", "draft.txt", "file"),
        ];
        for (path, display, kind) in rows {
            writer.execute(
                "INSERT INTO item VALUES(NULL,?1,?2,?3,'local',?4,'','',?5,10)",
                params![path, display, kind, norm(display), norm(path)],
            )?;
        }
        writer.execute_batch(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item;",
        )?;
        drop(writer);
        let reader = crate::open_read(&db)?;
        let (_, soa) = name_fast::SoaNameIndex::load(
            &db,
            &std::sync::atomic::AtomicBool::new(false),
            64 << 20,
        )?
        .unwrap();

        // INV-21: NFKC suffix & kind parity on `i.name`.
        for q in [".pdf", ".PDF", "kind:doc", "kind:app", "kind:folder"] {
            let nq = norm(q);
            let terms = Terms::parse(&nq).unwrap();
            let mut sql_names: Vec<_> = find_names(&reader, &terms, 20)?
                .into_iter()
                .map(|h| h.path)
                .collect();
            let mut ram_names: Vec<_> = soa
                .search(&nq, Some(&terms), 20)
                .into_iter()
                .map(|h| h.path)
                .collect();
            sql_names.sort();
            ram_names.sort();
            assert_eq!(sql_names, ram_names, "parity mismatch for {q:?}");
        }
        let pdf_hits = find_names(&reader, &Terms::parse(".pdf").unwrap(), 20)?;
        assert_eq!(pdf_hits.len(), 1);
        assert_eq!(pdf_hits[0].name, "foo\u{2024}pdf");

        // INV-20: Windows `/` vs `\` parity in path_prefix, filters, and path-substring queries.
        assert_eq!(
            path_prefix_with_sep("C:/Work/Nested/", true),
            Some(r"C:\Work\Nested\".to_owned())
        );
        assert_eq!(
            path_prefix_with_sep("/scope/", true),
            Some(r"\scope\".to_owned())
        );
        assert_eq!(
            path_prefix_with_sep(r"\scope\", true),
            Some(r"\scope\".to_owned())
        );

        let prefix_terms = Terms {
            paths: vec!["c:/work/nested/".to_owned()],
            ..Terms::default()
        };
        let nested_hits = find_names_with_sep(&reader, &prefix_terms, 20, true)?;
        assert_eq!(
            nested_hits
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            ["report.txt"]
        );

        let slash_sub = Terms {
            words: vec!["nested/report".to_owned()],
            ..Terms::default()
        };
        assert_eq!(
            find_names_with_sep(&reader, &slash_sub, 20, true)?
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            ["report.txt"]
        );
        let short_sub = Terms {
            words: vec!["d/r".to_owned()],
            ..Terms::default()
        };
        assert_eq!(
            find_names_with_sep(&reader, &short_sub, 20, true)?
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            ["report.txt"]
        );
        let backslash_sub = Terms {
            words: vec![r"alt\draft".to_owned()],
            ..Terms::default()
        };
        assert_eq!(
            find_names_with_sep(&reader, &backslash_sub, 20, true)?
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            ["draft.txt"]
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn sqlite_multi_term_and_slash_path_rank_by_name_and_mtime() -> Result<()> {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-query-rank-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false)?;
        let rows = [
            (
                "/users/demo/worktrees/Lumen/older/assets/readme/social-preview.png",
                "social-preview.png",
                1_700_000_100_i64,
            ),
            (
                "/users/demo/worktrees/Lumen/newer/assets/readme/social-preview.png",
                "social-preview.png",
                1_700_000_900_i64,
            ),
            (
                "/users/demo/worktrees/Lumen/Cargo.toml",
                "Cargo.toml",
                1_700_000_999_i64,
            ),
        ];
        for (path, display, mtime) in rows {
            writer.execute(
                "INSERT INTO item VALUES(NULL,?1,?2,'file','local',?3,'','',?4,?5)",
                params![path, display, norm(display), norm(path), mtime],
            )?;
        }
        writer.execute_batch(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item;",
        )?;
        drop(writer);

        let reader = crate::open_read(&db)?;
        let multi = find_names(
            &reader,
            &Terms::parse(&norm("lumen social-preview.png")).unwrap(),
            10,
        )?;
        assert_eq!(multi.len(), 2);
        assert_eq!(multi[0].matched_by, "name");
        assert!(multi[0].path.contains("/newer/"));
        assert!(multi[1].path.contains("/older/"));

        let slash = find_names(
            &reader,
            &Terms {
                words: vec![norm("assets/readme/social-preview.png")],
                ..Terms::default()
            },
            10,
        )?;
        assert_eq!(slash.len(), 2);
        assert_eq!(slash[0].matched_by, "name");
        assert!(slash[0].path.contains("/newer/"));

        let pure = find_names(
            &reader,
            &Terms {
                words: vec![norm("lumen")],
                ..Terms::default()
            },
            10,
        )?;
        let cargo = pure.iter().find(|h| h.name == "Cargo.toml").unwrap();
        assert_eq!(cargo.matched_by, "path");

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn app_kind_classification_and_sql_filter_match_platform_conventions() {
        for ext in ["lnk", "LNK", "exe", "EXE", "appref-ms", "AppRef-MS"] {
            assert!(is_windows_app_extension(ext), "{ext}");
        }
        for ext in ["txt", "pdf", "app", ""] {
            assert!(!is_windows_app_extension(ext), "{ext}");
        }
        assert_eq!(Kind::classify("Lumen.app", true), Kind::App);
        assert_eq!(Kind::classify("Notes", true), Kind::Folder);
        assert_eq!(
            Kind::Folder.sql_filter(),
            " AND i.kind='directory' AND i.name NOT GLOB '*.app'"
        );
        #[cfg(windows)]
        {
            assert_eq!(Kind::classify("Code.lnk", false), Kind::App);
            assert_eq!(Kind::classify("setup.EXE", false), Kind::App);
            assert_eq!(Kind::classify("Tool.appref-ms", false), Kind::App);
            assert_eq!(
                Kind::App.sql_filter(),
                " AND ((i.kind='directory' AND i.name GLOB '*.app') OR (i.kind='file' AND (i.name GLOB '*.lnk' OR i.name GLOB '*.exe' OR i.name GLOB '*.appref-ms')))"
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(Kind::classify("Code.lnk", false), Kind::Other);
            assert_eq!(
                Kind::App.sql_filter(),
                " AND i.kind='directory' AND i.name GLOB '*.app'"
            );
        }
    }

    #[test]
    fn modified_and_size_filters_parse_and_filter_sql_and_soa_consistently() -> Result<()> {
        let now = parse_iso_date_epoch("2026-12-04").unwrap() + 12 * 3600;
        let t_today = Terms::parse_at("modified:today", now).unwrap();
        assert!(t_today.words.is_empty());
        assert!(!t_today.is_empty());
        assert!(!t_today.permits_semantic());
        assert_eq!(
            t_today.modified,
            Some(NumRange {
                min: Some(parse_iso_date_epoch("2026-12-04").unwrap()),
                max: None
            })
        );

        let t_range = Terms::parse_at("report size:>10mb size:<=100mb modified:7d", now).unwrap();
        assert_eq!(t_range.words, vec!["report"]);
        assert_eq!(
            t_range.size,
            Some(NumRange {
                min: Some(10 * 1024 * 1024 + 1),
                max: Some(100 * 1024 * 1024)
            })
        );
        assert!(!t_range.conflicting);

        let t_conflict = Terms::parse_at("size:>10mb size:<1mb", now).unwrap();
        assert!(t_conflict.conflicting);

        // Shorthand prefixes (`s:`, `sz:`, `m:`, `mod:`) parse identically while
        // rejecting non-filter words and Windows drive paths (`S:\...`, `M:\...`).
        let t_short = Terms::parse_at("report s:>10mb sz:<=100mb m:7d", now).unwrap();
        assert_eq!(t_short.words, vec!["report"]);
        assert_eq!(t_short.size, t_range.size);
        assert_eq!(t_short.modified, t_range.modified);
        let t_mod_week = Terms::parse_at("mod:week", now).unwrap();
        assert_eq!(
            t_mod_week.modified,
            Some(NumRange {
                min: Some(now - 7 * 86_400),
                max: None
            })
        );
        let t_not_filter = Terms::parse_at("s:hello m:world", now).unwrap();
        assert!(t_not_filter.size.is_none());
        assert!(t_not_filter.modified.is_none());
        assert_eq!(t_not_filter.words, vec!["s:hello", "m:world"]);
        assert!(parse_size_filter(r"s:\data\file.txt").is_none());
        assert!(parse_modified_filter_at(r"m:\work\today", now).is_none());

        // Real filesystem scan -> verifies size_bytes capture + SQL & SoA modified/size filters + recent_files.
        let dir = std::env::temp_dir().join(format!("lumen-filter-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("files");
        std::fs::create_dir_all(&root)?;
        let small = root.join("small.txt");
        let large = root.join("large.bin");
        std::fs::write(&small, b"tiny")?;
        std::fs::write(&large, vec![b'x'; 256 * 1024])?;

        let db = dir.join("index.sqlite");
        let scope = crate::Scope {
            roots: vec![root.clone()],
            ..Default::default()
        };
        let _ = crate::scan(&db, &scope)?;
        let mut session = crate::SearchSession::open(&db)?;
        let big_hits = session.search("size:>100kb", Mode::Name, 10)?;
        assert_eq!(big_hits.len(), 1);
        assert_eq!(big_hits[0].name, "large.bin");

        let small_hits = session.search("size:<1kb", Mode::Name, 10)?;
        assert_eq!(small_hits.len(), 1);
        assert_eq!(small_hits[0].name, "small.txt");

        let today_hits = session.search("modified:24h", Mode::Name, 10)?;
        assert!(today_hits.iter().any(|h| h.name == "large.bin"));
        assert!(today_hits.iter().any(|h| h.name == "small.txt"));

        let recent = session.recent_files(5)?;
        assert!(!recent.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn search_sort_global_topk_nulls_last_bare_last_wins_and_mode_all_parity() -> Result<()> {
        // 1. Token parsing: bare sort, last-wins, quoted literal, disables semantic.
        let bare = Terms::parse("sort:size").unwrap();
        assert_eq!(bare.sort, lumen_domain::SearchSort::SizeDesc);
        assert!(bare.words.is_empty());
        assert!(!bare.is_empty());
        assert!(!bare.permits_semantic());
        assert!(!allows_semantic("report sort:time"));
        assert!(!allows_semantic("sort:size"));

        let last_wins = Terms::parse("report sort:time sort:size").unwrap();
        assert_eq!(last_wins.sort, lumen_domain::SearchSort::SizeDesc);
        assert_eq!(last_wins.words, vec!["report"]);
        assert!(!last_wins.conflicting);

        let quoted = Terms::parse("\"sort:size\"").unwrap();
        assert_eq!(quoted.sort, lumen_domain::SearchSort::Relevance);
        assert_eq!(quoted.words, vec!["sort:size"]);

        // 2. Global Top-K truthfulness + strict NULLS LAST across BOTH SoA NameIndex and SQLite.
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-query-sort-topk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false)?;

        let mut next_id = 1_i64;
        let mut insert_item = |path: &str,
                               display: &str,
                               kind: &str,
                               mtime: i64,
                               size_bytes: Option<i64>|
         -> Result<i64> {
            let id = next_id;
            next_id += 1;
            writer.execute(
                "INSERT INTO item VALUES(?1,?2,?3,?4,'local',?5,'','',?6,?7)",
                params![id, path, display, kind, norm(display), norm(path), mtime],
            )?;
            if let Some(bytes) = size_bytes {
                writer.execute(
                    "INSERT INTO item_size(id, bytes) VALUES(?1, ?2)",
                    params![id, bytes],
                )?;
            }
            Ok(id)
        };

        // Insert 85 prefix-matching files (`report_00.txt` .. `report_84.txt`) with moderate size/mtime,
        // PLUS one buried substring match (`zzzz_middle_report_champion.bin`) that ranks well outside
        // relevance Top-10 yet is BOTH largest and newest!
        for i in 0..85 {
            let name = format!("report_{i:02}.txt");
            let path = format!("/scope/{name}");
            insert_item(
                &path,
                &name,
                "file",
                1_700_000_000 + i64::from(i) * 10,
                Some(2_000 + i64::from(i) * 100),
            )?;
        }
        let champion_id = insert_item(
            "/scope/zzzz_middle_report_champion.bin",
            "zzzz_middle_report_champion.bin",
            "file",
            1_700_999_999,
            Some(500_000_000),
        )?;
        let _oldest_smallest_id = insert_item(
            "/scope/zzzz_middle_report_tiny_old.txt",
            "zzzz_middle_report_tiny_old.txt",
            "file",
            1_600_000_001,
            Some(12),
        )?;
        // Edge-case NULLS LAST rows: directory, unknown-size file, and mtime == 0 file.
        insert_item(
            "/scope/report_dir",
            "report_dir",
            "directory",
            1_700_500_000,
            None,
        )?;
        insert_item(
            "/scope/report_unknown_size.txt",
            "report_unknown_size.txt",
            "file",
            1_700_400_000,
            None,
        )?;
        insert_item(
            "/scope/report_zero_mtime.txt",
            "report_zero_mtime.txt",
            "file",
            0,
            Some(4_096),
        )?;

        // Mode::All test rows: a body-only doc that is HUGE and NEW, plus a weak-path name hit
        // that also matches in document body (must promote to direct!).
        let huge_body_id = insert_item(
            "/scope/notes_archive.md",
            "notes_archive.md",
            "file",
            1_700_999_998,
            Some(400_000_000),
        )?;
        let promoted_weak_id = insert_item(
            "/scope/report/nested_summary.md",
            "nested_summary.md",
            "file",
            1_700_999_997,
            Some(300_000_000),
        )?;
        for (doc_id, body) in [
            (champion_id, "champion report body"),
            (huge_body_id, "quarterly report summary inside body"),
            (promoted_weak_id, "nested report body match"),
        ] {
            writer.execute(
                "INSERT INTO document(id, body, normalized) VALUES(?1, ?2, ?3)",
                params![doc_id, body, norm(body)],
            )?;
        }
        writer.execute_batch(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item;
             INSERT INTO content_fts(content_fts) VALUES('rebuild');",
        )?;
        drop(writer);

        let reader = crate::open_read(&db)?;
        let (_, soa) = name_fast::SoaNameIndex::load(
            &db,
            &std::sync::atomic::AtomicBool::new(false),
            64 << 20,
        )?
        .unwrap();

        // Confirm champion is outside relevance Top-10.
        let rel_soa = soa.search("report", None, 10);
        assert!(
            !rel_soa
                .iter()
                .any(|h| h.name == "zzzz_middle_report_champion.bin"),
            "champion should rank outside relevance Top-10"
        );

        // Global Top-K truthfulness for BOTH `sort:size` and `sort:time` (limit=10) in SoA and SQLite.
        for q in [
            "report sort:size",
            "report sort:time",
            "sort:size",
            "sort:time",
        ] {
            let nq = norm(q);
            let t = Terms::parse(&nq).unwrap();
            let sql_hits = search(&reader, &t, Mode::Name, 10, None)?;
            let soa_hits = soa.search_with_fuzzy(&nq, Some(&t), 10);
            assert_eq!(sql_hits.len(), 10, "sql len for {q}");
            assert_eq!(soa_hits.len(), 10, "soa len for {q}");
            assert_eq!(
                sql_hits[0].name, "zzzz_middle_report_champion.bin",
                "sql #1 mismatch for {q}"
            );
            assert_eq!(
                soa_hits[0].name, "zzzz_middle_report_champion.bin",
                "soa #1 mismatch for {q}"
            );
            assert_eq!(sql_hits[0].mtime, Some(1_700_999_999));
            assert_eq!(soa_hits[0].mtime, Some(1_700_999_999));
            assert!(sql_hits[0].size_bytes.is_some());
            assert!(soa_hits[0].size_bytes.is_some());
        }

        // Ascending sorts return smallest / oldest first (NOT null/0/dir!) in BOTH SoA and SQLite.
        for q in ["report sort:size-asc", "report sort:time-asc"] {
            let nq = norm(q);
            let t = Terms::parse(&nq).unwrap();
            let sql_hits = search(&reader, &t, Mode::Name, 10, None)?;
            let soa_hits = soa.search_with_fuzzy(&nq, Some(&t), 10);
            assert_eq!(
                sql_hits[0].name, "zzzz_middle_report_tiny_old.txt",
                "sql asc #1 mismatch for {q}"
            );
            assert_eq!(
                soa_hits[0].name, "zzzz_middle_report_tiny_old.txt",
                "soa asc #1 mismatch for {q}"
            );
        }

        // Strict NULLS LAST across ALL 4 sort modes on a small subset where every candidate is returned.
        for (q, last_expected) in [
            (
                "report_ sort:size",
                &["report_dir", "report_unknown_size.txt"][..],
            ),
            (
                "report_ sort:size-asc",
                &["report_dir", "report_unknown_size.txt"][..],
            ),
            ("report_ sort:time", &["report_zero_mtime.txt"][..]),
            ("report_ sort:time-asc", &["report_zero_mtime.txt"][..]),
        ] {
            let nq = norm(q);
            let t = Terms::parse(&nq).unwrap();
            let sql_hits = search(&reader, &t, Mode::Name, 100, None)?;
            let soa_hits = soa.search_with_fuzzy(&nq, Some(&t), 100);
            let sql_tail: Vec<&str> = sql_hits[sql_hits.len() - last_expected.len()..]
                .iter()
                .map(|h| h.name.as_str())
                .collect();
            let soa_tail: Vec<&str> = soa_hits[soa_hits.len() - last_expected.len()..]
                .iter()
                .map(|h| h.name.as_str())
                .collect();
            assert_eq!(sql_tail, last_expected, "sql NULLS LAST failed for {q}");
            assert_eq!(soa_tail, last_expected, "soa NULLS LAST failed for {q}");
        }

        // Mode::All monotonic merge: name + text merge by size DESC, preserving snippet and
        // promoting weak-path + body hit (`nested_summary.md`) to direct!
        let q_all = norm("report sort:size");
        let t_all = Terms::parse(&q_all).unwrap();
        let all_hits = search(&reader, &t_all, Mode::All, 5, None)?;
        let all_names: Vec<&str> = all_hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(
            &all_names[..3],
            &[
                "zzzz_middle_report_champion.bin",
                "notes_archive.md",
                "nested_summary.md"
            ]
        );
        assert!(
            all_hits[0]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("champion"))
        );
        assert!(
            all_hits[1]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("quarterly"))
        );
        assert_eq!(all_hits[2].matched_by, "text");
        assert!(
            all_hits[2]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("nested"))
        );

        // Scheme A reused filter prefixes compose orthogonally with filter ranges on the same prefix.
        let combo_a = Terms::parse_at(&norm("report m:7d s:desc"), 1_760_000_000).unwrap();
        assert_eq!(combo_a.words, vec!["report"]);
        assert!(combo_a.modified.is_some());
        assert!(combo_a.size.is_none());
        assert_eq!(combo_a.sort, lumen_domain::SearchSort::SizeDesc);

        let combo_b =
            Terms::parse_at(&norm("s:>10mb time:desc time:today"), 1_760_000_000).unwrap();
        assert!(combo_b.words.is_empty());
        assert!(combo_b.size.is_some());
        assert!(combo_b.modified.is_some());
        assert_eq!(combo_b.sort, lumen_domain::SearchSort::TimeDesc);

        let bare_reused = Terms::parse_at(&norm("s:desc"), 1_760_000_000).unwrap();
        assert!(!bare_reused.is_empty());
        assert_eq!(bare_reused.sort, lumen_domain::SearchSort::SizeDesc);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
