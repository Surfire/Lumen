//! Portable and per-user path resolution for `lumen-win`.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
#[cfg(windows)]
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
#[cfg(windows)]
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

pub(crate) fn is_regular_non_reparse_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if (attrs
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0
        {
            return false;
        }
    }
    true
}

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

fn default_per_user_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            return dir.join("Lumen");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            return profile.join("AppData").join("Local").join("Lumen");
        }
    }
    let base = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(".lumen")
}

/// Returns `true` when `exe_dir` contains a local non-symlink `portable.flag` or `lumen.portable` marker file.
pub fn is_portable_in_dir(exe_dir: &Path) -> bool {
    if exe_dir.as_os_str().is_empty() {
        return false;
    }
    is_regular_non_reparse_file(&exe_dir.join("portable.flag"))
        || is_regular_non_reparse_file(&exe_dir.join("lumen.portable"))
}

/// Returns `true` when the running executable directory is configured for portable mode.
pub fn is_portable() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(is_portable_in_dir))
        .unwrap_or(false)
}

/// Resolves the Lumen data directory for an optional executable directory, using `<exe_dir>/data`
/// in portable mode and the per-user data directory otherwise.
pub fn resolve_data_dir_for(exe_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = exe_dir.filter(|dir| is_portable_in_dir(dir)) {
        return dir.join("data");
    }
    default_per_user_data_dir()
}

/// Returns the active Lumen application data root (portable `<exe_dir>/data` or per-user default).
pub fn lumen_data_dir() -> PathBuf {
    resolve_data_dir_for(current_exe_dir().as_deref())
}

pub(crate) fn resolve_database_path_for(exe_dir: Option<&Path>) -> PathBuf {
    if exe_dir.is_some_and(is_portable_in_dir) {
        resolve_data_dir_for(exe_dir).join("index.sqlite")
    } else {
        lumen::standard_database()
    }
}

/// Returns the active SQLite index database path (portable `<exe_dir>/data/index.sqlite` or `lumen::standard_database()`).
pub fn database_path() -> PathBuf {
    resolve_database_path_for(current_exe_dir().as_deref())
}

/// Returns the active EmbeddingGemma 2 asset directory (`<lumen_data_dir>/Gemma2`).
pub fn gemma_home() -> PathBuf {
    lumen_data_dir().join("Gemma2")
}

/// Returns the active WebView2 user-data directory (`<lumen_data_dir>/WebView2`).
pub fn webview_user_data_dir() -> PathBuf {
    lumen_data_dir().join("WebView2")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-paths-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn detects_portable_flags_and_rejects_directories_and_symlinks() {
        let root = unique_temp_dir("flags");
        let dir_a = root.join("flag-a");
        let dir_b = root.join("flag-b");
        let dir_bad = root.join("flag-dir");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::create_dir_all(dir_bad.join("portable.flag")).unwrap();

        assert!(!is_portable_in_dir(Path::new("")));
        assert!(!is_portable_in_dir(&dir_a));
        assert!(!is_portable_in_dir(&dir_bad));

        fs::write(dir_a.join("portable.flag"), b"").unwrap();
        assert!(is_portable_in_dir(&dir_a));
        assert_eq!(resolve_data_dir_for(Some(&dir_a)), dir_a.join("data"));
        assert_eq!(
            resolve_database_path_for(Some(&dir_a)),
            dir_a.join("data").join("index.sqlite")
        );

        fs::write(dir_b.join("lumen.portable"), b"portable=1\n").unwrap();
        assert!(is_portable_in_dir(&dir_b));
        assert_eq!(resolve_data_dir_for(Some(&dir_b)), dir_b.join("data"));

        #[cfg(unix)]
        {
            let dir_sym = root.join("flag-sym");
            fs::create_dir_all(&dir_sym).unwrap();
            std::os::unix::fs::symlink(dir_a.join("portable.flag"), dir_sym.join("portable.flag"))
                .unwrap();
            assert!(
                !is_portable_in_dir(&dir_sym),
                "symlinked portable.flag must be rejected"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn non_portable_resolves_to_per_user_defaults() {
        let root = unique_temp_dir("non-portable");
        fs::create_dir_all(&root).unwrap();

        assert!(!is_portable_in_dir(&root));
        assert_eq!(resolve_data_dir_for(None), default_per_user_data_dir());
        assert_eq!(
            resolve_data_dir_for(Some(&root)),
            default_per_user_data_dir()
        );
        assert_eq!(
            resolve_database_path_for(Some(&root)),
            lumen::standard_database()
        );

        assert!(!is_portable());
        assert_eq!(lumen_data_dir(), default_per_user_data_dir());
        assert_eq!(database_path(), lumen::standard_database());
        assert_eq!(gemma_home(), lumen_data_dir().join("Gemma2"));
        assert_eq!(webview_user_data_dir(), lumen_data_dir().join("WebView2"));

        let _ = fs::remove_dir_all(&root);
    }
}
