use std::{
    ffi::{OsString, c_void},
    fs::File,
    io,
    mem::{MaybeUninit, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, RawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut, without_provenance_mut},
};

pub(super) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
pub(super) const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
pub(super) const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_SHARE_DELETE: u32 = 0x0000_0004;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
const FILE_ID_INFO_CLASS: i32 = 18;
const FIND_EX_INFO_STANDARD: i32 = 0;
const FIND_EX_INFO_BASIC: i32 = 1;
const FIND_EX_SEARCH_NAME_MATCH: i32 = 0;
const FIND_FIRST_EX_LARGE_FETCH: u32 = 0x0000_0002;
const VOLUME_NAME_DOS: u32 = 0x0000_0000;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_NO_MORE_FILES: i32 = 18;
const ERROR_HANDLE_EOF: i32 = 38;
const ERROR_NOT_SUPPORTED: i32 = 50;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_MORE_DATA: i32 = 234;
const MAX_PATH: usize = 260;

const INVALID_HANDLE_VALUE: RawHandle = without_provenance_mut(!0usize);

#[repr(C)]
#[derive(Clone, Copy)]
struct FileTime {
    dw_low_date_time: u32,
    dw_high_date_time: u32,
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
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct ByHandleFileInformation {
    dw_file_attributes: u32,
    ft_creation_time: FileTime,
    ft_last_access_time: FileTime,
    ft_last_write_time: FileTime,
    dw_volume_serial_number: u32,
    n_file_size_high: u32,
    n_file_size_low: u32,
    n_number_of_links: u32,
    n_file_index_high: u32,
    n_file_index_low: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct Win32FindDataW {
    dw_file_attributes: u32,
    ft_creation_time: FileTime,
    ft_last_access_time: FileTime,
    ft_last_write_time: FileTime,
    n_file_size_high: u32,
    n_file_size_low: u32,
    dw_reserved0: u32,
    dw_reserved1: u32,
    c_file_name: [u16; MAX_PATH],
    c_alternate_file_name: [u16; 14],
}

#[repr(C)]
#[allow(dead_code)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[repr(C)]
struct ThreadPowerThrottlingState {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
const THREAD_POWER_THROTTLING_INFO_CLASS: i32 = 1;
const THREAD_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
const THREAD_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *const c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: RawHandle,
    ) -> RawHandle;
    pub(crate) fn CloseHandle(object: RawHandle) -> i32;
    pub(crate) fn DeviceIoControl(
        device: RawHandle,
        io_control_code: u32,
        in_buffer: *const c_void,
        in_buffer_size: u32,
        out_buffer: *mut c_void,
        out_buffer_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn GetFileInformationByHandle(
        file: RawHandle,
        file_information: *mut ByHandleFileInformation,
    ) -> i32;
    fn GetFileInformationByHandleEx(
        file: RawHandle,
        file_information_class: i32,
        file_information: *mut c_void,
        buffer_size: u32,
    ) -> i32;
    fn GetFinalPathNameByHandleW(
        file: RawHandle,
        file_path: *mut u16,
        cch_file_path: u32,
        flags: u32,
    ) -> u32;
    fn FindFirstFileExW(
        file_name: *const u16,
        info_level_id: i32,
        find_file_data: *mut c_void,
        search_op: i32,
        search_filter: *const c_void,
        additional_flags: u32,
    ) -> RawHandle;
    fn FindNextFileW(find_file: RawHandle, find_file_data: *mut Win32FindDataW) -> i32;
    fn FindClose(find_file: RawHandle) -> i32;
    fn FindFirstFileNameW(
        file_name: *const u16,
        flags: u32,
        string_length: *mut u32,
        link_name: *mut u16,
    ) -> RawHandle;
    fn FindNextFileNameW(
        find_stream: RawHandle,
        string_length: *mut u32,
        link_name: *mut u16,
    ) -> i32;
    fn GetSystemPowerStatus(system_power_status: *mut SystemPowerStatus) -> i32;
    fn GetCurrentThread() -> RawHandle;
    fn SetThreadPriority(thread: RawHandle, priority: i32) -> i32;
    fn SetThreadInformation(
        thread: RawHandle,
        thread_information_class: i32,
        thread_information: *const c_void,
        thread_information_size: u32,
    ) -> i32;
}

struct WinHandle(RawHandle);

impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

struct FindGuard(RawHandle);

impl Drop for FindGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { FindClose(self.0) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub(crate) volume_serial: u64,
    pub(crate) file_id: u128,
    pub(crate) file_attributes: u32,
    pub(crate) reparse_tag: u32,
}

impl FileIdentity {
    pub(crate) fn is_directory(self) -> bool {
        self.file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }
}

fn encode_extended_wide(path: &Path, append_wildcard: bool) -> Option<Vec<u16>> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let abs = std::path::absolute(path).ok()?;
    let units: Vec<u16> = abs.as_os_str().encode_wide().collect();
    if units.is_empty() || units.contains(&0) {
        return None;
    }
    const BACKSLASH: u16 = b'\\' as u16;
    const SLASH: u16 = b'/' as u16;
    const QMARK: u16 = b'?' as u16;
    const DOT: u16 = b'.' as u16;
    const COLON: u16 = b':' as u16;
    const STAR: u16 = b'*' as u16;
    let is_sep = |u: u16| u == BACKSLASH || u == SLASH;

    let mut out = Vec::with_capacity(units.len() + 10);
    if units.len() >= 4
        && is_sep(units[0])
        && is_sep(units[1])
        && (units[2] == QMARK || units[2] == DOT)
        && is_sep(units[3])
    {
        out.extend_from_slice(&units);
        if units.len() == 6 && units[5] == COLON {
            out.push(BACKSLASH);
        }
    } else if units.len() >= 2 && is_sep(units[0]) && is_sep(units[1]) {
        out.extend_from_slice(&[
            BACKSLASH,
            BACKSLASH,
            QMARK,
            BACKSLASH,
            b'U' as u16,
            b'N' as u16,
            b'C' as u16,
            BACKSLASH,
        ]);
        out.extend_from_slice(&units[2..]);
    } else {
        out.extend_from_slice(&[BACKSLASH, BACKSLASH, QMARK, BACKSLASH]);
        out.extend_from_slice(&units);
    }
    if append_wildcard {
        if !out.last().copied().is_some_and(is_sep) {
            out.push(BACKSLASH);
        }
        out.push(STAR);
    }
    out.push(0);
    Some(out)
}

fn has_verbatim_prefix(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                Prefix::Verbatim(_)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::VerbatimUNC(_, _)
                    | Prefix::DeviceNS(_)
            )
    )
}

fn path_from_final_wide(wide: &[u16], keep_verbatim: bool) -> Option<PathBuf> {
    if wide.is_empty() {
        return None;
    }
    if keep_verbatim {
        return Some(PathBuf::from(OsString::from_wide(wide)));
    }
    const BACKSLASH: u16 = b'\\' as u16;
    const QMARK: u16 = b'?' as u16;
    const COLON: u16 = b':' as u16;
    let drive_prefix = [BACKSLASH, BACKSLASH, QMARK, BACKSLASH];
    let unc_prefix = [
        BACKSLASH,
        BACKSLASH,
        QMARK,
        BACKSLASH,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        BACKSLASH,
    ];
    let normalized = if wide.len() >= unc_prefix.len()
        && wide[..unc_prefix.len()]
            .iter()
            .zip(unc_prefix.iter())
            .all(|(&a, &b)| {
                a == b || u8::try_from(a).is_ok_and(|ch| u16::from(ch.to_ascii_uppercase()) == b)
            }) {
        let mut unc = Vec::with_capacity(wide.len() - 6);
        unc.push(BACKSLASH);
        unc.push(BACKSLASH);
        unc.extend_from_slice(&wide[unc_prefix.len()..]);
        unc
    } else if wide.starts_with(&drive_prefix)
        && wide
            .get(4)
            .is_some_and(|&c| u8::try_from(c).is_ok_and(|ch| ch.is_ascii_alphabetic()))
        && wide.get(5) == Some(&COLON)
    {
        wide[drive_prefix.len()..].to_vec()
    } else {
        wide.to_vec()
    };
    Some(PathBuf::from(OsString::from_wide(&normalized)))
}

fn open_metadata_handle(path: &Path) -> io::Result<WinHandle> {
    let wide = encode_extended_wide(path, false)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(WinHandle(handle))
}

fn query_by_handle_info(handle: RawHandle) -> io::Result<ByHandleFileInformation> {
    let mut info = MaybeUninit::<ByHandleFileInformation>::zeroed();
    if unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.assume_init() })
}

fn query_handle_identity(handle: RawHandle) -> io::Result<FileIdentity> {
    let mut tag_info = MaybeUninit::<FileAttributeTagInfo>::zeroed();
    let tag_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            tag_info.as_mut_ptr().cast(),
            size_of::<FileAttributeTagInfo>() as u32,
        )
    };
    let mut cached_by_handle = None;
    let (file_attributes, reparse_tag) = if tag_ok != 0 {
        let info = unsafe { tag_info.assume_init() };
        (info.file_attributes, info.reparse_tag)
    } else {
        let info = query_by_handle_info(handle)?;
        let attrs = info.dw_file_attributes;
        cached_by_handle = Some(info);
        (attrs, 0)
    };

    let mut id_info = MaybeUninit::<FileIdInfo>::zeroed();
    let id_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_ID_INFO_CLASS,
            id_info.as_mut_ptr().cast(),
            size_of::<FileIdInfo>() as u32,
        )
    };
    let (volume_serial, file_id) = if id_ok != 0 {
        let info = unsafe { id_info.assume_init() };
        (info.volume_serial_number, u128::from_le_bytes(info.file_id))
    } else {
        let info = match cached_by_handle {
            Some(info) => info,
            None => query_by_handle_info(handle)?,
        };
        let file_id =
            (u128::from(info.n_file_index_high) << 32) | u128::from(info.n_file_index_low);
        (u64::from(info.dw_volume_serial_number), file_id)
    };

    Ok(FileIdentity {
        volume_serial,
        file_id,
        file_attributes,
        reparse_tag,
    })
}

pub(crate) fn file_identity(path: &Path) -> io::Result<FileIdentity> {
    let handle = open_metadata_handle(path)?;
    query_handle_identity(handle.0)
}

pub(crate) fn handle_identity(file: &File) -> io::Result<FileIdentity> {
    query_handle_identity(file.as_raw_handle())
}

#[cfg(test)]
pub(super) fn directory_id(path: &Path) -> Option<(u64, u128)> {
    let id = file_identity(path).ok()?;
    id.is_directory().then_some((id.volume_serial, id.file_id))
}

/// Validates a directory in one kernel open and returns its deduplication ID when
/// safe to descend (regular local directory or hydrated cloud-filter directory,
/// not a disallowed reparse point like a junction/symlink or a dataless placeholder).
/// Returns `Ok(None)` when the entry should be skipped without recording a scan gap.
pub(super) fn inspect_directory_for_walk(path: &Path) -> io::Result<Option<(u64, u128)>> {
    let id = file_identity(path)?;
    if !super::can_descend_windows_directory(id.file_attributes, id.reparse_tag) {
        return Ok(None);
    }
    Ok(Some((id.volume_serial, id.file_id)))
}

pub(super) fn volume_serial(path: &Path) -> Option<u64> {
    let handle = open_metadata_handle(path).ok()?;
    let info = query_by_handle_info(handle.0).ok()?;
    Some(u64::from(info.dw_volume_serial_number))
}

/// Checks that the current user holds `FILE_LIST_DIRECTORY` access on `path`
/// without opening file data, traversing reparse points, or hydrating cloud folders.
pub(super) fn check_directory_list_access(path: &Path) -> io::Result<()> {
    let wide = encode_extended_wide(path, false)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
            null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let _guard = WinHandle(handle);
    Ok(())
}

/// Real non-hydrating metadata stat for a regular non-reparse MFT file candidate.
/// Returns `Ok(None)` when the path is a directory or reparse point (caller falls back to
/// `visit_entry`'s full symlink/reparse inspection), and `Ok(Some((fast, link_count)))`
/// for regular files with real size, real mtime, and `nNumberOfLinks`.
pub(super) fn stat_mft_regular_file(path: &Path) -> io::Result<Option<(super::FastInfo, u32)>> {
    let handle = open_metadata_handle(path)?;
    let info = query_by_handle_info(handle.0)?;
    let attrs = info.dw_file_attributes;
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 || super::is_windows_reparse_point(attrs) {
        return Ok(None);
    }
    let dataless = super::dataless_win_attributes(attrs);
    let ticks = (u64::from(info.ft_last_write_time.dw_high_date_time) << 32)
        | u64::from(info.ft_last_write_time.dw_low_date_time);
    let size_bytes = if dataless {
        -1
    } else {
        let raw = (u64::from(info.n_file_size_high) << 32) | u64::from(info.n_file_size_low);
        i64::try_from(raw).unwrap_or(i64::MAX)
    };
    Ok(Some((
        super::FastInfo {
            directory: false,
            dataless,
            mtime: crate::index::win_filetime_to_unix(ticks).0,
            size_bytes,
        },
        info.n_number_of_links,
    )))
}

/// Enumerates all hard-link paths on the same drive for a file with `nNumberOfLinks > 1`.
/// Never opens file data or triggers cloud recall.
pub(super) fn enumerate_hard_link_paths(path: &Path) -> Vec<PathBuf> {
    let Some(wide) = encode_extended_wide(path, false) else {
        return Vec::new();
    };
    let raw_str = path.to_string_lossy();
    let trimmed = raw_str.strip_prefix(r"\\?\").unwrap_or(&raw_str);
    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return Vec::new();
    }
    let drive_prefix = format!("{}:", (bytes[0] as char).to_ascii_uppercase());

    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let mut handle = unsafe { FindFirstFileNameW(wide.as_ptr(), 0, &mut len, buf.as_mut_ptr()) };
    if (handle.is_null() || handle == INVALID_HANDLE_VALUE)
        && io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA)
        && len > 0
    {
        buf.resize(len as usize + 1, 0);
        len = buf.len() as u32;
        handle = unsafe { FindFirstFileNameW(wide.as_ptr(), 0, &mut len, buf.as_mut_ptr()) };
    }
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let _guard = FindGuard(handle);

    let mut links = Vec::new();
    let mut push_link = |units: &[u16]| {
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        if end == 0 {
            return;
        }
        let rel = String::from_utf16_lossy(&units[..end]);
        if rel.starts_with('\\') {
            links.push(PathBuf::from(format!("{drive_prefix}{rel}")));
        } else {
            links.push(PathBuf::from(format!("{drive_prefix}\\{rel}")));
        }
    };
    push_link(&buf);

    loop {
        let mut next_len = buf.len() as u32;
        let ok = unsafe { FindNextFileNameW(handle, &mut next_len, buf.as_mut_ptr()) };
        if ok != 0 {
            push_link(&buf);
            continue;
        }
        let err = io::Error::last_os_error().raw_os_error();
        if err == Some(ERROR_MORE_DATA) && next_len > 0 {
            buf.resize(next_len as usize + 1, 0);
            let mut retry_len = buf.len() as u32;
            if unsafe { FindNextFileNameW(handle, &mut retry_len, buf.as_mut_ptr()) } != 0 {
                push_link(&buf);
                continue;
            }
            break;
        }
        if matches!(err, Some(ERROR_HANDLE_EOF | ERROR_NO_MORE_FILES)) || err.is_none() {
            break;
        }
        break;
    }
    links
}

pub(super) fn open_no_recall(path: &Path) -> io::Result<File> {
    let wide = encode_extended_wide(path, false)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let extended = PathBuf::from(OsString::from_wide(&wide[..wide.len() - 1]));
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_NO_RECALL)
        .open(extended)
}

fn is_dot_entry(wide: &[u16]) -> bool {
    const DOT: u16 = b'.' as u16;
    wide == [DOT] || wide == [DOT, DOT]
}

fn enumerate_dir_entries(
    path: &Path,
    info_level: i32,
    additional_flags: u32,
    mut on_entry: impl FnMut(OsString, &Win32FindDataW),
) -> io::Result<()> {
    let pattern = encode_extended_wide(path, true)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut find_data = MaybeUninit::<Win32FindDataW>::zeroed();
    let handle = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            info_level,
            find_data.as_mut_ptr().cast(),
            FIND_EX_SEARCH_NAME_MATCH,
            null(),
            additional_flags,
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(ERROR_FILE_NOT_FOUND | ERROR_NO_MORE_FILES)
        ) {
            return Ok(());
        }
        return Err(err);
    }
    let _guard = FindGuard(handle);
    loop {
        let entry = unsafe { find_data.assume_init_ref() };
        let len = entry
            .c_file_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.c_file_name.len());
        let name_wide = &entry.c_file_name[..len];
        if !name_wide.is_empty() && !is_dot_entry(name_wide) {
            on_entry(OsString::from_wide(name_wide), entry);
        }
        if unsafe { FindNextFileW(handle, find_data.as_mut_ptr()) } == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_FILES) {
                return Ok(());
            }
            return Err(err);
        }
    }
}

#[cfg(test)]
pub(super) fn bulk_children(path: &Path, scratch: &mut Vec<u64>) -> Option<super::Children> {
    let handle = open_metadata_handle(path).ok()?;
    let id = query_handle_identity(handle.0).ok()?;
    if !id.is_directory()
        || super::is_disallowed_windows_reparse(id.file_attributes, id.reparse_tag)
        || super::dataless_win_attributes(id.file_attributes)
    {
        return None;
    }
    bulk_children_verified(path, scratch)
}

/// Enumerates children of a directory already validated by `inspect_directory_for_walk`,
/// avoiding a redundant `CreateFileW` + `GetFileInformationByHandleEx` open per folder.
pub(super) fn bulk_children_verified(
    path: &Path,
    _scratch: &mut Vec<u64>,
) -> Option<super::Children> {
    let mut children = Vec::new();
    enumerate_dir_entries(
        path,
        FIND_EX_INFO_BASIC,
        FIND_FIRST_EX_LARGE_FETCH,
        |name, entry| {
            let attrs = entry.dw_file_attributes;
            let info = if super::is_disallowed_windows_reparse(attrs, entry.dw_reserved0) {
                None
            } else {
                let ticks = (u64::from(entry.ft_last_write_time.dw_high_date_time) << 32)
                    | u64::from(entry.ft_last_write_time.dw_low_date_time);
                let directory = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                let dataless = super::dataless_win_attributes(attrs);
                let size_bytes = if directory {
                    0
                } else if dataless {
                    -1
                } else {
                    let raw = (u64::from(entry.n_file_size_high) << 32)
                        | u64::from(entry.n_file_size_low);
                    i64::try_from(raw).unwrap_or(i64::MAX)
                };
                Some(super::FastInfo {
                    directory,
                    dataless,
                    mtime: crate::index::win_filetime_to_unix(ticks).0,
                    size_bytes,
                })
            };
            children.push((name, info));
        },
    )
    .ok()?;
    Some(children)
}

pub(super) fn children_on_device(path: &Path, device: Option<u64>) -> io::Result<Vec<OsString>> {
    let handle = open_metadata_handle(path)?;
    let id = query_handle_identity(handle.0)?;
    if !id.is_directory() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    if super::is_disallowed_windows_reparse(id.file_attributes, id.reparse_tag)
        || super::dataless_win_attributes(id.file_attributes)
    {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    if let Some(expected_device) = device {
        let info = query_by_handle_info(handle.0)?;
        if u64::from(info.dw_volume_serial_number) != expected_device {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
    }
    let mut children = Vec::new();
    let result = enumerate_dir_entries(path, FIND_EX_INFO_BASIC, 0, |name, _| {
        children.push(name);
    });
    match result {
        Ok(()) => Ok(children),
        Err(err)
            if matches!(
                err.raw_os_error(),
                Some(ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
            ) =>
        {
            children.clear();
            enumerate_dir_entries(path, FIND_EX_INFO_STANDARD, 0, |name, _| {
                children.push(name);
            })?;
            Ok(children)
        }
        Err(err) => Err(err),
    }
}

fn handle_final_path(handle: RawHandle, keep_verbatim: bool) -> Option<PathBuf> {
    let mut stack_buf = [0u16; 512];
    let len = unsafe {
        GetFinalPathNameByHandleW(
            handle,
            stack_buf.as_mut_ptr(),
            stack_buf.len() as u32,
            VOLUME_NAME_DOS,
        )
    };
    if len == 0 {
        return None;
    }
    if (len as usize) < stack_buf.len() {
        return path_from_final_wide(&stack_buf[..len as usize], keep_verbatim);
    }
    let mut heap_buf = vec![0u16; len as usize + 1];
    let written = unsafe {
        GetFinalPathNameByHandleW(
            handle,
            heap_buf.as_mut_ptr(),
            heap_buf.len() as u32,
            VOLUME_NAME_DOS,
        )
    };
    if written == 0 || (written as usize) >= heap_buf.len() {
        return None;
    }
    path_from_final_wide(&heap_buf[..written as usize], keep_verbatim)
}

pub(super) fn filesystem_spelling(path: &Path) -> PathBuf {
    let keep_verbatim = has_verbatim_prefix(path);
    for prefix in path.ancestors() {
        let Ok(handle) = open_metadata_handle(prefix) else {
            continue;
        };
        if let Ok(id) = query_handle_identity(handle.0)
            && super::is_disallowed_windows_reparse(id.file_attributes, id.reparse_tag)
        {
            continue;
        }
        if let Some(mut canonical) = handle_final_path(handle.0, keep_verbatim) {
            let suffix = path.strip_prefix(prefix).expect("ancestor prefix");
            for component in suffix.components() {
                match component {
                    Component::Normal(part) => canonical.push(part),
                    Component::CurDir => {}
                    other => canonical.push(other.as_os_str()),
                }
            }
            return canonical;
        }
    }
    path.to_path_buf()
}

pub(super) fn on_battery_power() -> bool {
    let mut status = MaybeUninit::<SystemPowerStatus>::zeroed();
    if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
        return false;
    }
    unsafe { status.assume_init() }.ac_line_status == 0
}

pub(super) fn low_power_mode() -> bool {
    let mut status = MaybeUninit::<SystemPowerStatus>::zeroed();
    if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
        return false;
    }
    unsafe { status.assume_init() }.system_status_flag != 0
}

pub(super) fn set_background_thread_priority() {
    let thread = unsafe { GetCurrentThread() };
    unsafe {
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
        let state = ThreadPowerThrottlingState {
            version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            control_mask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            state_mask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        };
        let _ = SetThreadInformation(
            thread,
            THREAD_POWER_THROTTLING_INFO_CLASS,
            (&raw const state).cast(),
            size_of::<ThreadPowerThrottlingState>() as u32,
        );
    }
}
