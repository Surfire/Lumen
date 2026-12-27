//! Native OLE file drag-out (`DoDragDrop` + `BHID_DataObject`) with strict zero-hydration cloud guards.

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_DRAGGED_FILES: usize = 32;
pub(crate) const MAX_AGENT_FILES: usize = 32;
const MAX_AGENT_SYMLINK_HOPS: usize = 8;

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

/// Validates a batch of candidate local paths for multi-file OLE drag-out without hydrating
/// cloud placeholders.
///
/// Skips missing, UNC/network, symlink, reparse-point, and cloud-placeholder items when other
/// valid resident files remain, deduplicates case-insensitively while preserving order, caps the
/// output at [`MAX_DRAGGED_FILES`], and fails cleanly if zero valid local items remain.
pub fn validate_draggable_local_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    use std::collections::HashSet;

    let mut accepted = Vec::new();
    let mut seen = HashSet::new();
    let mut first_err: Option<anyhow::Error> = None;

    for candidate in paths {
        if accepted.len() >= MAX_DRAGGED_FILES {
            break;
        }
        match validate_draggable_local_file(candidate) {
            Ok(clean) => {
                let dedup_key = clean
                    .to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_ascii_lowercase();
                if seen.insert(dedup_key) {
                    accepted.push(clean);
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }

    if accepted.is_empty() {
        return Err(first_err.unwrap_or_else(|| {
            anyhow::anyhow!("only readable local files or folders can be dragged")
        }));
    }
    Ok(accepted)
}

fn validate_local_drive_prefix(raw: &str, candidate: &Path) -> Result<(), FileRejection> {
    if is_disallowed_unc_path(raw) {
        return Err(FileRejection::Network);
    }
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
    Ok(())
}

fn local_drag_path(raw: &str) -> Result<PathBuf, FileRejection> {
    let trimmed = raw.trim();
    let candidate = Path::new(trimmed);
    validate_local_drive_prefix(trimmed, candidate)?;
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

fn symlink_meta_has_placeholder_flags(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const DARWIN_SF_DATALESS: u32 = 0x4000_0000;
        if (meta.st_flags() & DARWIN_SF_DATALESS) != 0 {
            return true;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if crate::preview::is_windows_placeholder_attrs(meta.file_attributes()) {
            return true;
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = meta;
    false
}

fn normalize_lexical_absolute(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    let mut depth_after_root = 0usize;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if depth_after_root == 0 || !out.pop() {
                    return None;
                }
                depth_after_root -= 1;
            }
            Component::Normal(part) => {
                out.push(part);
                depth_after_root += 1;
            }
        }
    }
    out.is_absolute().then_some(out)
}

fn local_agent_turn_path(raw: &str) -> Result<PathBuf, FileRejection> {
    let trimmed = raw.trim();
    let mut current = strip_verbatim_local_drive(trimmed);
    for hop in 0..=MAX_AGENT_SYMLINK_HOPS {
        let current_str = current.to_str().ok_or(FileRejection::Invalid)?;
        validate_local_drive_prefix(current_str, &current)?;
        if lumen::agent::policy::is_blocked_agent_path(&current) {
            return Err(FileRejection::Invalid);
        }
        let meta = fs::symlink_metadata(&current).map_err(|_| FileRejection::Invalid)?;
        if meta.file_type().is_symlink() {
            if symlink_meta_has_placeholder_flags(&meta) {
                return Err(FileRejection::Cloud);
            }
            if hop == MAX_AGENT_SYMLINK_HOPS {
                return Err(FileRejection::Symlink);
            }
            let target = fs::read_link(&current).map_err(|_| FileRejection::Invalid)?;
            let joined = if target.is_absolute() {
                target
            } else {
                let parent = current.parent().ok_or(FileRejection::Invalid)?;
                parent.join(target)
            };
            let stripped =
                strip_verbatim_local_drive(joined.to_str().ok_or(FileRejection::Invalid)?);
            current = normalize_lexical_absolute(&stripped).ok_or(FileRejection::Invalid)?;
            continue;
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(FileRejection::Invalid);
        }
        if crate::preview::metadata_is_cloud_placeholder_or_disallowed(&current, &meta) {
            return Err(FileRejection::Cloud);
        }
        return Ok(current);
    }
    Err(FileRejection::Symlink)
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
/// indexed mentions arrive without a prior filesystem check. Safe local
/// symlinked files and folders chosen via `@mention` or `AskAgentWithFiles`
/// resolve to their verified local target without hydrating cloud placeholders.
/// Never send a partial selection when the user asked the model to consider all of it.
pub(crate) fn validate_agent_turn_files(paths: Vec<String>) -> Option<Vec<String>> {
    use std::collections::HashSet;

    if paths.is_empty() {
        return Some(paths);
    }
    if paths.len() > MAX_AGENT_FILES {
        return None;
    }
    let mut accepted = Vec::new();
    let mut seen_raw = HashSet::new();
    let mut seen_clean = HashSet::new();
    for raw in &paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !seen_raw.insert(trimmed.to_ascii_lowercase()) {
            continue;
        }
        let clean = local_agent_turn_path(trimmed).ok()?;
        let clean_str = clean.to_string_lossy().into_owned();
        if seen_clean.insert(clean_str.to_ascii_lowercase()) {
            accepted.push(clean_str);
        }
    }
    (!accepted.is_empty()).then_some(accepted)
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

#[cfg(windows)]
fn run_ole_drag_drop(data_object: &windows::Win32::System::Com::IDataObject) -> Result<bool> {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_NOINTERFACE, E_POINTER,
        S_OK,
    };
    use windows::Win32::System::Ole::{
        DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DoDragDrop, IDropSource, IDropSource_Vtbl,
    };
    use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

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

    let raw = Box::into_raw(Box::new(RawDropSource {
        vtbl: &DROP_SOURCE_VTBL,
        ref_count: AtomicU32::new(1),
    }));
    let drop_source = unsafe { IDropSource::from_raw(raw.cast()) };

    let mut effect = DROPEFFECT(0);
    let hr = unsafe {
        DoDragDrop(
            data_object,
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

/// Encodes one or more Windows file paths into a standard Unicode `CF_HDROP` (`DROPFILES`) byte payload:
/// 20-byte `DROPFILES` header (`pFiles = 20`, `fWide = 1`) + NUL-terminated UTF-16LE paths + final NUL.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode_dropfiles_utf16(paths: &[PathBuf]) -> Vec<u8> {
    let mut wide_units: Vec<u16> = Vec::new();
    for path in paths {
        let normalized = path.to_string_lossy().replace('/', "\\");
        if normalized.is_empty() {
            continue;
        }
        wide_units.extend(normalized.encode_utf16());
        wide_units.push(0);
    }
    wide_units.push(0);

    let header_len: u32 = 20;
    let mut out = Vec::with_capacity(header_len as usize + wide_units.len() * 2);
    out.extend_from_slice(&header_len.to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide = TRUE
    for unit in wide_units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

#[cfg(windows)]
fn hdrop_formatetc() -> windows::Win32::System::Com::FORMATETC {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::CF_HDROP;

    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

#[cfg(windows)]
fn read_hdrop_paths(data_object: &windows::Win32::System::Com::IDataObject) -> Vec<PathBuf> {
    use windows::Win32::System::Com::TYMED_HGLOBAL;
    use windows::Win32::System::Ole::ReleaseStgMedium;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    let format = hdrop_formatetc();
    let Ok(mut medium) = (unsafe { data_object.GetData(&format) }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if (medium.tymed & (TYMED_HGLOBAL.0 as u32)) != 0 {
        let hglobal = unsafe { medium.u.hGlobal };
        if !hglobal.is_invalid() {
            let hdrop = HDROP(hglobal.0);
            let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
            for idx in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, idx, None) };
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len as usize + 1];
                let copied = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
                if copied > 0 {
                    out.push(PathBuf::from(String::from_utf16_lossy(
                        &buf[..copied as usize],
                    )));
                }
            }
        }
    }
    unsafe { ReleaseStgMedium(&mut medium) };
    out
}

#[cfg(windows)]
fn set_hdrop_data(
    data_object: &windows::Win32::System::Com::IDataObject,
    clean_paths: &[PathBuf],
) -> Result<()> {
    use core::mem::ManuallyDrop;
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::System::Com::{STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    let payload = encode_dropfiles_utf16(clean_paths);
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, payload.len()) }?;
    let locked = unsafe { GlobalLock(hglobal) };
    if locked.is_null() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        anyhow::bail!("GlobalLock failed while building CF_HDROP payload");
    }
    unsafe {
        core::ptr::copy_nonoverlapping(payload.as_ptr(), locked.cast::<u8>(), payload.len());
        let _ = GlobalUnlock(hglobal);
    }

    let format = hdrop_formatetc();
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: ManuallyDrop::new(None),
    };
    let set_res = unsafe { data_object.SetData(&format, &medium, true) };
    if let Err(err) = set_res {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err(err.into());
    }
    Ok(())
}

#[cfg(windows)]
fn build_files_data_object(
    clean_paths: &[PathBuf],
) -> Result<windows::Win32::System::Com::IDataObject> {
    use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx, IDataObject};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, IShellItem, IShellItemArray, SHCreateDataObject,
        SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    };
    use windows_core::HSTRING;

    if clean_paths.len() == 1 {
        let wide = HSTRING::from(clean_paths[0].as_os_str());
        let shell_item: IShellItem = unsafe { SHCreateItemFromParsingName(&wide, None) }?;
        let data_object: IDataObject = unsafe { shell_item.BindToHandler(None, &BHID_DataObject) }?;
        return Ok(data_object);
    }

    struct PidlListGuard(Vec<*mut ITEMIDLIST>);

    impl Drop for PidlListGuard {
        fn drop(&mut self) {
            for pidl in self.0.drain(..) {
                if !pidl.is_null() {
                    unsafe { CoTaskMemFree(Some(pidl.cast())) };
                }
            }
        }
    }

    // Try Shell IShellItemArray first (rich metadata & native drag badges when files share a parent folder).
    let mut shell_obj: Option<IDataObject> = None;
    let mut pidls = PidlListGuard(Vec::with_capacity(clean_paths.len()));
    let mut all_parsed = true;
    for clean_path in clean_paths {
        let wide = HSTRING::from(clean_path.as_os_str());
        let mut pidl: *mut ITEMIDLIST = core::ptr::null_mut();
        if unsafe { SHParseDisplayName(&wide, None::<&IBindCtx>, &mut pidl, 0, None) }.is_err()
            || pidl.is_null()
        {
            all_parsed = false;
            break;
        }
        pidls.0.push(pidl);
    }
    if all_parsed && !pidls.0.is_empty() {
        let pidl_ptrs: Vec<*const ITEMIDLIST> =
            pidls.0.iter().map(|&p| p as *const ITEMIDLIST).collect();
        let shell_array_res: windows_core::Result<IShellItemArray> =
            unsafe { SHCreateShellItemArrayFromIDLists(&pidl_ptrs) };
        if let Ok(shell_array) = shell_array_res {
            let bound_res: windows_core::Result<IDataObject> =
                unsafe { shell_array.BindToHandler(None::<&IBindCtx>, &BHID_DataObject) };
            if let Ok(bound) = bound_res {
                if read_hdrop_paths(&bound).len() >= clean_paths.len() {
                    return Ok(bound);
                }
                shell_obj = Some(bound);
            }
        }
    }

    // Cross-folder / cross-drive selections: `IShellItemArray::BindToHandler(BHID_DataObject)` can fail
    // with `E_FAIL` or only expose items from the first folder in `CF_HDROP`. Attach a full Unicode
    // `CF_HDROP` payload containing all selected paths onto a Shell-backed `IDataObject`.
    if let Some(existing) = shell_obj
        && set_hdrop_data(&existing, clean_paths).is_ok()
        && read_hdrop_paths(&existing).len() >= clean_paths.len()
    {
        return Ok(existing);
    }

    let fallback: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }?;
    set_hdrop_data(&fallback, clean_paths)?;
    Ok(fallback)
}

/// Starts a synchronous native OLE drag-and-drop operation (`DROPEFFECT_COPY | DROPEFFECT_LINK`)
/// for a validated resident local file or folder.
///
/// Returns `Ok(true)` if dropped onto a target (`DRAGDROP_S_DROP`), `Ok(false)` if cancelled.
/// Must be called on an OLE-initialized STA UI thread (`OleInitialize`).
#[cfg(windows)]
pub fn start_native_file_drag(path: &Path) -> Result<bool> {
    let clean_path = validate_draggable_local_file(path)?;
    let data_object = build_files_data_object(&[clean_path])?;
    run_ole_drag_drop(&data_object)
}

#[cfg(not(windows))]
pub fn start_native_file_drag(path: &Path) -> Result<bool> {
    let _ = validate_draggable_local_file(path)?;
    anyhow::bail!("native OLE drag-out is only supported on Windows")
}

/// Starts a synchronous native OLE drag-and-drop operation (`DROPEFFECT_COPY | DROPEFFECT_LINK`)
/// for one or more validated resident local files or folders (capped at [`MAX_DRAGGED_FILES`]),
/// including selections spanning multiple different folders or drives.
#[cfg(windows)]
pub fn start_native_files_drag(paths: &[PathBuf]) -> Result<bool> {
    let clean_paths = validate_draggable_local_files(paths)?;
    let data_object = build_files_data_object(&clean_paths)?;
    run_ole_drag_drop(&data_object)
}

#[cfg(not(windows))]
pub fn start_native_files_drag(paths: &[PathBuf]) -> Result<bool> {
    let _ = validate_draggable_local_files(paths)?;
    Ok(false)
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
    fn encode_dropfiles_utf16_produces_valid_wide_double_nul_hdrop_payload() {
        let paths = vec![
            PathBuf::from(r"C:\DirA\alpha.pdf"),
            PathBuf::from("D:/DirB/文档 2.pdf"),
        ];
        let bytes = encode_dropfiles_utf16(&paths);
        assert!(bytes.len() > 20);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);

        let u16s: Vec<u16> = bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        let decoded = String::from_utf16(&u16s).expect("valid UTF-16LE");
        assert_eq!(decoded, "C:\\DirA\\alpha.pdf\0D:\\DirB\\文档 2.pdf\0\0");
    }

    #[cfg(windows)]
    #[test]
    fn build_files_data_object_exposes_all_paths_across_different_folders() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

        let init_hr = unsafe { OleInitialize(None) };
        let root = unique_temp_dir("cross-folder-hdrop");
        let dir_a = root.join("folder_a");
        let dir_b = root.join("folder_b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let f1 = dir_a.join("one.pdf");
        let f2 = dir_b.join("two.pdf");
        let f3 = dir_b.join("three.pdf");
        fs::write(&f1, b"1").unwrap();
        fs::write(&f2, b"2").unwrap();
        fs::write(&f3, b"3").unwrap();

        let expected = validate_draggable_local_files(&[f1, f2, f3]).unwrap();
        let data_object =
            build_files_data_object(&expected).expect("cross-folder IDataObject must succeed");
        let extracted = read_hdrop_paths(&data_object);
        assert_eq!(
            extracted.len(),
            expected.len(),
            "CF_HDROP must contain all 3 cross-folder files, got: {extracted:?}"
        );
        let extracted_canon: Vec<PathBuf> = extracted
            .iter()
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            .collect();
        for path in &expected {
            let expected_canon = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            assert!(
                extracted_canon.iter().any(|got| {
                    got.to_string_lossy()
                        .eq_ignore_ascii_case(&expected_canon.to_string_lossy())
                }),
                "missing dragged file {} in CF_HDROP {:?}",
                expected_canon.display(),
                extracted_canon
            );
        }

        let _ = fs::remove_dir_all(&root);
        if init_hr.is_ok() {
            unsafe { OleUninitialize() };
        }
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

    #[test]
    fn validate_draggable_local_files_deduplicates_caps_at_32_and_skips_invalid_items() {
        let root = unique_temp_dir("multi-drag");
        fs::create_dir_all(&root).unwrap();
        let file_a = root.join("alpha.pdf");
        let file_b = root.join("beta.png");
        fs::write(&file_a, b"%PDF-1.4").unwrap();
        fs::write(&file_b, b"png").unwrap();

        let mut mixed = vec![
            PathBuf::from(r"\\server\share\remote.pdf"),
            root.join("missing.docx"),
            file_a.clone(),
            file_a.clone(),
            file_b.clone(),
            PathBuf::from(r"\\?\UNC\server\share\other.pdf"),
        ];

        #[cfg(unix)]
        {
            let link = root.join("alpha-link.pdf");
            std::os::unix::fs::symlink(&file_a, &link).unwrap();
            mixed.insert(0, link);
        }

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_OFFLINE, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
            };
            use windows_core::PCWSTR;

            let cloud_file = root.join("cloud-only.xlsx");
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
            mixed.insert(0, cloud_file);
        }

        let valid =
            validate_draggable_local_files(&mixed).expect("valid resident files must remain");
        assert_eq!(valid, vec![file_a.clone(), file_b.clone()]);

        // Cap at MAX_DRAGGED_FILES (32) while preserving insertion order.
        let mut many = Vec::new();
        for idx in 0..40 {
            let p = root.join(format!("item_{idx:02}.txt"));
            fs::write(&p, b"x").unwrap();
            many.push(p);
        }
        let capped = validate_draggable_local_files(&many).expect("capped list valid");
        assert_eq!(capped.len(), MAX_DRAGGED_FILES);
        assert_eq!(capped[0], many[0]);
        assert_eq!(capped[MAX_DRAGGED_FILES - 1], many[MAX_DRAGGED_FILES - 1]);

        // Zero valid files must fail cleanly.
        assert!(validate_draggable_local_files(&[]).is_err());
        assert!(
            validate_draggable_local_files(&[
                PathBuf::from(r"\\server\share\remote.pdf"),
                root.join("missing.docx"),
            ])
            .is_err()
        );

        #[cfg(not(windows))]
        {
            assert!(!start_native_files_drag(&[file_a, file_b]).unwrap());
            assert!(start_native_files_drag(&[root.join("missing.docx")]).is_err());
        }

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

    #[test]
    fn validate_agent_turn_files_allows_safe_local_symlinks_while_keeping_drag_and_security_guards()
    {
        let root = unique_temp_dir("agent-turn-symlinks");
        let real_dir = root.join("real-docs");
        let links_dir = root.join("links");
        fs::create_dir_all(&real_dir).unwrap();
        fs::create_dir_all(&links_dir).unwrap();

        let real_file = real_dir.join("spec.md");
        fs::write(&real_file, b"# Spec").unwrap();
        let secret_file = real_dir.join("provider-keys.json");
        fs::write(&secret_file, b"{}").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let file_link = links_dir.join("spec-link.md");
            let rel_file_link = links_dir.join("spec-rel.md");
            let dir_link = links_dir.join("docs-link");
            let dangling_link = links_dir.join("dangling.md");
            let secret_link = links_dir.join("harmless-name.txt");
            let cycle_a = links_dir.join("cycle-a");
            let cycle_b = links_dir.join("cycle-b");

            symlink(&real_file, &file_link).unwrap();
            symlink(Path::new("../real-docs/spec.md"), &rel_file_link).unwrap();
            symlink(&real_dir, &dir_link).unwrap();
            symlink(real_dir.join("missing.md"), &dangling_link).unwrap();
            symlink(&secret_file, &secret_link).unwrap();
            symlink(&cycle_b, &cycle_a).unwrap();
            symlink(&cycle_a, &cycle_b).unwrap();

            // OLE drag-out boundary still strictly rejects symlinks.
            assert!(validate_draggable_local_file(&file_link).is_err());
            assert!(validate_draggable_local_file(&dir_link).is_err());

            // @mention / AskAgentWithFiles turn validation resolves safe local file & folder symlinks.
            let verified = validate_agent_turn_files(vec![
                file_link.to_string_lossy().into_owned(),
                rel_file_link.to_string_lossy().into_owned(),
                dir_link.to_string_lossy().into_owned(),
            ])
            .expect("safe local symlinked file and directory must pass turn validation");
            assert_eq!(
                verified,
                vec![
                    real_file.to_string_lossy().into_owned(),
                    real_dir.to_string_lossy().into_owned(),
                ]
            );

            // Dangling symlinks, cyclic symlinks, and symlinks to blocked private files are rejected.
            assert!(
                validate_agent_turn_files(vec![dangling_link.to_string_lossy().into_owned()])
                    .is_none()
            );
            assert!(
                validate_agent_turn_files(vec![cycle_a.to_string_lossy().into_owned()]).is_none()
            );
            assert!(
                validate_agent_turn_files(vec![secret_link.to_string_lossy().into_owned()])
                    .is_none()
            );
        }

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use std::os::windows::fs::{symlink_dir, symlink_file};
            use windows::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_OFFLINE, FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
            };
            use windows_core::PCWSTR;

            let cloud_file = real_dir.join("cloud-only.docx");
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
            assert!(
                validate_agent_turn_files(vec![cloud_file.to_string_lossy().into_owned()])
                    .is_none()
            );

            let file_link = links_dir.join("spec-link.md");
            if symlink_file(&real_file, &file_link).is_ok() {
                let dir_link = links_dir.join("docs-link");
                symlink_dir(&real_dir, &dir_link).unwrap();
                let cloud_link = links_dir.join("cloud-link.docx");
                symlink_file(&cloud_file, &cloud_link).unwrap();
                let secret_link = links_dir.join("harmless.txt");
                symlink_file(&secret_file, &secret_link).unwrap();

                assert!(validate_draggable_local_file(&file_link).is_err());
                let verified = validate_agent_turn_files(vec![
                    file_link.to_string_lossy().into_owned(),
                    dir_link.to_string_lossy().into_owned(),
                ])
                .expect("safe local Windows symlinks must pass turn validation");
                assert_eq!(
                    verified,
                    vec![
                        real_file.to_string_lossy().into_owned(),
                        real_dir.to_string_lossy().into_owned(),
                    ]
                );
                assert!(
                    validate_agent_turn_files(vec![cloud_link.to_string_lossy().into_owned()])
                        .is_none(),
                    "symlink targeting a cloud placeholder must be rejected"
                );
                assert!(
                    validate_agent_turn_files(vec![secret_link.to_string_lossy().into_owned()])
                        .is_none(),
                    "symlink targeting a blocked secret file must be rejected"
                );
            }
        }

        let _ = fs::remove_dir_all(&root);
    }
}
