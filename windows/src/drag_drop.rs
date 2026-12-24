//! Native OLE file drag-out (`DoDragDrop` + `BHID_DataObject`) with strict zero-hydration cloud guards.

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const MAX_AGENT_FILES: usize = 32;

enum FileRejection {
    Network,
    Symlink,
    Cloud,
    Invalid,
}

/// Validates that `path` is an existing resident local file or folder safe for OLE drag-out.
///
/// Strictly rejects missing paths, UNC/network paths, symlinks, disallowed reparse points,
/// and cloud-only OneDrive/iCloud/File Provider placeholders without hydrating file content.
pub fn validate_draggable_local_file(path: &Path) -> Result<PathBuf> {
    local_drag_path(&path.to_string_lossy()).map_err(|why| {
        anyhow::anyhow!(match why {
            FileRejection::Network => "network or UNC paths cannot be dragged from Lumen",
            FileRejection::Symlink => "symlinks cannot be dragged",
            FileRejection::Cloud =>
                "online-only cloud placeholder cannot be dragged without downloading",
            FileRejection::Invalid => "only readable local files or folders can be dragged",
        })
    })
}

fn local_drag_path(raw: &str) -> Result<PathBuf, FileRejection> {
    let trimmed = raw.trim();
    if is_disallowed_unc_path(trimmed) {
        return Err(FileRejection::Network);
    }
    let candidate = Path::new(trimmed);
    if !candidate.is_absolute() {
        return Err(FileRejection::Invalid);
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        use windows_core::PCWSTR;
        let Some(Component::Prefix(prefix)) = candidate.components().next() else {
            return Err(FileRejection::Invalid);
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return Err(FileRejection::Network);
        };
        // Drive letters can also point at network shares.
        let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
        const DRIVE_REMOTE: u32 = 4;
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == DRIVE_REMOTE {
            return Err(FileRejection::Network);
        }
    }
    let meta = fs::symlink_metadata(candidate).map_err(|_| FileRejection::Invalid)?;
    if meta.file_type().is_symlink() {
        return Err(FileRejection::Symlink);
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(FileRejection::Invalid);
    }
    if crate::preview::metadata_is_cloud_placeholder_or_disallowed(candidate, &meta) {
        return Err(FileRejection::Cloud);
    }
    Ok(strip_verbatim_local_drive(trimmed))
}

/// Validates dropped local file paths for the Personal AI Agent composer without hydrating
/// cloud-only placeholders. Returns `(accepted_paths, rejected_files)` with case-insensitive
/// deduplication capped at 32 items.
pub fn validate_agent_dropped_files(
    paths: &[String],
) -> (Vec<String>, Vec<crate::protocol::AgentRejectedFile>) {
    use std::collections::HashSet;

    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut seen = HashSet::new();

    for raw in paths.iter().take(MAX_AGENT_FILES) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dedup_key = trimmed.to_ascii_lowercase();
        if !seen.insert(dedup_key) {
            continue;
        }
        let name = trimmed
            .rsplit(['\\', '/'])
            .find(|seg| !seg.is_empty())
            .unwrap_or(trimmed)
            .to_string();

        let path = if lumen::agent::policy::is_blocked_agent_path(Path::new(trimmed)) {
            Err(FileRejection::Invalid)
        } else {
            local_drag_path(trimmed)
        };
        match path {
            Ok(clean) => {
                accepted.push(clean.to_string_lossy().into_owned());
            }
            Err(why) => {
                let reason = match why {
                    FileRejection::Cloud => "cloud_placeholder",
                    FileRejection::Symlink => "symlink",
                    FileRejection::Network => "network_path",
                    FileRejection::Invalid => "invalid",
                };
                rejected.push(crate::protocol::AgentRejectedFile {
                    path: trimmed.to_string(),
                    name,
                    reason: reason.to_string(),
                });
            }
        }
    }

    (accepted, rejected)
}

/// Recheck at Send: a drop can have been evicted, deleted or replaced, and
/// indexed mentions arrive without a prior filesystem check. Never send a
/// partial selection when the user asked the model to consider all of it.
pub(crate) fn validate_agent_turn_files(paths: Vec<String>) -> Option<Vec<String>> {
    if paths.is_empty() {
        return Some(paths);
    }
    if paths.len() > MAX_AGENT_FILES {
        return None;
    }
    let (accepted, rejected) = validate_agent_dropped_files(&paths);
    (rejected.is_empty() && !accepted.is_empty()).then_some(accepted)
}

fn is_disallowed_unc_path(raw: &str) -> bool {
    let normalized = raw.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with(r"\\?\unc\") || lower.starts_with(r"\??\unc\") {
        return true;
    }
    if normalized.starts_with(r"\\") && !normalized.starts_with(r"\\?\") {
        return true;
    }
    false
}

fn strip_verbatim_local_drive(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    PathBuf::from(raw)
}

/// Starts a synchronous native OLE drag-and-drop operation (`DROPEFFECT_COPY | DROPEFFECT_LINK`)
/// for a validated resident local file or folder.
///
/// Returns `Ok(true)` if dropped onto a target (`DRAGDROP_S_DROP`), `Ok(false)` if cancelled.
/// Must be called on an OLE-initialized STA UI thread (`OleInitialize`).
#[cfg(windows)]
pub fn start_native_file_drag(path: &Path) -> Result<bool> {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_NOINTERFACE, E_POINTER,
        S_OK,
    };
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DoDragDrop, IDropSource, IDropSource_Vtbl,
    };
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};
    use windows_core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface};

    const MK_LBUTTON: u32 = 0x0001;

    // `IDropSource_Impl` in `windows 0.62` requires the extra `Win32_System_SystemServices` feature.
    // Define an ABI-identical 5-slot `#[repr(C)]` vtable so `Cargo.toml` stays untouched.
    #[repr(C)]
    struct LocalDropSourceVtbl {
        base__: IUnknown_Vtbl,
        query_continue_drag: unsafe extern "system" fn(*mut c_void, BOOL, u32) -> HRESULT,
        give_feedback: unsafe extern "system" fn(*mut c_void, DROPEFFECT) -> HRESULT,
    }
    const _: () = assert!(
        std::mem::size_of::<LocalDropSourceVtbl>() == std::mem::size_of::<IDropSource_Vtbl>()
    );

    #[repr(C)]
    struct RawDropSource {
        vtbl: *const LocalDropSourceVtbl,
        ref_count: AtomicU32,
    }

    unsafe extern "system" fn qi(
        this: *mut c_void,
        iid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe { *ppv = core::ptr::null_mut() };
        if iid.is_null() {
            return E_POINTER;
        }
        let target = unsafe { &*iid };
        if *target == IUnknown::IID || *target == IDropSource::IID {
            let obj = unsafe { &*(this as *const RawDropSource) };
            obj.ref_count.fetch_add(1, Ordering::Relaxed);
            unsafe { *ppv = this };
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const RawDropSource) };
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let obj = unsafe { &*(this as *const RawDropSource) };
        let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(unsafe { Box::from_raw(this as *mut RawDropSource) });
        }
        prev.saturating_sub(1)
    }

    unsafe extern "system" fn query_continue_drag(
        _this: *mut c_void,
        f_escape_pressed: BOOL,
        grf_key_state: u32,
    ) -> HRESULT {
        if f_escape_pressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if (grf_key_state & MK_LBUTTON) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    unsafe extern "system" fn give_feedback(_this: *mut c_void, _dw_effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    static DROP_SOURCE_VTBL: LocalDropSourceVtbl = LocalDropSourceVtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: qi,
            AddRef: add_ref,
            Release: release,
        },
        query_continue_drag,
        give_feedback,
    };

    let clean_path = validate_draggable_local_file(path)?;
    let wide = HSTRING::from(clean_path.as_os_str());
    let shell_item: IShellItem = unsafe { SHCreateItemFromParsingName(&wide, None) }?;
    let data_object: IDataObject = unsafe { shell_item.BindToHandler(None, &BHID_DataObject) }?;

    let raw = Box::into_raw(Box::new(RawDropSource {
        vtbl: &DROP_SOURCE_VTBL,
        ref_count: AtomicU32::new(1),
    }));
    let drop_source = unsafe { IDropSource::from_raw(raw.cast()) };

    let mut effect = DROPEFFECT(0);
    let hr = unsafe {
        DoDragDrop(
            &data_object,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        )
    };
    if hr == DRAGDROP_S_DROP {
        Ok(true)
    } else if hr == DRAGDROP_S_CANCEL {
        Ok(false)
    } else {
        hr.ok().map(|()| false).map_err(Into::into)
    }
}

#[cfg(not(windows))]
pub fn start_native_file_drag(path: &Path) -> Result<bool> {
    let _ = validate_draggable_local_file(path)?;
    anyhow::bail!("native OLE drag-out is only supported on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-drag-drop-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn validate_draggable_local_file_accepts_resident_and_rejects_missing_or_unc() {
        let root = unique_temp_dir("basic");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("notes.txt");
        fs::write(&file, b"hello lumen").unwrap();

        let ok_file = validate_draggable_local_file(&file).expect("resident file allowed");
        assert_eq!(ok_file, file);

        let ok_dir = validate_draggable_local_file(&root).expect("resident directory allowed");
        assert_eq!(ok_dir, root);

        assert!(validate_draggable_local_file(Path::new("")).is_err());
        assert!(validate_draggable_local_file(&root.join("missing.pdf")).is_err());
        assert!(validate_draggable_local_file(Path::new(r"\\server\share\doc.pdf")).is_err());
        assert!(validate_draggable_local_file(Path::new(r"\\?\UNC\server\share\doc.pdf")).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn validate_draggable_local_file_rejects_cloud_placeholder_attributes() {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
        };
        use windows_core::PCWSTR;

        let root = unique_temp_dir("cloud-attr");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("cloud-only.docx");
        fs::write(&file, b"stub").unwrap();

        let wide: Vec<u16> = file
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            SetFileAttributesW(
                PCWSTR::from_raw(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(FILE_ATTRIBUTE_OFFLINE.0),
            )
            .expect("set FILE_ATTRIBUTE_OFFLINE");
        }

        let res = validate_draggable_local_file(&file);
        assert!(
            res.is_err(),
            "cloud placeholder with FILE_ATTRIBUTE_OFFLINE must be rejected"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn agent_rejects_private_files_and_limits_failed_drops() {
        let root = unique_temp_dir("agent-privacy");
        fs::create_dir_all(&root).unwrap();
        let secret = root.join("provider-keys.json");
        fs::write(&secret, b"{}").unwrap();
        let mut inputs = vec![secret.display().to_string()];
        inputs.extend((1..40).map(|i| root.join(i.to_string()).display().to_string()));
        let (accepted, rejected) = validate_agent_dropped_files(&inputs);
        assert!(accepted.is_empty());
        assert_eq!(rejected.len(), 32);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validate_agent_dropped_files_deduplicates_resident_and_rejects_unc_missing_and_symlink() {
        let root = unique_temp_dir("agent-drop");
        fs::create_dir_all(&root).unwrap();
        let file_a = root.join("notes.md");
        let file_b = root.join("metrics.csv");
        fs::write(&file_a, b"# notes").unwrap();
        fs::write(&file_b, b"a,b\n1,2").unwrap();

        let mut inputs = vec![
            file_a.to_string_lossy().into_owned(),
            file_a.to_string_lossy().to_ascii_uppercase(),
            file_b.to_string_lossy().into_owned(),
            r"\\server\share\secret.pdf".to_string(),
            root.join("does-not-exist.txt")
                .to_string_lossy()
                .into_owned(),
        ];

        #[cfg(unix)]
        {
            let link = root.join("alias.md");
            std::os::unix::fs::symlink(&file_a, &link).unwrap();
            inputs.push(link.to_string_lossy().into_owned());
        }

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_OFFLINE, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
            };
            use windows_core::PCWSTR;

            let cloud_file = root.join("cloud-only.docx");
            fs::write(&cloud_file, b"stub").unwrap();
            let wide: Vec<u16> = cloud_file
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                SetFileAttributesW(
                    PCWSTR::from_raw(wide.as_ptr()),
                    FILE_FLAGS_AND_ATTRIBUTES(FILE_ATTRIBUTE_OFFLINE.0),
                )
                .expect("set FILE_ATTRIBUTE_OFFLINE");
            }
            inputs.push(cloud_file.to_string_lossy().into_owned());
        }

        let (accepted, rejected) = validate_agent_dropped_files(&inputs);
        assert_eq!(accepted.len(), 2);
        assert_eq!(accepted[0], file_a.to_string_lossy());
        assert_eq!(accepted[1], file_b.to_string_lossy());
        assert!(rejected.iter().any(|r| r.reason == "network_path"));
        assert!(rejected.iter().any(|r| r.reason == "invalid"));
        #[cfg(unix)]
        assert!(rejected.iter().any(|r| r.reason == "symlink"));
        #[cfg(windows)]
        assert!(rejected.iter().any(|r| r.reason == "cloud_placeholder"));

        let _ = fs::remove_dir_all(&root);
    }
}
