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
    "com.tencent.weworkmac",
    "88l2q4487u.weworkmac",
    "com.tencent.qq",
    "com.alibaba.dingtalkmac",
    "com.bytedance.feishu",
    "com.larksuite.larkapp",
];

fn current_home() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()));
    #[cfg(not(windows))]
    let raw = std::env::var_os("HOME").filter(|value| !value.is_empty());
    raw.map(PathBuf::from)
        .and_then(|home| crate::absolute(&home).ok())
        .filter(|home| home.parent().is_some())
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

// These directories must be traversable to reach the allowed subtrees, but
// the traversal ancestors themselves are not searchable scope entries.
pub(crate) fn scope_ancestor(path: &Path) -> bool {
    strip_root_segments_ascii_ci(path, &["System"]).is_some_and(|p| p.as_os_str().is_empty())
        || home_library_tail(path).is_some_and(|p| p.as_os_str().is_empty())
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
        && collapsed
            .first()
            .is_some_and(|first| first.eq_ignore_ascii_case("windows"))
    {
        return true;
    }
    collapsed.iter().any(|seg| {
        seg.eq_ignore_ascii_case("$recycle.bin")
            || seg.eq_ignore_ascii_case("system volume information")
    })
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

pub(crate) fn has_library_sensitive_tail(path: &Path) -> bool {
    let Some(tail) = library_sensitive_tail(path) else {
        return false;
    };
    if home_library_tail(path).is_some()
        && let Some(parts) = normal_utf8_components(tail)
        && is_wework_caches_files_tail(&parts)
    {
        return parts
            .iter()
            .enumerate()
            .any(|(idx, part)| idx != 6 && is_library_sensitive_name(part));
    }
    tail.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(is_library_sensitive_name)
    })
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

pub(crate) fn is_sensitive_credential_file(path: &Path) -> bool {
    if !has_dot_component(path) && home_library_tail(path).is_none() {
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
    let tail = home_library_tail(path)?;
    match_curated_tail(tail, APP_PATTERNS, |expected, part| expected.matches(part))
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
    collect_default_seed_paths_under(&home, allows, is_traversal_ancestor)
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

    #[cfg(windows)]
    #[test]
    fn windows_system_path_and_home_tail_handle_slashes_and_backslashes() {
        assert!(system_path(Path::new(r"C:\Windows\System32\notepad.exe")));
        assert!(system_path(Path::new("C:/Windows/win.ini")));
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
        assert!(!system_path(Path::new(
            r"C:\Users\alice\Documents\Windows\plan.md"
        )));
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
