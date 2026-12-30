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

/// Returns `true` when `path` is a local regular file (neither a symlink/reparse point nor a cloud placeholder).
pub fn is_regular_non_reparse_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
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
    !meta.file_type().is_symlink() && meta.is_file()
}

pub fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

pub fn default_per_user_data_dir() -> PathBuf {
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

/// Returns the active EmbeddingGemma 2 asset directory (`<lumen_data_dir>/Gemma2`).
pub fn gemma_home() -> PathBuf {
    lumen_data_dir().join("Gemma2")
}

/// Returns the active WebView2 user-data directory (`<lumen_data_dir>/WebView2`).
pub fn webview_user_data_dir() -> PathBuf {
    lumen_data_dir().join("WebView2")
}
