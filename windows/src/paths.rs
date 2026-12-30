//! Portable and per-user path resolution for `lumen-win`.

pub use lumen_win_foundation::paths::*;

use std::path::{Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
