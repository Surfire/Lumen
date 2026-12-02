pub(super) const FILE_ACTION_ADDED: u32 = 1;
pub(super) const FILE_ACTION_REMOVED: u32 = 2;
pub(super) const FILE_ACTION_MODIFIED: u32 = 3;
pub(super) const FILE_ACTION_RENAMED_OLD_NAME: u32 = 4;
pub(super) const FILE_ACTION_RENAMED_NEW_NAME: u32 = 5;

const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
const USN_REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
const USN_REASON_REPARSE_POINT_CHANGE: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;

pub(super) fn notify_action_subtree(action: u32) -> bool {
    match action {
        FILE_ACTION_ADDED
        | FILE_ACTION_REMOVED
        | FILE_ACTION_RENAMED_OLD_NAME
        | FILE_ACTION_RENAMED_NEW_NAME => true,
        FILE_ACTION_MODIFIED => false,
        _ => true,
    }
}

pub(super) fn parse_notify_buffer(
    buf: &[u8],
    mut on_entry: impl FnMut(u32, &[u16]),
) -> std::result::Result<(), ()> {
    if buf.is_empty() {
        return Ok(());
    }
    let mut name_buf = Vec::new();
    let mut offset = 0usize;
    loop {
        if offset.checked_add(12).is_none_or(|end| end > buf.len()) {
            return Err(());
        }
        let next_offset =
            u32::from_le_bytes(buf[offset..offset + 4].try_into().map_err(|_| ())?) as usize;
        let action = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().map_err(|_| ())?);
        let name_bytes =
            u32::from_le_bytes(buf[offset + 8..offset + 12].try_into().map_err(|_| ())?) as usize;
        if !name_bytes.is_multiple_of(2) {
            return Err(());
        }
        let name_start = offset + 12;
        let Some(name_end) = name_start.checked_add(name_bytes) else {
            return Err(());
        };
        if name_end > buf.len() {
            return Err(());
        }
        name_buf.clear();
        name_buf.reserve(name_bytes / 2);
        let (chunks, _) = buf[name_start..name_end].as_chunks::<2>();
        for chunk in chunks {
            name_buf.push(u16::from_le_bytes(*chunk));
        }
        on_entry(action, &name_buf);
        if next_offset == 0 {
            break;
        }
        if next_offset < 12 {
            return Err(());
        }
        let Some(next) = offset.checked_add(next_offset) else {
            return Err(());
        };
        if next > buf.len() {
            return Err(());
        }
        offset = next;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum UsnFileId {
    V2(u64),
    V3([u8; 16]),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ParsedUsnRecord {
    pub(super) file_id: UsnFileId,
    pub(super) parent_id: UsnFileId,
    pub(super) usn: i64,
    pub(super) reason: u32,
    pub(super) file_attributes: u32,
    pub(super) name_utf16: Vec<u16>,
}

impl ParsedUsnRecord {
    pub(super) fn is_removal_or_old_name(&self) -> bool {
        (self.reason
            & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME | USN_REASON_HARD_LINK_CHANGE))
            != 0
    }

    pub(super) fn is_subtree(&self) -> bool {
        (self.file_attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
            || (self.reason
                & (USN_REASON_FILE_CREATE
                    | USN_REASON_FILE_DELETE
                    | USN_REASON_RENAME_OLD_NAME
                    | USN_REASON_RENAME_NEW_NAME
                    | USN_REASON_HARD_LINK_CHANGE
                    | USN_REASON_REPARSE_POINT_CHANGE))
                != 0
    }
}

pub(super) fn parse_usn_buffer(
    buf: &[u8],
    mut on_record: impl FnMut(ParsedUsnRecord),
) -> Option<i64> {
    if buf.len() < 8 {
        return None;
    }
    let next_usn = i64::from_le_bytes(buf[0..8].try_into().ok()?);
    let mut offset = 8usize;
    while offset + 8 <= buf.len() {
        let record_len = u32::from_le_bytes(buf[offset..offset + 4].try_into().ok()?) as usize;
        let major = u16::from_le_bytes(buf[offset + 4..offset + 6].try_into().ok()?);
        if record_len < 8 {
            return None;
        }
        let end = offset.checked_add(record_len)?;
        if end > buf.len() {
            return None;
        }
        let rec = &buf[offset..end];
        match major {
            2 if rec.len() >= 60 => {
                let file_id = UsnFileId::V2(u64::from_le_bytes(rec[8..16].try_into().ok()?));
                let parent_id = UsnFileId::V2(u64::from_le_bytes(rec[16..24].try_into().ok()?));
                let usn = i64::from_le_bytes(rec[24..32].try_into().ok()?);
                let reason = u32::from_le_bytes(rec[40..44].try_into().ok()?);
                let file_attributes = u32::from_le_bytes(rec[52..56].try_into().ok()?);
                let name_len = u16::from_le_bytes(rec[56..58].try_into().ok()?) as usize;
                let name_off = u16::from_le_bytes(rec[58..60].try_into().ok()?) as usize;
                let name_utf16 = decode_usn_name(rec, 60, name_off, name_len)?;
                on_record(ParsedUsnRecord {
                    file_id,
                    parent_id,
                    usn,
                    reason,
                    file_attributes,
                    name_utf16,
                });
            }
            3 if rec.len() >= 76 => {
                let file_id = UsnFileId::V3(rec[8..24].try_into().ok()?);
                let parent_id = UsnFileId::V3(rec[24..40].try_into().ok()?);
                let usn = i64::from_le_bytes(rec[40..48].try_into().ok()?);
                let reason = u32::from_le_bytes(rec[56..60].try_into().ok()?);
                let file_attributes = u32::from_le_bytes(rec[68..72].try_into().ok()?);
                let name_len = u16::from_le_bytes(rec[72..74].try_into().ok()?) as usize;
                let name_off = u16::from_le_bytes(rec[74..76].try_into().ok()?) as usize;
                let name_utf16 = decode_usn_name(rec, 76, name_off, name_len)?;
                on_record(ParsedUsnRecord {
                    file_id,
                    parent_id,
                    usn,
                    reason,
                    file_attributes,
                    name_utf16,
                });
            }
            2 | 3 => return None,
            _ => {}
        }
        offset = end;
    }
    Some(next_usn)
}

fn decode_usn_name(
    rec: &[u8],
    min_off: usize,
    name_off: usize,
    name_len: usize,
) -> Option<Vec<u16>> {
    if name_len == 0 {
        return Some(Vec::new());
    }
    if !name_len.is_multiple_of(2) || name_off < min_off {
        return None;
    }
    let name_end = name_off.checked_add(name_len)?;
    if name_end > rec.len() {
        return None;
    }
    let mut out = Vec::with_capacity(name_len / 2);
    let (chunks, _) = rec[name_off..name_end].as_chunks::<2>();
    for chunk in chunks {
        out.push(u16::from_le_bytes(*chunk));
    }
    Some(out)
}

pub(super) fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    }
}

pub(super) fn to_extended_windows_str(raw: &str) -> String {
    let normalized: String = raw
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    if normalized.starts_with(r"\\?\") {
        normalized
    } else if let Some(unc) = normalized.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{normalized}")
    }
}

#[cfg(windows)]
mod native {
    use super::{
        ParsedUsnRecord, UsnFileId, notify_action_subtree, parse_notify_buffer, parse_usn_buffer,
        strip_windows_verbatim_prefix, to_extended_windows_str,
    };
    use crate::watch::engine::{QUEUE_CAPACITY, REPLAY_LIMIT, Sink, path_starts_with};
    use crate::{
        Result, Scope,
        index::{Coverage, resident_content_availability},
        platform,
    };
    use anyhow::Context;
    use rusqlite::{Connection, OptionalExtension, params};
    use serde::{Deserialize, Serialize};
    use std::{
        collections::HashMap,
        ffi::{OsString, c_void},
        fs, io,
        mem::{size_of, zeroed},
        os::windows::{ffi::OsStringExt, fs::MetadataExt},
        path::{Component, Path, PathBuf, Prefix},
        ptr::{null, null_mut},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread::{self, JoinHandle},
        time::Instant,
    };

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = std::ptr::without_provenance_mut(usize::MAX);

    const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;

    const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x0000_0001;
    const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x0000_0002;
    const FILE_NOTIFY_CHANGE_ATTRIBUTES: u32 = 0x0000_0004;
    const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x0000_0008;
    const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x0000_0010;
    const FILE_NOTIFY_CHANGE_SECURITY: u32 = 0x0000_0100;

    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const DRIVE_FIXED: u32 = 3;
    const VOLUME_NAME_DOS: u32 = 0;

    const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
    const FILE_ID_INFO_CLASS: i32 = 18;
    const FILE_ID_TYPE_64: u32 = 0;
    const FILE_ID_TYPE_128: u32 = 2;

    const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
    const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
    const FSCTL_READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03AB;

    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_PATH_NOT_FOUND: u32 = 3;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_NOT_SUPPORTED: u32 = 50;
    const ERROR_NETWORK_ACCESS_DENIED: u32 = 65;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_INVALID_NAME: u32 = 123;
    const ERROR_DIRECTORY: u32 = 267;
    const ERROR_DELETE_PENDING: u32 = 303;
    const ERROR_OPERATION_ABORTED: u32 = 995;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_NOTIFY_ENUM_DIR: u32 = 1022;
    const ERROR_INVALID_FUNCTION: u32 = 1;

    const KEY: &str = "watch_win_usn_v1";
    const WATCH_BUFFER_BYTES: usize = 64 * 1024;
    const USN_BUFFER_BYTES: usize = 64 * 1024;
    const MAX_ID_CACHE_ENTRIES: usize = 4096;

    #[repr(C)]
    #[allow(dead_code)] // Fields beyond `h_event` are required by the Win32 OVERLAPPED ABI layout.
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    #[repr(C)]
    struct FileIdInfo {
        volume_serial_number: u64,
        file_id: [u8; 16],
    }

    #[repr(C)]
    struct FileAttributeTagInfo {
        file_attributes: u32,
        reparse_tag: u32,
    }

    #[repr(C)]
    #[allow(dead_code)] // Unused fields belong to the Win32 USN_JOURNAL_DATA_V0 ABI struct.
    struct UsnJournalDataV0 {
        usn_journal_id: u64,
        first_usn: i64,
        next_usn: i64,
        lowest_valid_usn: i64,
        max_usn: i64,
        maximum_size: u64,
        allocation_delta: u64,
    }

    #[repr(C)]
    #[allow(dead_code)] // Passed by pointer to DeviceIoControl.
    struct ReadUsnJournalDataV0 {
        start_usn: i64,
        reason_mask: u32,
        return_only_on_close: u32,
        timeout: u64,
        bytes_to_wait_for: u64,
        usn_journal_id: u64,
    }

    #[repr(C)]
    #[allow(dead_code)] // Union variants are selected via `FileIdDescriptor.kind` in OpenFileById.
    union FileIdUnion {
        file_id: i64,
        extended: [u8; 16],
    }

    #[repr(C)]
    #[allow(dead_code)] // Passed by pointer to OpenFileById.
    struct FileIdDescriptor {
        dw_size: u32,
        kind: u32,
        id: FileIdUnion,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: Handle,
        ) -> Handle;
        fn CloseHandle(h_object: Handle) -> i32;
        fn CreateEventW(
            lp_event_attributes: *const c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn SetEvent(h_event: Handle) -> i32;
        fn ResetEvent(h_event: Handle) -> i32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const Handle,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        fn CancelIoEx(h_file: Handle, lp_overlapped: *mut Overlapped) -> i32;
        fn GetOverlappedResult(
            h_file: Handle,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: i32,
        ) -> i32;
        fn ReadDirectoryChangesW(
            h_directory: Handle,
            lp_buffer: *mut c_void,
            n_buffer_length: u32,
            b_watch_subtree: i32,
            dw_notify_filter: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut Overlapped,
            lp_completion_routine: *const c_void,
        ) -> i32;
        fn DeviceIoControl(
            h_device: Handle,
            dw_io_control_code: u32,
            lp_in_buffer: *const c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        fn OpenFileById(
            h_volume_hint: Handle,
            lp_file_id: *const FileIdDescriptor,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_flags_and_attributes: u32,
        ) -> Handle;
        fn GetFinalPathNameByHandleW(
            h_file: Handle,
            lpsz_file_path: *mut u16,
            cch_file_path: u32,
            dw_flags: u32,
        ) -> u32;
        fn GetFileInformationByHandleEx(
            h_file: Handle,
            file_information_class: i32,
            lp_file_information: *mut c_void,
            dw_buffer_size: u32,
        ) -> i32;
        fn GetDriveTypeW(lp_root_path_name: *const u16) -> u32;
        fn GetVolumeInformationW(
            lp_root_path_name: *const u16,
            lp_volume_name_buffer: *mut u16,
            n_volume_name_size: u32,
            lp_volume_serial_number: *mut u32,
            lp_maximum_component_length: *mut u32,
            lp_file_system_flags: *mut u32,
            lp_file_system_name_buffer: *mut u16,
            n_file_system_name_size: u32,
        ) -> i32;
        fn GetLastError() -> u32;
    }

    struct OwnedHandle(Handle);

    // SAFETY: Win32 kernel HANDLEs (events, directories, volume handles) may be
    // moved or shared across threads; `Drop` runs once after worker join.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        fn wrap(raw: Handle) -> std::result::Result<Self, io::Error> {
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(raw))
            }
        }

        fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_null(raw: &str) -> Vec<u16> {
        let mut wide: Vec<u16> = raw.encode_utf16().collect();
        wide.push(0);
        wide
    }

    fn extended_wide_null(path: &Path) -> Vec<u16> {
        let extended = to_extended_windows_str(&path.to_string_lossy());
        wide_null(&extended)
    }

    pub(in crate::watch) struct Stream {
        stop: Arc<AtomicBool>,
        stop_event: Arc<OwnedHandle>,
        threads: Vec<JoinHandle<()>>,
        replay: Option<JoinHandle<()>>,
    }

    impl Stream {
        pub(in crate::watch) fn start(roots: &[PathBuf], sink: &Arc<Sink>) -> Result<Self> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_event = Arc::new(
                OwnedHandle::wrap(unsafe { CreateEventW(null(), 1, 0, null()) })
                    .context("create Windows watcher stop event")?,
            );
            let mut prepared = Vec::with_capacity(roots.len());
            for root in roots {
                let wide = extended_wide_null(root);
                let dir = OwnedHandle::wrap(unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        FILE_LIST_DIRECTORY,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        null(),
                        OPEN_EXISTING,
                        FILE_FLAG_BACKUP_SEMANTICS
                            | FILE_FLAG_OVERLAPPED
                            | FILE_FLAG_OPEN_NO_RECALL,
                        null_mut(),
                    )
                })
                .with_context(|| format!("open Windows watch directory {}", root.display()))?;
                let io_event = OwnedHandle::wrap(unsafe { CreateEventW(null(), 1, 0, null()) })
                    .context("create overlapped watch event")?;
                prepared.push((root.clone(), dir, io_event));
            }
            let seq = Arc::new(AtomicU64::new(1));
            let mut threads = Vec::with_capacity(prepared.len());
            for (root, dir, io_event) in prepared {
                let sink = sink.clone();
                let stop = stop.clone();
                let stop_event = stop_event.clone();
                let seq = seq.clone();
                let handle = thread::Builder::new()
                    .name("lumen-win-watch".into())
                    .spawn(move || watch_root(root, dir, io_event, stop_event, stop, sink, seq))
                    .context("spawn Windows directory watcher thread")?;
                threads.push(handle);
            }
            Ok(Self {
                stop,
                stop_event,
                threads,
                replay: None,
            })
        }

        pub(in crate::watch) fn stop_flag(&self) -> Arc<AtomicBool> {
            self.stop.clone()
        }

        pub(in crate::watch) fn attach_replay(&mut self, handle: Option<JoinHandle<()>>) {
            self.replay = handle;
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            unsafe {
                let _ = SetEvent(self.stop_event.raw());
            }
            for handle in self.threads.drain(..) {
                let _ = handle.join();
            }
            if let Some(handle) = self.replay.take() {
                let _ = handle.join();
            }
        }
    }

    fn watch_root(
        root: PathBuf,
        dir: OwnedHandle,
        io_event: OwnedHandle,
        stop_event: Arc<OwnedHandle>,
        stop: Arc<AtomicBool>,
        sink: Arc<Sink>,
        seq: Arc<AtomicU64>,
    ) {
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SECURITY;
        let mut aligned = vec![0_u32; WATCH_BUFFER_BYTES / 4];
        let handles = [io_event.raw(), stop_event.raw()];

        while !stop.load(Ordering::Acquire) {
            unsafe {
                ResetEvent(io_event.raw());
            }
            let mut overlapped: Overlapped = unsafe { zeroed() };
            overlapped.h_event = io_event.raw();
            let queued = unsafe {
                ReadDirectoryChangesW(
                    dir.raw(),
                    aligned.as_mut_ptr().cast::<c_void>(),
                    (aligned.len() * 4) as u32,
                    1,
                    filter,
                    null_mut(),
                    &raw mut overlapped,
                    null(),
                )
            };
            if queued == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    handle_watch_error(err, &root, &sink, &seq);
                    if is_fatal_root_error(err) {
                        break;
                    }
                    continue;
                }
            }

            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                let mut bytes_returned = 0_u32;
                let ok = unsafe {
                    GetOverlappedResult(dir.raw(), &raw mut overlapped, &mut bytes_returned, 1)
                };
                if ok == 0 {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_OPERATION_ABORTED {
                        break;
                    }
                    handle_watch_error(err, &root, &sink, &seq);
                    if is_fatal_root_error(err) {
                        break;
                    }
                    continue;
                }
                if bytes_returned == 0 {
                    sink.lost();
                    continue;
                }
                let raw_bytes = unsafe {
                    std::slice::from_raw_parts(
                        aligned.as_ptr().cast::<u8>(),
                        bytes_returned as usize,
                    )
                };
                if parse_notify_buffer(raw_bytes, |action, name_utf16| {
                    let path = if name_utf16.is_empty() {
                        root.clone()
                    } else {
                        root.join(OsString::from_wide(name_utf16))
                    };
                    let id = seq.fetch_add(1, Ordering::Relaxed);
                    let subtree = notify_action_subtree(action);
                    sink.native_change(&path, id, subtree, false, false);
                })
                .is_err()
                {
                    sink.lost();
                }
            } else {
                // Cancel in-flight overlapped I/O and wait for kernel completion
                // before `overlapped` and `aligned` leave this stack frame.
                let mut discarded = 0_u32;
                unsafe {
                    CancelIoEx(dir.raw(), &raw mut overlapped);
                    let _ = GetOverlappedResult(dir.raw(), &raw mut overlapped, &mut discarded, 1);
                }
                if wait != WAIT_OBJECT_0 + 1 {
                    sink.lost();
                }
                break;
            }
        }
    }

    fn is_fatal_root_error(err: u32) -> bool {
        matches!(
            err,
            ERROR_ACCESS_DENIED
                | ERROR_DELETE_PENDING
                | ERROR_INVALID_HANDLE
                | ERROR_FILE_NOT_FOUND
                | ERROR_PATH_NOT_FOUND
                | ERROR_OPERATION_ABORTED
        )
    }

    fn handle_watch_error(err: u32, root: &Path, sink: &Sink, seq: &AtomicU64) {
        if matches!(err, ERROR_NOTIFY_ENUM_DIR | ERROR_INSUFFICIENT_BUFFER) {
            sink.lost();
        } else if matches!(
            err,
            ERROR_ACCESS_DENIED
                | ERROR_DELETE_PENDING
                | ERROR_INVALID_HANDLE
                | ERROR_FILE_NOT_FOUND
                | ERROR_PATH_NOT_FOUND
        ) {
            let id = seq.fetch_add(1, Ordering::Relaxed);
            sink.native_change(root, id, true, true, true);
        } else if err != ERROR_OPERATION_ABORTED {
            sink.lost();
        }
    }

    fn is_cloud_filter_tag(tag: u32) -> bool {
        (tag & 0xFFFF_0FFF) == 0x9000_001A || tag == 0x8000_0021
    }

    fn is_disallowed_reparse_handle(handle: Handle) -> bool {
        let mut info: FileAttributeTagInfo = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                (&raw mut info).cast::<c_void>(),
                size_of::<FileAttributeTagInfo>() as u32,
            )
        };
        if ok == 0 {
            return true;
        }
        platform::is_windows_reparse_point(info.file_attributes)
            && !is_cloud_filter_tag(info.reparse_tag)
    }

    fn query_file_id_by_handle(handle: Handle) -> Option<(u64, [u8; 16])> {
        let mut info: FileIdInfo = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ID_INFO_CLASS,
                (&raw mut info).cast::<c_void>(),
                size_of::<FileIdInfo>() as u32,
            )
        };
        (ok != 0).then_some((info.volume_serial_number, info.file_id))
    }

    fn open_metadata_handle(path: &Path) -> io::Result<OwnedHandle> {
        let wide = extended_wide_null(path);
        OwnedHandle::wrap(unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL,
                null_mut(),
            )
        })
    }

    fn drive_letter(path: &Path) -> Option<u8> {
        match path.components().next()? {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    Some(letter.to_ascii_uppercase())
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn open_volume_handle(drive: u8) -> Option<OwnedHandle> {
        let volume = format!(r"\\.\{}:", drive as char);
        let wide = wide_null(&volume);
        for access in [FILE_READ_ATTRIBUTES | SYNCHRONIZE, 0] {
            if let Ok(handle) = OwnedHandle::wrap(unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                )
            }) {
                return Some(handle);
            }
        }
        None
    }

    fn query_usn_journal(volume: Handle) -> Option<UsnJournalDataV0> {
        let mut data: UsnJournalDataV0 = unsafe { zeroed() };
        let mut bytes = 0_u32;
        let ok = unsafe {
            DeviceIoControl(
                volume,
                FSCTL_QUERY_USN_JOURNAL,
                null(),
                0,
                (&raw mut data).cast::<c_void>(),
                size_of::<UsnJournalDataV0>() as u32,
                &mut bytes,
                null_mut(),
            )
        };
        (ok != 0).then_some(data)
    }

    fn verify_ntfs_fixed_drive(drive: u8) -> Option<u32> {
        let root = format!(r"{}:\", drive as char);
        let wide = wide_null(&root);
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
            return None;
        }
        let mut serial = 0_u32;
        let mut fs_name = [0_u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = fs_name
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(fs_name.len());
        let name = String::from_utf16_lossy(&fs_name[..end]);
        name.eq_ignore_ascii_case("NTFS").then_some(serial)
    }

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Identity {
        drive: u8,
        volume_serial: u32,
        journal_id: u64,
        roots: Vec<(PathBuf, u64, [u8; 16])>,
        pdf_helper: Option<(u64, [u8; 16], u64, u64)>,
    }

    pub(in crate::watch) struct Journal {
        identity: Identity,
        roots: Vec<PathBuf>,
    }

    impl Journal {
        pub(in crate::watch) fn open(coverage: &Coverage, roots: &[PathBuf]) -> Option<Self> {
            if roots.is_empty() {
                return None;
            }
            let drive = drive_letter(&roots[0])?;
            let volume_serial = verify_ntfs_fixed_drive(drive)?;
            let mut root_ids = Vec::with_capacity(roots.len());
            for root in roots {
                if drive_letter(root) != Some(drive) {
                    return None;
                }
                let meta = fs::symlink_metadata(root).ok()?;
                if !meta.is_dir()
                    || meta.file_type().is_symlink()
                    || platform::availability(root, &meta) == "placeholder"
                {
                    return None;
                }
                let handle = open_metadata_handle(root).ok()?;
                if is_disallowed_reparse_handle(handle.raw()) {
                    return None;
                }
                let (vol, fid) = query_file_id_by_handle(handle.raw())?;
                if !root_ids.is_empty() && root_ids.first().is_some_and(|(_, v, _)| *v != vol) {
                    return None;
                }
                root_ids.push((root.clone(), vol, fid));
            }
            let volume = open_volume_handle(drive)?;
            let usn_data = query_usn_journal(volume.raw())?;
            let pdf_helper = match &coverage.scope.pdf_helper {
                Some(path) => {
                    let meta = fs::metadata(path).ok()?;
                    let handle = open_metadata_handle(path).ok()?;
                    if is_disallowed_reparse_handle(handle.raw()) {
                        return None;
                    }
                    let (vol, fid) = query_file_id_by_handle(handle.raw())?;
                    Some((vol, fid, meta.file_size(), meta.last_write_time()))
                }
                None => None,
            };
            Some(Self {
                identity: Identity {
                    drive,
                    volume_serial,
                    journal_id: usn_data.usn_journal_id,
                    roots: root_ids,
                    pdf_helper,
                },
                roots: roots.to_vec(),
            })
        }

        pub(in crate::watch) fn paths(&self) -> Vec<PathBuf> {
            self.roots.clone()
        }

        pub(in crate::watch) fn unchanged(&self, coverage: &Coverage, roots: &[PathBuf]) -> bool {
            Self::open(coverage, roots).is_some_and(|current| current.identity == self.identity)
        }

        pub(in crate::watch) fn current_id(&self) -> Option<u64> {
            let volume = open_volume_handle(self.identity.drive)?;
            let info = query_usn_journal(volume.raw())?;
            (info.usn_journal_id == self.identity.journal_id && info.next_usn > 0)
                .then_some(info.next_usn as u64)
        }

        pub(in crate::watch) fn load(
            &self,
            conn: &Connection,
            scope: &Scope,
        ) -> Result<Option<u64>> {
            let raw: Option<String> = conn
                .query_row("SELECT value FROM info WHERE key=?1", [KEY], |row| {
                    row.get(0)
                })
                .optional()?;
            let Some((identity, saved_scope, id)) = raw
                .as_deref()
                .and_then(|raw| serde_json::from_str::<(Identity, Scope, u64)>(raw).ok())
            else {
                return Ok(None);
            };
            if identity != self.identity || &saved_scope != scope || id == 0 {
                return Ok(None);
            }
            let Some(volume) = open_volume_handle(self.identity.drive) else {
                return Ok(None);
            };
            let Some(info) = query_usn_journal(volume.raw()) else {
                return Ok(None);
            };
            let valid = info.usn_journal_id == self.identity.journal_id
                && info.lowest_valid_usn >= 0
                && info.next_usn > 0
                && id >= info.lowest_valid_usn as u64
                && id <= info.next_usn as u64;
            Ok(valid.then_some(id))
        }

        pub(in crate::watch) fn save(
            &self,
            conn: &Connection,
            scope: &Scope,
            id: u64,
        ) -> Result<()> {
            conn.execute(
                "INSERT INTO info(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
                params![KEY, serde_json::to_string(&(&self.identity, scope, id))?],
            )?;
            Ok(())
        }

        pub(in crate::watch) fn spawn_replay(
            &self,
            saved_usn: u64,
            sink: &Arc<Sink>,
            stop: Arc<AtomicBool>,
        ) -> Option<JoinHandle<()>> {
            let drive = self.identity.drive;
            let journal_id = self.identity.journal_id;
            let hint_root = self.roots.first()?.clone();
            let sink = sink.clone();
            thread::Builder::new()
                .name("lumen-win-usn-replay".into())
                .spawn(move || replay_usn(drive, journal_id, saved_usn, &hint_root, &sink, &stop))
                .ok()
        }
    }

    fn replay_usn(
        drive: u8,
        journal_id: u64,
        saved_usn: u64,
        hint_root: &Path,
        sink: &Sink,
        stop: &AtomicBool,
    ) {
        let Some(volume) = open_volume_handle(drive) else {
            sink.lost();
            return;
        };
        let Ok(hint_handle) = open_metadata_handle(hint_root) else {
            sink.lost();
            return;
        };
        let Some(info) = query_usn_journal(volume.raw()) else {
            sink.lost();
            return;
        };
        if info.usn_journal_id != journal_id
            || info.lowest_valid_usn < 0
            || info.next_usn <= 0
            || saved_usn < info.lowest_valid_usn as u64
            || saved_usn > info.next_usn as u64
        {
            sink.lost();
            return;
        }
        let target_end_usn = info.next_usn;
        let mut start_usn = saved_usn as i64;
        if start_usn == target_end_usn {
            sink.checkpoint(saved_usn, true);
            return;
        }

        let deadline = Instant::now() + REPLAY_LIMIT;
        let mut buf = vec![0_u64; USN_BUFFER_BYTES / 8];
        let mut emitted = 0usize;
        let mut file_cache: HashMap<UsnFileId, Option<PathBuf>> = HashMap::new();
        let mut parent_cache: HashMap<UsnFileId, Option<PathBuf>> = HashMap::new();

        while start_usn < target_end_usn && !stop.load(Ordering::Acquire) && !sink.is_lost() {
            if Instant::now() >= deadline {
                sink.lost();
                return;
            }
            let input = ReadUsnJournalDataV0 {
                start_usn,
                reason_mask: 0xFFFF_FFFF,
                return_only_on_close: 0,
                timeout: 0,
                bytes_to_wait_for: 0,
                usn_journal_id: journal_id,
            };
            let Some(bytes) = read_usn_chunk(volume.raw(), &input, &mut buf) else {
                sink.lost();
                return;
            };
            if bytes <= 8 {
                if bytes == 8 {
                    let next = i64::from_le_bytes(buf[0].to_le_bytes());
                    if next > start_usn {
                        start_usn = next.min(target_end_usn);
                    }
                }
                break;
            }
            let slice =
                unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), bytes as usize) };
            let mut records = Vec::new();
            let Some(next_usn) = parse_usn_buffer(slice, |rec| records.push(rec)) else {
                sink.lost();
                return;
            };
            for rec in records {
                if stop.load(Ordering::Acquire) || sink.is_lost() {
                    return;
                }
                if !process_usn_record(
                    hint_handle.raw(),
                    &rec,
                    sink,
                    &mut file_cache,
                    &mut parent_cache,
                    &mut emitted,
                ) {
                    sink.lost();
                    return;
                }
                if emitted >= QUEUE_CAPACITY {
                    sink.lost();
                    return;
                }
            }
            if next_usn <= start_usn {
                break;
            }
            start_usn = next_usn;
        }
        if !stop.load(Ordering::Acquire) && !sink.is_lost() {
            sink.checkpoint(start_usn.max(0) as u64, true);
        }
    }

    fn read_usn_chunk(
        volume: Handle,
        input: &ReadUsnJournalDataV0,
        buf: &mut [u64],
    ) -> Option<u32> {
        let mut bytes = 0_u32;
        for ioctl in [FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL] {
            let ok = unsafe {
                DeviceIoControl(
                    volume,
                    ioctl,
                    (input as *const ReadUsnJournalDataV0).cast::<c_void>(),
                    size_of::<ReadUsnJournalDataV0>() as u32,
                    buf.as_mut_ptr().cast::<c_void>(),
                    std::mem::size_of_val(buf) as u32,
                    &mut bytes,
                    null_mut(),
                )
            };
            if ok != 0 {
                return Some(bytes);
            }
            let err = unsafe { GetLastError() };
            if ioctl == FSCTL_READ_UNPRIVILEGED_USN_JOURNAL
                && matches!(
                    err,
                    ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_ACCESS_DENIED
                )
            {
                continue;
            }
            return None;
        }
        None
    }

    fn emit_from_parent(
        hint: Handle,
        rec: &ParsedUsnRecord,
        sink: &Sink,
        parent_cache: &mut HashMap<UsnFileId, Option<PathBuf>>,
        emitted: &mut usize,
    ) -> bool {
        let usn = rec.usn.max(0) as u64;
        match resolve_id_cached(hint, rec.parent_id, parent_cache) {
            Ok(Some(parent)) => {
                let (target, subtree) = if rec.name_utf16.is_empty() {
                    (parent, true)
                } else {
                    (
                        parent.join(OsString::from_wide(&rec.name_utf16)),
                        rec.is_subtree(),
                    )
                };
                if sink.native_change(&target, usn, subtree, false, false) {
                    *emitted += 1;
                }
                true
            }
            Ok(None) => true,
            Err(()) => false,
        }
    }

    fn process_usn_record(
        hint: Handle,
        rec: &ParsedUsnRecord,
        sink: &Sink,
        file_cache: &mut HashMap<UsnFileId, Option<PathBuf>>,
        parent_cache: &mut HashMap<UsnFileId, Option<PathBuf>>,
        emitted: &mut usize,
    ) -> bool {
        let usn = rec.usn.max(0) as u64;
        if rec.is_removal_or_old_name() {
            return emit_from_parent(hint, rec, sink, parent_cache, emitted);
        }
        match resolve_id_cached(hint, rec.file_id, file_cache) {
            Ok(Some(path)) => {
                if sink.native_change(&path, usn, rec.is_subtree(), false, false) {
                    *emitted += 1;
                }
                true
            }
            Ok(None) => emit_from_parent(hint, rec, sink, parent_cache, emitted),
            Err(()) => false,
        }
    }

    fn resolve_id_cached(
        hint: Handle,
        id: UsnFileId,
        cache: &mut HashMap<UsnFileId, Option<PathBuf>>,
    ) -> std::result::Result<Option<PathBuf>, ()> {
        if let Some(cached) = cache.get(&id) {
            return Ok(cached.clone());
        }
        let resolved = resolve_id_via_handle(hint, id)?;
        if cache.len() >= MAX_ID_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(id, resolved.clone());
        Ok(resolved)
    }

    fn resolve_id_via_handle(
        hint: Handle,
        id: UsnFileId,
    ) -> std::result::Result<Option<PathBuf>, ()> {
        let desc = match id {
            UsnFileId::V2(raw) => FileIdDescriptor {
                dw_size: size_of::<FileIdDescriptor>() as u32,
                kind: FILE_ID_TYPE_64,
                id: FileIdUnion {
                    file_id: raw as i64,
                },
            },
            UsnFileId::V3(raw) => FileIdDescriptor {
                dw_size: size_of::<FileIdDescriptor>() as u32,
                kind: FILE_ID_TYPE_128,
                id: FileIdUnion { extended: raw },
            },
        };
        let raw_handle = unsafe {
            OpenFileById(
                hint,
                &raw const desc,
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL,
            )
        };
        if raw_handle.is_null() || raw_handle == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            return if matches!(
                err,
                ERROR_FILE_NOT_FOUND
                    | ERROR_PATH_NOT_FOUND
                    | ERROR_INVALID_PARAMETER
                    | ERROR_DELETE_PENDING
            ) {
                Ok(None)
            } else {
                Err(())
            };
        }
        let handle = OwnedHandle(raw_handle);
        final_path(handle.raw()).map(Some).map_err(|_| ())
    }

    fn final_path(handle: Handle) -> io::Result<PathBuf> {
        let mut buf = vec![0_u16; 512];
        loop {
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    VOLUME_NAME_DOS,
                )
            };
            if len == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = len as usize;
            if len < buf.len() {
                let raw = String::from_utf16_lossy(&buf[..len]);
                return Ok(PathBuf::from(strip_windows_verbatim_prefix(&raw)));
            }
            buf.resize(len + 1, 0);
        }
    }

    pub(in crate::watch) fn replay_overlap(
        _cursor: u64,
        _events: &std::collections::BTreeSet<(u64, PathBuf, bool)>,
    ) -> Option<String> {
        None
    }

    pub(in crate::watch) fn already_replayed(_conn: &Connection, _overlap: &str) -> Result<bool> {
        Ok(false)
    }

    pub(in crate::watch) fn remember_replay(
        _conn: &Connection,
        _overlap: Option<String>,
    ) -> Result<()> {
        Ok(())
    }

    pub(in crate::watch) fn invalidate(conn: &Connection) -> Result<()> {
        conn.execute("DELETE FROM info WHERE key=?1", [KEY])?;
        Ok(())
    }

    pub(in crate::watch) fn install_invalidation(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS watch_win_usn_insert AFTER INSERT ON info
             WHEN NEW.key IN('scan','scope') BEGIN
               DELETE FROM info WHERE key='watch_win_usn_v1';
             END;
             CREATE TRIGGER IF NOT EXISTS watch_win_usn_update AFTER UPDATE ON info
             WHEN OLD.key IN('scan','scope') OR NEW.key IN('scan','scope') BEGIN
               DELETE FROM info WHERE key='watch_win_usn_v1';
             END;
             CREATE TRIGGER IF NOT EXISTS watch_win_usn_delete AFTER DELETE ON info
             WHEN OLD.key IN('scan','scope') BEGIN
               DELETE FROM info WHERE key='watch_win_usn_v1';
             END;",
        )?;
        Ok(())
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AccessCheck {
        Accessible,
        PermissionDenied,
        Transient,
        Changed,
    }

    fn classify_io_error(error: &io::Error) -> AccessCheck {
        if matches!(
            error.raw_os_error().map(|c| c as u32),
            Some(ERROR_ACCESS_DENIED | ERROR_NETWORK_ACCESS_DENIED)
        ) || error.kind() == io::ErrorKind::PermissionDenied
        {
            AccessCheck::PermissionDenied
        } else if matches!(
            error.raw_os_error().map(|c| c as u32),
            Some(
                ERROR_FILE_NOT_FOUND
                    | ERROR_PATH_NOT_FOUND
                    | ERROR_DIRECTORY
                    | ERROR_INVALID_NAME
                    | ERROR_DELETE_PENDING
            )
        ) || error.kind() == io::ErrorKind::NotFound
        {
            AccessCheck::Changed
        } else {
            // Treat sharing violations, locks, busy/not-ready, and File Provider
            // hiccups as transient so they never wipe indexed subtrees to unverified.
            AccessCheck::Transient
        }
    }

    fn check_directory(path: &Path, allow_one_level_symlink: bool) -> AccessCheck {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) => return classify_io_error(&error),
        };
        if meta.file_type().is_symlink() {
            if allow_one_level_symlink
                && crate::index::resolve_one_level_symlink(path)
                    .is_some_and(|resolved| resolved.metadata.is_dir())
            {
                return match fs::read_dir(path) {
                    Ok(mut entries) => match entries.next() {
                        Some(Err(err)) => classify_io_error(&err),
                        _ => AccessCheck::Accessible,
                    },
                    Err(err) => classify_io_error(&err),
                };
            }
            return AccessCheck::Changed;
        }
        if !meta.is_dir() || platform::availability(path, &meta) == "placeholder" {
            return AccessCheck::Changed;
        }
        if let Ok(handle) = open_metadata_handle(path)
            && is_disallowed_reparse_handle(handle.raw())
        {
            return AccessCheck::Changed;
        }
        match fs::read_dir(path) {
            Ok(mut entries) => match entries.next() {
                Some(Err(err)) => classify_io_error(&err),
                _ => AccessCheck::Accessible,
            },
            Err(err) => classify_io_error(&err),
        }
    }

    fn check_resident_document(path: &Path) -> AccessCheck {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => return classify_io_error(&error),
        };
        if !metadata.is_file()
            || !resident_content_availability(platform::availability(path, &metadata), true)
        {
            return AccessCheck::Changed;
        }
        match crate::index::check_document_access(path, &metadata) {
            Ok(true) => AccessCheck::Accessible,
            Ok(false) => AccessCheck::Changed,
            Err(error) => classify_io_error(&error),
        }
    }

    pub(in crate::watch) fn verify_access(
        conn: &mut Connection,
        roots: Option<&[PathBuf]>,
    ) -> Result<bool> {
        let mut blocked = Vec::new();
        let mut opened_previously_blocked = false;
        let mut needs_reconcile = false;
        for path in roots.into_iter().flatten() {
            match check_directory(path, false) {
                AccessCheck::Accessible | AccessCheck::Transient => {}
                AccessCheck::PermissionDenied => {
                    blocked.push(path.to_string_lossy().into_owned());
                }
                AccessCheck::Changed => {
                    needs_reconcile = true;
                }
            }
        }
        {
            let mut statement = conn.prepare(
                "SELECT path, 1, availability='unverified' FROM item
                   WHERE ?1 AND kind='directory' AND availability<>'placeholder'
                 UNION ALL
                 SELECT item.path, 0, item.availability='unverified' FROM document JOIN item USING(id)
                   WHERE ?1 OR item.availability<>'unverified'",
            )?;
            let mut rows = statement.query([roots.is_some()])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                let path = Path::new(&name);
                let directory: bool = row.get(1)?;
                let previously_blocked: bool = row.get(2)?;
                let status = if directory {
                    check_directory(path, true)
                } else {
                    check_resident_document(path)
                };
                match status {
                    AccessCheck::Accessible => {
                        opened_previously_blocked |= previously_blocked;
                    }
                    AccessCheck::PermissionDenied => {
                        if !previously_blocked {
                            blocked.push(name);
                        }
                    }
                    AccessCheck::Transient => {}
                    AccessCheck::Changed => {
                        if !previously_blocked {
                            needs_reconcile = true;
                        }
                    }
                }
            }
        }
        if blocked.is_empty() {
            return Ok(!opened_previously_blocked && !needs_reconcile);
        }
        blocked.sort_unstable();
        let mut covered: Option<PathBuf> = None;
        let tx = conn.transaction()?;
        for path in &blocked {
            if covered
                .as_deref()
                .is_some_and(|parent| path_starts_with(Path::new(path), parent))
            {
                continue;
            }
            tx.execute(
                "UPDATE item SET availability='unverified' WHERE availability <> 'unverified' AND path=?1",
                [path],
            )?;
            for (start, end) in crate::child_prefix_bounds(path) {
                tx.execute(
                    "UPDATE item SET availability='unverified'
                     WHERE availability <> 'unverified' AND path>=?1 AND path<?2",
                    params![start, end],
                )?;
            }
            covered = Some(PathBuf::from(path));
        }
        invalidate(&tx)?;
        tx.commit()?;
        Ok(false)
    }
}

#[cfg(windows)]
pub(super) use native::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn push_notify_record(buf: &mut Vec<u8>, next_offset: u32, action: u32, name: &str) {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let name_bytes = (wide.len() * 2) as u32;
        buf.extend_from_slice(&next_offset.to_le_bytes());
        buf.extend_from_slice(&action.to_le_bytes());
        buf.extend_from_slice(&name_bytes.to_le_bytes());
        for unit in wide {
            buf.extend_from_slice(&unit.to_le_bytes());
        }
    }

    #[test]
    fn parse_notify_buffer_handles_single_chained_and_utf16_entries() {
        let mut buf = Vec::new();
        let first_name = "hello.txt";
        let first_len = 12 + first_name.encode_utf16().count() * 2;
        let first_stride = (first_len + 3) & !3;
        push_notify_record(&mut buf, first_stride as u32, FILE_ACTION_ADDED, first_name);
        buf.resize(first_stride, 0);

        let second_name = r"dir\中文🚀.md";
        let second_len = 12 + second_name.encode_utf16().count() * 2;
        let second_stride = (second_len + 3) & !3;
        push_notify_record(
            &mut buf,
            second_stride as u32,
            FILE_ACTION_MODIFIED,
            second_name,
        );
        buf.resize(first_stride + second_stride, 0);

        push_notify_record(&mut buf, 0, FILE_ACTION_RENAMED_NEW_NAME, "renamed.bin");

        let mut parsed = Vec::new();
        parse_notify_buffer(&buf, |action, name| {
            parsed.push((
                action,
                notify_action_subtree(action),
                String::from_utf16_lossy(name),
            ));
        })
        .unwrap();

        assert_eq!(
            parsed,
            vec![
                (FILE_ACTION_ADDED, true, "hello.txt".to_owned()),
                (FILE_ACTION_MODIFIED, false, r"dir\中文🚀.md".to_owned()),
                (FILE_ACTION_RENAMED_NEW_NAME, true, "renamed.bin".to_owned()),
            ]
        );
        assert!(notify_action_subtree(FILE_ACTION_REMOVED));
        assert!(notify_action_subtree(FILE_ACTION_RENAMED_OLD_NAME));
    }

    #[test]
    fn parse_notify_buffer_rejects_truncated_and_malformed_records() {
        assert!(parse_notify_buffer(&[], |_, _| {}).is_ok());
        // Too short for header
        assert!(parse_notify_buffer(&[0_u8; 8], |_, _| {}).is_err());
        // Odd FileNameLength
        let mut bad_odd = Vec::new();
        bad_odd.extend_from_slice(&0_u32.to_le_bytes());
        bad_odd.extend_from_slice(&FILE_ACTION_ADDED.to_le_bytes());
        bad_odd.extend_from_slice(&3_u32.to_le_bytes());
        bad_odd.extend_from_slice(&[0_u8; 4]);
        assert!(parse_notify_buffer(&bad_odd, |_, _| {}).is_err());
        // Self-loop NextEntryOffset < 12
        let mut bad_loop = Vec::new();
        push_notify_record(&mut bad_loop, 4, FILE_ACTION_ADDED, "a");
        assert!(parse_notify_buffer(&bad_loop, |_, _| {}).is_err());
        // NextEntryOffset out of bounds
        let mut bad_oob = Vec::new();
        push_notify_record(&mut bad_oob, 128, FILE_ACTION_ADDED, "a");
        assert!(parse_notify_buffer(&bad_oob, |_, _| {}).is_err());
    }

    #[test]
    fn parse_usn_buffer_handles_v2_and_v3_records() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&9001_i64.to_le_bytes());

        // V2 record with UTF-16 filename
        let name_v2: Vec<u16> = "notes.md".encode_utf16().collect();
        let name_v2_bytes = name_v2.len() * 2;
        let v2_len = (60 + name_v2_bytes + 7) & !7;
        let v2_start = buf.len();
        buf.resize(v2_start + v2_len, 0);
        buf[v2_start..v2_start + 4].copy_from_slice(&(v2_len as u32).to_le_bytes());
        buf[v2_start + 4..v2_start + 6].copy_from_slice(&2_u16.to_le_bytes());
        buf[v2_start + 8..v2_start + 16].copy_from_slice(&0x1122_3344_5566_7788_u64.to_le_bytes());
        buf[v2_start + 16..v2_start + 24].copy_from_slice(&0x0001_0000_0000_0005_u64.to_le_bytes());
        buf[v2_start + 24..v2_start + 32].copy_from_slice(&4096_i64.to_le_bytes());
        buf[v2_start + 40..v2_start + 44].copy_from_slice(&USN_REASON_FILE_DELETE.to_le_bytes());
        buf[v2_start + 52..v2_start + 56].copy_from_slice(&0x20_u32.to_le_bytes());
        buf[v2_start + 56..v2_start + 58].copy_from_slice(&(name_v2_bytes as u16).to_le_bytes());
        buf[v2_start + 58..v2_start + 60].copy_from_slice(&60_u16.to_le_bytes());
        for (i, u) in name_v2.iter().enumerate() {
            buf[v2_start + 60 + i * 2..v2_start + 62 + i * 2].copy_from_slice(&u.to_le_bytes());
        }

        // V3 record with empty filename (unprivileged USN output)
        let v3_len = 80usize;
        let v3_start = buf.len();
        buf.resize(v3_start + v3_len, 0);
        buf[v3_start..v3_start + 4].copy_from_slice(&(v3_len as u32).to_le_bytes());
        buf[v3_start + 4..v3_start + 6].copy_from_slice(&3_u16.to_le_bytes());
        buf[v3_start + 8..v3_start + 24].copy_from_slice(&[7_u8; 16]);
        buf[v3_start + 24..v3_start + 40].copy_from_slice(&[9_u8; 16]);
        buf[v3_start + 40..v3_start + 48].copy_from_slice(&8192_i64.to_le_bytes());
        buf[v3_start + 56..v3_start + 60].copy_from_slice(&USN_REASON_FILE_CREATE.to_le_bytes());
        buf[v3_start + 68..v3_start + 72].copy_from_slice(&FILE_ATTRIBUTE_DIRECTORY.to_le_bytes());
        buf[v3_start + 72..v3_start + 74].copy_from_slice(&0_u16.to_le_bytes());
        buf[v3_start + 74..v3_start + 76].copy_from_slice(&76_u16.to_le_bytes());

        let mut records = Vec::new();
        let next = parse_usn_buffer(&buf, |r| records.push(r)).unwrap();
        assert_eq!(next, 9001);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].file_id, UsnFileId::V2(0x1122_3344_5566_7788));
        assert!(records[0].is_removal_or_old_name());
        assert_eq!(String::from_utf16_lossy(&records[0].name_utf16), "notes.md");
        assert_eq!(records[1].file_id, UsnFileId::V3([7_u8; 16]));
        assert_eq!(records[1].parent_id, UsnFileId::V3([9_u8; 16]));
        assert!(records[1].is_subtree());
        assert!(records[1].name_utf16.is_empty());
    }

    #[test]
    fn windows_verbatim_and_extended_path_helpers_preserve_dos_and_unc() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\Alice\docs"),
            r"C:\Users\Alice\docs"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\fileserver\share\dir"),
            r"\\fileserver\share\dir"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"D:\plain\path"),
            r"D:\plain\path"
        );
        assert_eq!(
            to_extended_windows_str(r"C:/Users/Alice"),
            r"\\?\C:\Users\Alice"
        );
        assert_eq!(
            to_extended_windows_str(r"\\fileserver\share\dir"),
            r"\\?\UNC\fileserver\share\dir"
        );
    }

    #[cfg(windows)]
    fn join_watch_with_nudge(
        handle: std::thread::JoinHandle<crate::Result<()>>,
        nudge_path: &std::path::Path,
    ) -> crate::Result<()> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let _ = std::fs::write(nudge_path, "nudge");
        let mut renudged = false;
        while !handle.is_finished() {
            let now = std::time::Instant::now();
            assert!(
                now < deadline,
                "watcher thread did not exit within 10s after receiver drop"
            );
            if !renudged
                && deadline.saturating_duration_since(now) <= std::time::Duration::from_secs(8)
            {
                let _ = std::fs::write(nudge_path, "nudge2");
                renudged = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        handle.join().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn windows_live_watch_detects_create_modify_rename_delete_and_stops_cleanly() {
        use crate::{Scope, WatchEvent};
        use rusqlite::OptionalExtension;
        use std::{
            fs,
            path::PathBuf,
            sync::mpsc,
            time::{Duration, Instant, SystemTime, UNIX_EPOCH},
        };

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-live-watch-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(base.clone());
        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        let (tx, rx) = mpsc::channel();
        let db_bg = db.clone();
        let handle = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db_bg, &scope, None, false, move |event| {
                tx.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });

        let ready = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(ready, WatchEvent::Ready);

        fn wait_until(
            db: &std::path::Path,
            rx: &mpsc::Receiver<WatchEvent>,
            check: impl Fn(&rusqlite::Connection) -> bool,
        ) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let conn = crate::open_read(db).unwrap();
                if check(&conn) {
                    return;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                assert!(!rem.is_zero(), "timed out waiting for WatchEvent::Updated");
                let ev = rx.recv_timeout(rem).unwrap();
                assert_eq!(ev, WatchEvent::Updated);
            }
        }

        let alpha = root.join("alpha_watch_item.txt");
        {
            use std::io::Write;
            let mut file = fs::File::create(&alpha).unwrap();
            file.write_all(b"first watch body marker").unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
                .unwrap();
        }
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "alpha_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .len()
                == 1
        });

        {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&alpha)
                .unwrap();
            file.write_all(b"second watch body marker updated").unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_100))
                .unwrap();
        }
        wait_until(&db, &rx, |conn| {
            let mtime: Option<i64> = conn
                .query_row(
                    "SELECT mtime FROM item WHERE display='alpha_watch_item.txt'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .unwrap();
            mtime == Some(1_700_000_100)
        });

        let beta = root.join("beta_watch_item.txt");
        fs::rename(&alpha, &beta).unwrap();
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "alpha_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
                && crate::search(conn, "beta_watch_item", crate::Mode::Name, 10, None)
                    .unwrap()
                    .len()
                    == 1
        });

        fs::remove_file(&beta).unwrap();
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "beta_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        });

        drop(rx);
        let exit = join_watch_with_nudge(handle, &root.join("stop_nudge.txt"));
        assert!(exit.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_saved_scope_restart_picks_up_offline_changes() {
        use crate::{Scope, WatchEvent};
        use std::{fs, path::PathBuf, sync::mpsc, time::Duration};

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-offline-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(base.clone());
        let initial = root.join("offline_removed.txt");
        fs::write(&initial, "gone").unwrap();

        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        let (tx, rx) = mpsc::channel();
        let db1 = db.clone();
        let h1 = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db1, &scope, None, false, move |event| {
                tx.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            WatchEvent::Ready
        );
        drop(rx);
        let _ = join_watch_with_nudge(h1, &root.join("nudge1.txt"));

        fs::remove_file(&initial).unwrap();
        fs::write(root.join("offline_added.txt"), "added while stopped").unwrap();

        let (tx2, rx2) = mpsc::channel();
        let db2 = db.clone();
        let h2 = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db2, &Scope::default(), None, true, move |event| {
                tx2.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });
        loop {
            let ev = rx2.recv_timeout(Duration::from_secs(10)).unwrap();
            if ev == WatchEvent::Ready {
                break;
            }
            assert_eq!(ev, WatchEvent::Cached);
        }
        drop(rx2);
        let _ = join_watch_with_nudge(h2, &root.join("nudge2.txt"));

        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            crate::search(&reader, "offline_added", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "offline_removed", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
    }
}
