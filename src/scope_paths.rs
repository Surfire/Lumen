use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CuratedMatch {
    Allowed,
    TraversalAncestor,
}

#[derive(Clone, Copy)]
enum AppSegment {
    Literal(&'static str),
    Account,
    NonDot,
}

const HARNESS_PREFIXES: &[&[&str]] = &[
    &[".codex", "skills"],
    &[".codex", "worktrees"],
    &[".codex", "attachments"],
    &[".codex", "generated_images"],
    &[".codex", "handoffs"],
    &[".codex", "memories"],
    &[".codex", "memories_v2"],
    &[".codex", "private-notes"],
    &[".codex", "visualizations"],
    &[".codex", "AGENTS.md"],
    &[".gemini", "skills"],
    &[".gemini", "GEMINI.md"],
    &[".gemini", "config", "skills"],
    &[".gemini", "antigravity", "brain"],
    &[".gemini", "antigravity", "knowledge"],
    &[".gemini", "antigravity", "scratch"],
    &[".gemini", "antigravity", "skills"],
    &[".gemini", "antigravity", "worktrees"],
    &[".claude", "projects"],
    &[".claude", "skills"],
    &[".claude", "plans"],
    &[".claude", "commands"],
    &[".claude", "agents"],
    &[".claude", "CLAUDE.md"],
    &[".orca", "bots"],
    &[".dsh", "profiles"],
    &[".dsh", "sessions"],
    &[".dsh", "storages"],
    &[".agents", "skills"],
    &[".cursor", "rules"],
    &[".cursor", "skills"],
    &[".cursor", "plans"],
    &[".codeium", "windsurf", "memories"],
    &[".codeium", "windsurf", "skills"],
    &[".codeium", "windsurf", "rules"],
    &[".codeium", "windsurf", "plans"],
    &[".windsurf", "memories"],
    &[".windsurf", "skills"],
    &[".windsurf", "rules"],
    &[".windsurf", "plans"],
    &[".continue", "rules"],
    &[".continue", "prompts"],
    &[".roo", "rules"],
    &[".roo", "modes"],
    &[".kiro", "steering"],
    &[".kiro", "specs"],
    &[".config", "opencode", "agents"],
    &[".config", "opencode", "commands"],
    &[".config", "opencode", "skills"],
    &[".config", "opencode", "plugins"],
    &[".openclaw", "skills"],
];

const APP_PATTERNS: &[&[AppSegment]] = &[
    // WeChat 4.x
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.xinWeChat"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
        AppSegment::Literal("xwechat_files"),
        AppSegment::Account,
        AppSegment::Literal("msg"),
        AppSegment::Literal("file"),
    ],
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.xinWeChat"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
        AppSegment::Literal("xwechat_files"),
        AppSegment::Account,
        AppSegment::Literal("msg"),
        AppSegment::Literal("attach"),
    ],
    // WeChat 3.x
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.xinWeChat"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Library"),
        AppSegment::Literal("Application Support"),
        AppSegment::Literal("com.tencent.xinWeChat"),
        AppSegment::NonDot,
        AppSegment::NonDot,
        AppSegment::Literal("Message"),
        AppSegment::Literal("MessageTemp"),
        AppSegment::NonDot,
        AppSegment::Literal("File"),
    ],
    // WeWork Container (specifically carve out Caches/Files only)
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.WeWorkMac"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
        AppSegment::Literal("Profiles"),
        AppSegment::NonDot,
        AppSegment::Literal("Caches"),
        AppSegment::Literal("Files"),
    ],
    // WeWork Group Container
    &[
        AppSegment::Literal("Group Containers"),
        AppSegment::Literal("88L2Q4487U.WeWorkMac"),
        AppSegment::Literal("Documents"),
    ],
    // QQ
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.qq"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
    ],
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.tencent.qq"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Library"),
        AppSegment::Literal("Application Support"),
        AppSegment::Literal("QQ"),
        AppSegment::NonDot,
        AppSegment::Literal("nt_qq"),
        AppSegment::Literal("nt_data"),
        AppSegment::Literal("File"),
    ],
    // DingTalk / Feishu / Lark
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.alibaba.DingTalkMac"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
    ],
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.bytedance.feishu"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
    ],
    &[
        AppSegment::Literal("Containers"),
        AppSegment::Literal("com.larksuite.larkApp"),
        AppSegment::Literal("Data"),
        AppSegment::Literal("Documents"),
    ],
];

const IM_CONTAINER_MARKERS: &[&str] = &[
    "com.tencent.xinwechat",
    "xwechat_files",
    "wechat files",
    "com.tencent.weworkmac",
    "88l2q4487u.weworkmac",
    "wxwork",
    "com.tencent.qq",
    "tencent files",
    "com.alibaba.dingtalkmac",
    "com.bytedance.feishu",
    "com.larksuite.larkapp",
];

#[cfg_attr(not(windows), allow(dead_code))]
const WIN_APPDATA_PATTERNS: &[&[AppSegment]] = &[&[
    AppSegment::Literal("Roaming"),
    AppSegment::Literal("Microsoft"),
    AppSegment::Literal("Windows"),
    AppSegment::Literal("Start Menu"),
    AppSegment::Literal("Programs"),
]];

#[cfg_attr(not(windows), allow(dead_code))]
const WIN_PROGRAMDATA_PATTERNS: &[&[AppSegment]] = &[&[
    AppSegment::Literal("Microsoft"),
    AppSegment::Literal("Windows"),
    AppSegment::Literal("Start Menu"),
    AppSegment::Literal("Programs"),
]];

#[cfg_attr(not(windows), allow(dead_code))]
const WIN_DOCUMENTS_IM_PATTERNS: &[&[AppSegment]] = &[
    &[
        AppSegment::Literal("WeChat Files"),
        AppSegment::Account,
        AppSegment::Literal("FileStorage"),
        AppSegment::Literal("File"),
    ],
    &[
        AppSegment::Literal("xwechat_files"),
        AppSegment::Account,
        AppSegment::Literal("msg"),
        AppSegment::Literal("file"),
    ],
    &[
        AppSegment::Literal("xwechat_files"),
        AppSegment::Account,
        AppSegment::Literal("msg"),
        AppSegment::Literal("attach"),
    ],
    &[
        AppSegment::Literal("WXWork"),
        AppSegment::Account,
        AppSegment::Literal("Cache"),
        AppSegment::Literal("File"),
    ],
    &[
        AppSegment::Literal("Tencent Files"),
        AppSegment::Account,
        AppSegment::Literal("FileRecv"),
    ],
    &[
        AppSegment::Literal("Tencent Files"),
        AppSegment::Account,
        AppSegment::Literal("nt_qq"),
        AppSegment::Literal("nt_data"),
        AppSegment::Literal("File"),
    ],
];

fn current_home() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()));
    #[cfg(not(windows))]
    let raw = std::env::var_os("HOME").filter(|value| !value.is_empty());
    let home = raw
        .map(PathBuf::from)
        .and_then(|home| crate::absolute(&home).ok())?;
    #[cfg(windows)]
    let home = crate::platform::filesystem_spelling(&home);
    home.parent().is_some().then_some(home)
}

fn strip_segments_ascii_ci<'a>(path: &'a Path, segments: &[&str]) -> Option<&'a Path> {
    let mut parts = path.components();
    for expected in segments {
        match parts.next() {
            Some(Component::Normal(seg))
                if seg
                    .to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(expected)) => {}
            _ => return None,
        }
    }
    Some(parts.as_path())
}

fn strip_root_segments_ascii_ci<'a>(path: &'a Path, segments: &[&str]) -> Option<&'a Path> {
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return None;
    }
    strip_segments_ascii_ci(parts.as_path(), segments)
}

pub(crate) fn home_relative_tail(path: &Path) -> Option<&Path> {
    static HOME_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    home_relative_tail_with(path, HOME_DIR.get_or_init(current_home).as_deref())
}

fn home_relative_tail_with<'a>(path: &'a Path, home: Option<&Path>) -> Option<&'a Path> {
    if let Some(home) = home
        && let Some(tail) = crate::platform::strip_prefix_folded(path, home)
    {
        return Some(tail);
    }
    #[cfg(windows)]
    {
        let mut parts = path.components();
        let mut saw_root = false;
        while matches!(
            parts.clone().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) {
            if matches!(parts.next(), Some(Component::RootDir)) {
                saw_root = true;
            }
        }
        if saw_root
            && matches!(
                parts.next(),
                Some(Component::Normal(users))
                    if users.to_str().is_some_and(|s| s.eq_ignore_ascii_case("Users"))
            )
            && let Some(Component::Normal(user)) = parts.next()
        {
            let is_reserved = user.to_str().is_some_and(|name| {
                name.eq_ignore_ascii_case("Shared")
                    || name.eq_ignore_ascii_case("Deleted Users")
                    || name.eq_ignore_ascii_case("Public")
            });
            if !is_reserved {
                return Some(parts.as_path());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let mut parts = strip_root_segments_ascii_ci(path, &["Users"])
            .or_else(|| {
                strip_root_segments_ascii_ci(path, &["System", "Volumes", "Data", "Users"])
            })?
            .components();
        let user = parts.next()?;
        match user {
            Component::Normal(name)
                if name.to_str().is_none_or(|s| {
                    !s.eq_ignore_ascii_case("Shared") && !s.eq_ignore_ascii_case("Deleted Users")
                }) =>
            {
                Some(parts.as_path())
            }
            _ => None,
        }
    }
}

pub(crate) fn home_library_tail(path: &Path) -> Option<&Path> {
    let mut parts = home_relative_tail(path)?.components();
    let first = parts.next()?;
    matches!(
        first,
        Component::Normal(name) if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("Library"))
    )
    .then_some(parts.as_path())
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn home_appdata_tail(path: &Path) -> Option<&Path> {
    let mut parts = home_relative_tail(path)?.components();
    let first = parts.next()?;
    matches!(
        first,
        Component::Normal(name) if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("AppData"))
    )
    .then_some(parts.as_path())
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_programdata_tail(path: &Path) -> Option<&Path> {
    let mut parts = path.components();
    let mut saw_root = false;
    while matches!(
        parts.clone().next(),
        Some(Component::Prefix(_) | Component::RootDir)
    ) {
        if matches!(parts.next(), Some(Component::RootDir)) {
            saw_root = true;
        }
    }
    if !saw_root {
        return None;
    }
    let first = parts.next()?;
    matches!(
        first,
        Component::Normal(name) if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("ProgramData"))
    )
    .then_some(parts.as_path())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_im_documents_tail(path: &Path) -> Option<&Path> {
    let mut parts = home_relative_tail(path)?.components();
    let first = parts.next()?;
    if !matches!(
        first,
        Component::Normal(name) if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("Documents"))
    ) {
        return None;
    }
    let after_docs = parts.as_path();
    let second = parts.next()?;
    let Component::Normal(im) = second else {
        return None;
    };
    let im = im.to_str()?;
    (im.eq_ignore_ascii_case("WeChat Files")
        || im.eq_ignore_ascii_case("xwechat_files")
        || im.eq_ignore_ascii_case("WXWork")
        || im.eq_ignore_ascii_case("Tencent Files"))
    .then_some(after_docs)
}

#[cfg(windows)]
fn win_scope_ancestor(path: &Path) -> bool {
    home_appdata_tail(path).is_some_and(|p| p.as_os_str().is_empty())
        || windows_programdata_tail(path).is_some_and(|p| p.as_os_str().is_empty())
}

#[cfg(not(windows))]
fn win_scope_ancestor(_path: &Path) -> bool {
    false
}

// These directories must be traversable to reach the allowed subtrees, but
// the traversal ancestors themselves are not searchable scope entries.
pub(crate) fn scope_ancestor(path: &Path) -> bool {
    strip_root_segments_ascii_ci(path, &["System"]).is_some_and(|p| p.as_os_str().is_empty())
        || home_library_tail(path).is_some_and(|p| p.as_os_str().is_empty())
        || win_scope_ancestor(path)
}

#[cfg(windows)]
fn win_scoped_system_container(path: &Path) -> bool {
    home_appdata_tail(path).is_some()
        || windows_programdata_tail(path).is_some()
        || windows_im_documents_tail(path).is_some()
}

#[cfg(not(windows))]
fn win_scoped_system_container(_path: &Path) -> bool {
    false
}

pub(crate) fn is_scoped_system_container(path: &Path) -> bool {
    home_library_tail(path).is_some() || scope_ancestor(path) || win_scoped_system_container(path)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_windows_system_segments(at_root: bool, segments: &[&str]) -> bool {
    let mut collapsed = Vec::with_capacity(segments.len());
    for &seg in segments {
        match seg {
            "" => collapsed.push(seg),
            "." => {}
            ".." => {
                collapsed.pop();
            }
            _ => collapsed.push(seg),
        }
    }
    if at_root
        && collapsed.first().is_some_and(|first| {
            first.eq_ignore_ascii_case("windows")
                || first.eq_ignore_ascii_case("recovery")
                || first.eq_ignore_ascii_case("perflogs")
                || (first.eq_ignore_ascii_case("programdata") && collapsed.len() > 1)
        })
    {
        return true;
    }
    collapsed.iter().any(|seg| {
        seg.eq_ignore_ascii_case("$recycle.bin")
            || seg.eq_ignore_ascii_case("system volume information")
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_windows_appdata_blocked_segments(segments: &[&str]) -> bool {
    let eq = |idx: usize, expected: &str| {
        segments
            .get(idx)
            .is_some_and(|seg| seg.eq_ignore_ascii_case(expected))
    };
    (eq(0, "local") && eq(1, "microsoft") && (eq(2, "credentials") || eq(2, "vault")))
        || (eq(0, "roaming") && eq(1, "microsoft") && (eq(2, "protect") || eq(2, "credentials")))
}

#[cfg(windows)]
fn is_windows_system_path(path: &Path) -> bool {
    let mut saw_root = false;
    let mut normals = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) => {}
            Component::RootDir => saw_root = true,
            Component::Normal(seg) => normals.push(seg.to_str().unwrap_or("")),
            Component::CurDir => {}
            Component::ParentDir => {
                normals.pop();
            }
        }
    }
    is_windows_system_segments(saw_root, &normals)
}

pub(crate) fn system_path(path: &Path) -> bool {
    #[cfg(windows)]
    if is_windows_system_path(path) {
        return true;
    }
    if let Some(tail) = strip_root_segments_ascii_ci(path, &["System"]) {
        return !tail.as_os_str().is_empty()
            && strip_segments_ascii_ci(tail, &["Applications"]).is_none();
    }
    if let Some(tail) = home_library_tail(path) {
        return !tail.as_os_str().is_empty()
            && strip_segments_ascii_ci(tail, &["Mobile Documents"]).is_none()
            && strip_segments_ascii_ci(tail, &["CloudStorage"]).is_none();
    }
    #[cfg(windows)]
    if let Some(tail) = home_appdata_tail(path) {
        return !tail.as_os_str().is_empty();
    }
    #[cfg(windows)]
    if windows_im_documents_tail(path).is_some() {
        return true;
    }
    if home_relative_tail(path).is_some() {
        return false;
    }
    const SYSTEM_ROOT_PREFIXES: &[&[&str]] = &[
        &["Library"],
        &["usr"],
        &["bin"],
        &["sbin"],
        &["opt"],
        &["dev"],
        &["private", "var"],
        &["private", "etc"],
        &["private", "tmp"],
        &["cores"],
        &["Network"],
        &["Users", "Deleted Users"],
    ];
    SYSTEM_ROOT_PREFIXES
        .iter()
        .any(|segs| strip_root_segments_ascii_ci(path, segs).is_some())
}

pub(crate) fn library_sensitive_tail(path: &Path) -> Option<&Path> {
    if let Some(tail) = home_library_tail(path) {
        if !tail.as_os_str().is_empty()
            && strip_segments_ascii_ci(tail, &["Mobile Documents"]).is_none()
            && strip_segments_ascii_ci(tail, &["CloudStorage"]).is_none()
        {
            return Some(tail);
        }
        return None;
    }
    strip_root_segments_ascii_ci(path, &["Library"])
        .or_else(|| strip_root_segments_ascii_ci(path, &["System", "Library"]))
}

pub(crate) fn hard_sensitive_dot_segment(name: &str) -> bool {
    if !name.starts_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            ".ssh"
                | ".gnupg"
                | ".gpg"
                | ".aws"
                | ".kube"
                | ".docker"
                | ".azure"
                | ".gcloud"
                | ".terraform"
                | ".vault-token"
                | ".netrc"
                | ".npmrc"
                | ".yarnrc"
                | ".pypirc"
                | ".gem"
                | ".git-credentials"
                | ".pgpass"
                | ".my.cnf"
                | ".password-store"
                | ".1password"
                | ".bitwarden"
                | ".keychain"
                | ".keychains"
                | ".pki"
                | ".certs"
                | ".secrets"
                | ".credentials"
                | ".token"
                | ".tokens"
                | ".env"
                | ".git"
                | ".hg"
                | ".svn"
                | ".venv"
                | ".cargo"
                | ".gradle"
                | ".m2"
                | ".npm"
                | ".pnpm-store"
                | ".cache"
                | ".trash"
        )
}

pub(crate) fn has_dot_component(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .as_encoded_bytes()
            .first()
            .is_some_and(|&byte| byte == b'.')
    })
}

pub(crate) fn has_hard_sensitive_dot_segment(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(hard_sensitive_dot_segment)
    })
}

fn is_library_sensitive_name(name: &str) -> bool {
    ["keychains", "cookies", "caches"]
        .iter()
        .any(|sensitive| name.eq_ignore_ascii_case(sensitive))
}

fn is_wework_caches_prefix(parts: &[&str]) -> bool {
    parts.len() >= 7
        && parts[0].eq_ignore_ascii_case("Containers")
        && parts[1].eq_ignore_ascii_case("com.tencent.WeWorkMac")
        && parts[2].eq_ignore_ascii_case("Data")
        && parts[3].eq_ignore_ascii_case("Documents")
        && parts[4].eq_ignore_ascii_case("Profiles")
        && AppSegment::NonDot.matches(parts[5])
        && parts[6].eq_ignore_ascii_case("Caches")
}

fn is_wework_caches_files_tail(components: &[&str]) -> bool {
    is_wework_caches_prefix(components)
        && components
            .get(7)
            .is_some_and(|seg| seg.eq_ignore_ascii_case("Files"))
}

pub(crate) fn is_wework_caches_traversal_ancestor(path: &Path) -> bool {
    home_library_tail(path)
        .and_then(normal_utf8_components)
        .is_some_and(|parts| parts.len() == 7 && is_wework_caches_prefix(&parts))
}

/// Returns the component index in `path.components()` of the single carved-out
/// WeWork cache segment when `path` is under:
/// - macOS: `.../Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/<NonDot>/Caches/Files[/...]` (`INV-10`)
/// - Windows: `.../WXWork/<Account>/Cache/File[/...]`
///
/// Sibling folders under `Caches`/`Cache` (e.g. `OtherCache`, `Image`) and
/// nested `cache`/`caches` directories below `Files`/`File` do NOT match and
/// remain excluded.
pub(crate) fn wework_carved_cache_component_index(path: &Path) -> Option<usize> {
    let raw_parts: Vec<Option<&str>> = path
        .components()
        .map(|part| match part {
            Component::Normal(seg) => seg.to_str(),
            _ => None,
        })
        .collect();
    for start in 0..raw_parts.len() {
        if start + 8 <= raw_parts.len()
            && let (Some(c0), Some(c1), Some(c2), Some(c3), Some(c4), Some(c5), Some(c6), Some(c7)) = (
                raw_parts[start],
                raw_parts[start + 1],
                raw_parts[start + 2],
                raw_parts[start + 3],
                raw_parts[start + 4],
                raw_parts[start + 5],
                raw_parts[start + 6],
                raw_parts[start + 7],
            )
            && is_wework_caches_files_tail(&[c0, c1, c2, c3, c4, c5, c6, c7])
        {
            return Some(start + 6);
        }
        if start + 4 <= raw_parts.len()
            && let (Some(w0), Some(w1), Some(w2), Some(w3)) = (
                raw_parts[start],
                raw_parts[start + 1],
                raw_parts[start + 2],
                raw_parts[start + 3],
            )
            && w0.eq_ignore_ascii_case("WXWork")
            && AppSegment::Account.matches(w1)
            && w2.eq_ignore_ascii_case("Cache")
            && w3.eq_ignore_ascii_case("File")
        {
            return Some(start + 2);
        }
    }
    None
}

pub(crate) fn has_library_sensitive_tail(path: &Path) -> bool {
    if let Some(tail) = library_sensitive_tail(path) {
        if home_library_tail(path).is_some()
            && let Some(parts) = normal_utf8_components(tail)
            && is_wework_caches_files_tail(&parts)
        {
            return parts
                .iter()
                .enumerate()
                .any(|(idx, part)| idx != 6 && is_library_sensitive_name(part));
        }
        return tail.components().any(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(is_library_sensitive_name)
        });
    }
    #[cfg(windows)]
    if let Some(tail) = home_appdata_tail(path) {
        let prefix: Vec<&str> = tail
            .components()
            .take(4)
            .filter_map(|part| match part {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect();
        return is_windows_appdata_blocked_segments(&prefix);
    }
    false
}

fn is_wechat_container_marker(name: &str) -> bool {
    ["com.tencent.xinwechat", "xwechat_files", "wechat files"]
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker))
}

pub(crate) fn has_im_internal_segment(path: &Path) -> bool {
    let mut in_im_container = false;
    for part in path.components() {
        let Some(name) = part.as_os_str().to_str() else {
            continue;
        };
        if !in_im_container {
            if IM_CONTAINER_MARKERS
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
            {
                in_im_container = true;
            }
        } else if name.eq_ignore_ascii_case("db_storage") {
            return true;
        }
    }
    false
}

/// Gate 1 unbypassable IM content & image indexing guard.
///
/// Inside any `IM_CONTAINER_MARKERS` subtree, ALWAYS excludes `db_storage`,
/// `cache`, `caches`, `temp`, `tmp`, and WeChat `Thumb`/`Thumbs` directories
/// from content & image indexing even if the user explicitly adds the IM
/// container root (e.g. `.../xwechat_files`) to `content_roots`, while
/// preserving the WeWork `Caches/Files` (`INV-10`) and Windows
/// `WXWork/<account>/Cache/File` carve-outs.
pub(crate) fn has_im_content_internal_segment(path: &Path) -> bool {
    let carved_idx = wework_carved_cache_component_index(path);
    let mut in_im_container = false;
    let mut in_wechat_container = false;
    for (idx, part) in path.components().enumerate() {
        let Some(name) = part.as_os_str().to_str() else {
            continue;
        };
        if !in_im_container {
            if IM_CONTAINER_MARKERS
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
            {
                in_im_container = true;
                in_wechat_container = is_wechat_container_marker(name);
            }
            continue;
        }
        if !in_wechat_container && is_wechat_container_marker(name) {
            in_wechat_container = true;
        }
        if name.eq_ignore_ascii_case("db_storage") {
            return true;
        }
        if Some(idx) == carved_idx {
            continue;
        }
        if name.eq_ignore_ascii_case("cache")
            || name.eq_ignore_ascii_case("caches")
            || name.eq_ignore_ascii_case("temp")
            || name.eq_ignore_ascii_case("tmp")
        {
            return true;
        }
        if in_wechat_container
            && (name.eq_ignore_ascii_case("thumb") || name.eq_ignore_ascii_case("thumbs"))
        {
            return true;
        }
    }
    false
}

pub(crate) fn is_sensitive_credential_file(path: &Path) -> bool {
    #[cfg(windows)]
    let in_app_store = home_library_tail(path).is_some()
        || home_appdata_tail(path).is_some_and(|tail| {
            let mut parts = tail.components();
            !(matches!(
                parts.next(),
                Some(Component::Normal(a)) if a.to_str().is_some_and(|s| s.eq_ignore_ascii_case("Local"))
            ) && matches!(
                parts.next(),
                Some(Component::Normal(b)) if b.to_str().is_some_and(|s| s.eq_ignore_ascii_case("Temp"))
            ))
        });
    #[cfg(not(windows))]
    let in_app_store = home_library_tail(path).is_some();
    if !has_dot_component(path) && !in_app_store {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "auth.json"
            | "auth.json.lock"
            | "auth.lock"
            | "oauth_creds.json"
            | "google_accounts.json"
            | "credentials.json"
            | "credentials.yaml"
            | "credentials.yml"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
    ) || lower.starts_with("mcp-oauth-tokens")
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "pem" | "key" | "p12" | "pfx" | "kdbx"
                )
            })
}

pub(crate) fn sensitive_path(path: &Path) -> bool {
    has_dot_component(path)
        || has_library_sensitive_tail(path)
        || has_im_internal_segment(path)
        || is_sensitive_credential_file(path)
}

fn normal_utf8_components(path: &Path) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(s) => parts.push(s.to_str()?),
            _ => return None,
        }
    }
    Some(parts)
}

fn has_dot_slice(parts: &[&str]) -> bool {
    parts.iter().any(|part| part.starts_with('.'))
}

impl AppSegment {
    fn matches(self, seg: &str) -> bool {
        match self {
            Self::Literal(expected) => seg.eq_ignore_ascii_case(expected),
            Self::Account => {
                Self::NonDot.matches(seg)
                    && !seg.eq_ignore_ascii_case("all_users")
                    && !seg.eq_ignore_ascii_case("all users")
                    && !seg.eq_ignore_ascii_case("cache")
                    && !seg.eq_ignore_ascii_case("temp")
            }
            Self::NonDot => {
                !seg.is_empty()
                    && !seg.starts_with('.')
                    && !is_library_sensitive_name(seg)
                    && !seg.eq_ignore_ascii_case("db_storage")
            }
        }
    }
}

fn match_curated_tail<T>(
    tail: &Path,
    patterns: &[&[T]],
    matches_seg: impl Fn(&T, &str) -> bool,
) -> Option<CuratedMatch> {
    if tail.as_os_str().is_empty() {
        return None;
    }
    let parts = normal_utf8_components(tail)?;
    let mut strict_prefix = false;
    for pattern in patterns {
        if parts.len() < pattern.len() {
            if parts
                .iter()
                .zip(pattern.iter())
                .all(|(part, expected)| matches_seg(expected, part))
            {
                strict_prefix = true;
            }
        } else if parts[..pattern.len()]
            .iter()
            .zip(pattern.iter())
            .all(|(part, expected)| matches_seg(expected, part))
            && !has_dot_slice(&parts[pattern.len()..])
        {
            return Some(CuratedMatch::Allowed);
        }
    }
    strict_prefix.then_some(CuratedMatch::TraversalAncestor)
}

pub(crate) fn curated_harness_match(path: &Path) -> Option<CuratedMatch> {
    let tail = home_relative_tail(path)?;
    match_curated_tail(tail, HARNESS_PREFIXES, |expected, part| {
        part.eq_ignore_ascii_case(expected)
    })
}

pub(crate) fn curated_app_match(path: &Path) -> Option<CuratedMatch> {
    if let Some(tail) = home_library_tail(path) {
        return match_curated_tail(tail, APP_PATTERNS, |expected, part| expected.matches(part));
    }
    #[cfg(windows)]
    {
        if let Some(tail) = home_appdata_tail(path) {
            return match_curated_tail(tail, WIN_APPDATA_PATTERNS, |expected, part| {
                expected.matches(part)
            });
        }
        if let Some(tail) = windows_programdata_tail(path) {
            return match_curated_tail(tail, WIN_PROGRAMDATA_PATTERNS, |expected, part| {
                expected.matches(part)
            });
        }
        if let Some(tail) = windows_im_documents_tail(path) {
            return match_curated_tail(tail, WIN_DOCUMENTS_IM_PATTERNS, |expected, part| {
                expected.matches(part)
            });
        }
    }
    None
}

fn leaf_exists_unfollowed(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_dir() || meta.is_file() || meta.file_type().is_symlink())
}

fn dir_exists_unfollowed(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn expand_app_pattern(current: PathBuf, remaining: &[AppSegment], out: &mut BTreeSet<PathBuf>) {
    if remaining.is_empty() {
        if leaf_exists_unfollowed(&current) {
            out.insert(current);
        }
        return;
    }
    let literal_count = remaining
        .iter()
        .take_while(|seg| matches!(seg, AppSegment::Literal(_)))
        .count();
    if literal_count > 0 {
        let mut next = current;
        for seg in &remaining[..literal_count] {
            if let AppSegment::Literal(name) = seg {
                next.push(name);
            }
        }
        let rest = &remaining[literal_count..];
        if rest.is_empty() {
            if leaf_exists_unfollowed(&next) {
                out.insert(next);
            }
        } else if dir_exists_unfollowed(&next) {
            expand_app_pattern(next, rest, out);
        }
        return;
    }
    let wildcard = remaining[0];
    let rest = &remaining[1..];
    let Ok(entries) = fs::read_dir(&current) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if wildcard.matches(name) {
            expand_app_pattern(entry.path(), rest, out);
        }
    }
}

pub(crate) fn collect_default_seed_paths_under(
    home: &Path,
    allows: impl Fn(&Path) -> bool,
    is_traversal_ancestor: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut candidates = BTreeSet::new();
    for prefix in HARNESS_PREFIXES {
        let mut path = home.to_path_buf();
        for seg in *prefix {
            path.push(seg);
        }
        if leaf_exists_unfollowed(&path) {
            candidates.insert(path);
        }
    }
    let library = home.join("Library");
    if dir_exists_unfollowed(&library) {
        for pattern in APP_PATTERNS {
            expand_app_pattern(library.clone(), pattern, &mut candidates);
        }
    }
    #[cfg(windows)]
    {
        let appdata = home.join("AppData");
        if dir_exists_unfollowed(&appdata) {
            for pattern in WIN_APPDATA_PATTERNS {
                expand_app_pattern(appdata.clone(), pattern, &mut candidates);
            }
        }
        let documents = home.join("Documents");
        if dir_exists_unfollowed(&documents) {
            for pattern in WIN_DOCUMENTS_IM_PATTERNS {
                expand_app_pattern(documents.clone(), pattern, &mut candidates);
            }
        }
    }
    candidates
        .into_iter()
        .filter(|path| allows(path) && !is_traversal_ancestor(path))
        .collect()
}

pub(crate) fn collect_default_seed_paths(
    allows: impl Fn(&Path) -> bool,
    is_traversal_ancestor: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let Some(home) = current_home() else {
        return Vec::new();
    };
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut seeds = collect_default_seed_paths_under(&home, &allows, &is_traversal_ancestor);
    #[cfg(windows)]
    {
        let program_data = std::env::var_os("ProgramData")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .and_then(|path| crate::absolute(&path).ok())
            .unwrap_or_else(|| crate::default_volume_root().join("ProgramData"));
        if dir_exists_unfollowed(&program_data) {
            let mut extra = BTreeSet::new();
            for pattern in WIN_PROGRAMDATA_PATTERNS {
                expand_app_pattern(program_data.clone(), pattern, &mut extra);
            }
            for path in extra {
                if allows(&path) && !is_traversal_ancestor(&path) && !seeds.contains(&path) {
                    seeds.push(path);
                }
            }
            seeds.sort();
        }
    }
    seeds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_system_segment_guard_blocks_os_dirs_and_allows_user_windows_folder() {
        assert!(is_windows_system_segments(true, &["Windows"]));
        assert!(is_windows_system_segments(
            true,
            &["windows", "System32", "cmd.exe"]
        ));
        assert!(is_windows_system_segments(true, &["$Recycle.Bin", "S-1-5"]));
        assert!(is_windows_system_segments(
            true,
            &["system volume information", "WPSettings.dat"]
        ));
        assert!(is_windows_system_segments(
            true,
            &["Users", "alice", "$RECYCLE.BIN", "item"]
        ));
        assert!(!is_windows_system_segments(
            true,
            &["Users", "alice", "Projects", "Windows", "notes.md"]
        ));
        assert!(!is_windows_system_segments(false, &["Windows", "System32"]));
        // INV-09: lexical '.' and '..' collapsing on Windows segment classification.
        assert!(is_windows_system_segments(
            true,
            &["Users", "alice", "..", "..", "Windows", "System32"]
        ));
        assert!(is_windows_system_segments(
            true,
            &[".", "Users", "..", "windows"]
        ));
        assert!(!is_windows_system_segments(
            true,
            &["Windows", "..", "Users", "alice", "notes.md"]
        ));
        assert!(!is_windows_system_segments(
            true,
            &["$Recycle.Bin", "..", "Users", "alice"]
        ));
        assert!(is_windows_system_segments(
            true,
            &["Users", "alice", "..", "$RECYCLE.BIN", "item"]
        ));
        assert!(is_windows_system_segments(true, &["Recovery", "WindowsRE"]));
        assert!(is_windows_system_segments(true, &["PerfLogs", "Admin"]));
        assert!(!is_windows_system_segments(
            true,
            &["Users", "alice", "Recovery", "note.txt"]
        ));
        assert!(!is_windows_system_segments(true, &["ProgramData"]));
        assert!(is_windows_system_segments(
            true,
            &["ProgramData", "Package Cache"]
        ));
    }

    #[test]
    fn macos_system_and_library_paths_match_ascii_case_insensitively() {
        for blocked in [
            "/system/Library/PrefPane",
            "/LIBRARY/Installer.db",
            "/library/Caches/x.db",
            "/USR/bin/env",
            "/Private/Var/db",
            "/PRIVATE/TMP/scratch",
            "/network/Servers",
            "/users/deleted users/old/doc.txt",
            "/users/alice/library/Caches/app.db",
            "/Users/alice/LIBRARY/Application Support/app/data",
        ] {
            assert!(system_path(Path::new(blocked)), "missed {blocked}");
        }
        for allowed in [
            "/system",
            "/system/applications",
            "/SYSTEM/APPLICATIONS/Preview.app",
            "/users/alice/library",
            "/users/alice/library/cloudstorage/OneDrive/doc.md",
            "/Users/alice/LIBRARY/Mobile Documents/com~apple~CloudDocs/doc.md",
        ] {
            assert!(!system_path(Path::new(allowed)), "blocked {allowed}");
        }
        assert!(scope_ancestor(Path::new("/system")));
        assert!(scope_ancestor(Path::new("/users/alice/library")));
        assert_eq!(
            library_sensitive_tail(Path::new("/library/Caches/foo")),
            Some(Path::new("Caches/foo"))
        );
        assert_eq!(
            library_sensitive_tail(Path::new("/system/library/Keychains/x")),
            Some(Path::new("Keychains/x"))
        );
        assert_eq!(
            library_sensitive_tail(Path::new("/users/alice/library/Caches/foo")),
            Some(Path::new("Caches/foo"))
        );
        assert_eq!(
            library_sensitive_tail(Path::new("/users/alice/library/cloudstorage/OneDrive/foo")),
            None
        );
        assert_eq!(
            library_sensitive_tail(Path::new(
                "/Users/alice/Library/mobile documents/iCloud/foo"
            )),
            None
        );
        assert_eq!(
            home_library_tail(Path::new("/users/alice/library/Preferences/x")),
            Some(Path::new("Preferences/x"))
        );
        assert_eq!(
            home_relative_tail(Path::new("/users/shared/.codex/skills")),
            None
        );

        #[cfg(target_os = "macos")]
        {
            let custom_home = Path::new("/Volumes/Homes/\u{00c5}lice");
            assert_eq!(
                home_relative_tail_with(
                    Path::new("/volumes/homes/A\u{030a}lice/library/Caches/x"),
                    Some(custom_home),
                ),
                Some(Path::new("library/Caches/x"))
            );
        }
    }

    #[test]
    fn windows_appdata_blocked_and_curated_patterns_match_cross_platform() {
        for blocked in [
            &["Roaming", "Microsoft", "Protect", "S-1-5-21"][..],
            &["Local", "Microsoft", "Credentials", "blob"],
            &["Roaming", "Microsoft", "Credentials", "blob"],
            &["Local", "Microsoft", "Vault", "Policy.vpol"],
        ] {
            assert!(
                is_windows_appdata_blocked_segments(blocked),
                "expected blocked: {blocked:?}"
            );
        }
        for allowed in [
            &["Local", "Temp"][..],
            &["Local", "Temp", "nested", "a.tmp"],
            &["local", "crashdumps", "app.dmp"],
            &["Local", "Microsoft", "Windows", "INetCache", "x"],
            &[
                "Local",
                "Microsoft",
                "Windows",
                "WebCache",
                "WebCacheV01.dat",
            ],
            &["Roaming", "Microsoft", "Windows", "Start Menu", "Programs"],
            &["Roaming", "Microsoft"],
            &["Local", "Microsoft", "Windows"],
            &["Local", "MyApp", "data.db"],
        ] {
            assert!(
                !is_windows_appdata_blocked_segments(allowed),
                "unexpectedly hard-blocked: {allowed:?}"
            );
        }

        let match_segs = |tail: &str, patterns: &[&[AppSegment]]| {
            match_curated_tail(Path::new(tail), patterns, |expected, part| {
                expected.matches(part)
            })
        };
        assert_eq!(
            match_segs("Roaming/Microsoft/Windows", WIN_APPDATA_PATTERNS),
            Some(CuratedMatch::TraversalAncestor)
        );
        assert_eq!(
            match_segs(
                "Roaming/Microsoft/Windows/Start Menu/Programs/Code.lnk",
                WIN_APPDATA_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs("Roaming/Microsoft/Protect", WIN_APPDATA_PATTERNS),
            None
        );
        assert_eq!(
            match_segs("Microsoft/Windows/Start Menu", WIN_PROGRAMDATA_PATTERNS),
            Some(CuratedMatch::TraversalAncestor)
        );
        assert_eq!(
            match_segs(
                "Microsoft/Windows/Start Menu/Programs/Chrome.lnk",
                WIN_PROGRAMDATA_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs("Package Cache/pkg.msi", WIN_PROGRAMDATA_PATTERNS),
            None
        );
        assert_eq!(
            match_segs("WeChat Files/wxid_1/FileStorage", WIN_DOCUMENTS_IM_PATTERNS),
            Some(CuratedMatch::TraversalAncestor)
        );
        assert_eq!(
            match_segs(
                "WeChat Files/wxid_1/FileStorage/File/2026-12/contract.pdf",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs("WeChat Files/All Users/config", WIN_DOCUMENTS_IM_PATTERNS),
            None
        );
        assert_eq!(
            match_segs("WeChat Files/wxid_1/Msg/MSG0.db", WIN_DOCUMENTS_IM_PATTERNS),
            None
        );
        assert_eq!(
            match_segs(
                "xwechat_files/wxid_1/msg/file/spec.docx",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs(
                "xwechat_files/wxid_1/msg/attach/img.png",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs(
                "xwechat_files/all_users/msg/file/x.pdf",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            None
        );
        assert_eq!(
            match_segs(
                "WXWork/16888/Cache/File/deck.pptx",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs(
                "WXWork/16888/Cache/Image/thumb.jpg",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            None
        );
        assert_eq!(
            match_segs(
                "Tencent Files/10001/FileRecv/a.zip",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            match_segs(
                "Tencent Files/All Users/QQ/x.dat",
                WIN_DOCUMENTS_IM_PATTERNS
            ),
            None
        );
        assert_eq!(
            match_segs("Tencent Files/10001/Msg3.0.db", WIN_DOCUMENTS_IM_PATTERNS),
            None
        );
    }

    #[test]
    fn gate1_im_content_internal_guard_blocks_internals_and_preserves_wework_carveout() {
        for blocked in [
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/db_storage/msg.db",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/cache/a.png",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/temp/a.txt",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/tmp/a.jpg",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/msg/attach/Thumb/t.jpg",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/msg/attach/Thumbs/t.png",
            "/Users/alice/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/OtherCache/x.png",
            "/Users/alice/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/Files/cache/nested.txt",
            "/Users/alice/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/Files/temp/nested.txt",
            "/Users/alice/Documents/WXWork/16888/Cache/Image/thumb.jpg",
            "/Users/alice/Library/Containers/com.tencent.qq/Data/Documents/cache/c.txt",
        ] {
            assert!(
                has_im_content_internal_segment(Path::new(blocked)),
                "Gate 1 missed IM internal path: {blocked}"
            );
        }
        for allowed in [
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/msg/file/2026-12/contract.pdf",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_1/msg/attach/2026-12/photo.png",
            "/Users/alice/Library/Containers/com.tencent.xinWeChat/Data/Library/Application Support/com.tencent.xinWeChat/2.0b/abcd/Message/MessageTemp/chat99/File/spec.docx",
            "/Users/alice/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/Files/2026-12/deck.pptx",
            "/Users/alice/Documents/WXWork/16888/Cache/File/deck.pptx",
            "/Users/alice/Library/Containers/com.tencent.qq/Data/Documents/notes.txt",
        ] {
            assert!(
                !has_im_content_internal_segment(Path::new(allowed)),
                "Gate 1 falsely blocked allowed IM file: {allowed}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_path_and_home_tail_handle_slashes_and_backslashes() {
        assert!(system_path(Path::new(r"C:\Windows\System32\notepad.exe")));
        assert!(system_path(Path::new("C:/Windows/win.ini")));
        assert!(system_path(Path::new(r"C:\Recovery\WindowsRE\Winre.wim")));
        assert!(system_path(Path::new(r"C:\PerfLogs\Admin\trace.etl")));
        assert!(system_path(Path::new(r"D:\$Recycle.Bin\S-1-5-21")));
        assert!(system_path(Path::new(
            r"C:\System Volume Information\IndexerVolumeGuid"
        )));
        assert!(system_path(Path::new(
            r"C:\Users\alice\..\..\Windows\System32\notepad.exe"
        )));
        assert!(system_path(Path::new(r"C:\.\Windows\win.ini")));
        assert!(system_path(Path::new(r"D:\Temp\..\$Recycle.Bin\S-1")));
        assert!(!system_path(Path::new(
            r"C:\Windows\..\Users\alice\notes.md"
        )));
        assert!(scope_ancestor(Path::new(r"C:\ProgramData")));
        assert!(scope_ancestor(Path::new(r"C:\Users\alice\AppData")));
        assert!(!system_path(Path::new(r"C:\ProgramData")));
        assert!(!system_path(Path::new(r"C:\Users\alice\AppData")));
        assert!(system_path(Path::new(
            r"C:\ProgramData\Package Cache\x.msi"
        )));
        assert!(system_path(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\foo.tmp"
        )));
        assert!(has_library_sensitive_tail(Path::new(
            r"C:\Users\alice\AppData\Roaming\Microsoft\Protect\S-1-5-21\key"
        )));
        assert!(!system_path(Path::new(
            r"C:\Users\alice\Documents\Windows\plan.md"
        )));
        assert!(!system_path(Path::new(
            r"C:\Users\alice\Documents\MyReport.docx"
        )));
        assert_eq!(
            curated_app_match(Path::new(
                r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Chrome.lnk"
            )),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            curated_app_match(Path::new(
                r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Code.lnk"
            )),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            curated_app_match(Path::new(
                r"C:\Users\alice\Documents\WeChat Files\wxid_1\FileStorage\File\a.pdf"
            )),
            Some(CuratedMatch::Allowed)
        );
        assert_eq!(
            home_relative_tail(Path::new(r"C:\Users\alice\.codex\skills")),
            Some(Path::new(r".codex\skills"))
        );
        assert_eq!(
            home_relative_tail(Path::new("C:/Users/alice/.codex/skills")),
            Some(Path::new(".codex/skills"))
        );
    }
}
