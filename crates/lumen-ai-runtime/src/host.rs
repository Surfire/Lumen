//! Single-source-of-truth OS primitives shared between `lumen-ai-runtime` and `lumen::platform`:
//! lexical path normalization, battery/low-power queries, cloud-placeholder attribute guards
//! (`SF_DATALESS`, `FILE_ATTRIBUTE_RECALL_*`, `FILE_ATTRIBUTE_REPARSE_POINT`), and
//! non-hydrating Windows file handle verification.

use anyhow::Result;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn absolute(p: &Path) -> Result<PathBuf> {
    use std::path::Component::*;
    #[cfg(windows)]
    let p = if p.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        std::path::absolute(p)?
    };
    #[cfg(not(windows))]
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    let mut normalized = PathBuf::new();
    for c in p.components() {
        match c {
            ParentDir => {
                normalized.pop();
            }
            CurDir => {}
            value => normalized.push(value.as_os_str()),
        }
    }
    // Canonicalize /tmp on macOS for developer fixture paths without following arbitrary links.
    #[cfg(target_os = "macos")]
    for prefix in ["/tmp", "/var"] {
        if let Ok(rest) = normalized.strip_prefix(prefix) {
            return Ok(PathBuf::from(format!("/private{prefix}")).join(rest));
        }
    }
    Ok(normalized)
}

#[cfg(target_os = "macos")]
pub fn dataless_flags(flags: u32) -> bool {
    flags & 0x4000_0000 != 0 // SF_DATALESS, Darwin <sys/stat.h>.
}

pub fn dataless_win_attributes(attrs: u32) -> bool {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    attrs
        & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_OFFLINE)
        != 0
}

pub fn is_windows_reparse_point(attrs: u32) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(target_os = "macos")]
pub fn is_dataless(meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    dataless_flags(meta.st_flags())
}

#[cfg(windows)]
pub fn is_dataless(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    dataless_win_attributes(meta.file_attributes())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn is_dataless(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn on_battery_power() -> bool {
    use std::ffi::c_void;
    type Cf = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> Cf;
        fn IOPSGetProvidingPowerSourceType(snapshot: Cf) -> Cf;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(
            the_string: Cf,
            buffer: *mut u8,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: Cf);
    }
    let info = unsafe { IOPSCopyPowerSourcesInfo() };
    if info.is_null() {
        return false;
    }
    let ptype = unsafe { IOPSGetProvidingPowerSourceType(info) };
    let mut buf = [0_u8; 64];
    let ok = !ptype.is_null()
        && unsafe {
            CFStringGetCString(ptype, buf.as_mut_ptr(), buf.len() as isize, 0x0800_0100) != 0
        };
    // `ptype` is borrowed from `info`; only release `info`.
    unsafe { CFRelease(info) };
    if !ok {
        return false;
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    &buf[..len] == b"Battery Power"
}

#[cfg(windows)]
pub fn on_battery_power() -> bool {
    windows::on_battery_power()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn on_battery_power() -> bool {
    false
}

/// Returns `true` when the OS is in Low Power Mode (macOS) or Battery / Energy Saver (Windows).
#[cfg(target_os = "macos")]
pub fn low_power_mode() -> bool {
    use std::ffi::c_char;
    unsafe extern "C" {
        fn notify_register_check(name: *const c_char, out_token: *mut i32) -> u32;
        fn notify_get_state(token: i32, state64: *mut u64) -> u32;
        fn notify_cancel(token: i32) -> u32;
    }
    let mut token = 0_i32;
    let mut enabled = 0_u64;
    let reg =
        unsafe { notify_register_check(c"com.apple.system.lowpowermode".as_ptr(), &raw mut token) };
    if reg != 0 {
        return false;
    }
    let status = unsafe { notify_get_state(token, &raw mut enabled) };
    unsafe {
        notify_cancel(token);
    }
    status == 0 && enabled != 0
}

#[cfg(windows)]
pub fn low_power_mode() -> bool {
    windows::low_power_mode()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn low_power_mode() -> bool {
    false
}

#[cfg(windows)]
pub mod windows {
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
        path::{Path, PathBuf},
    };

    pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    pub const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
    const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
    const FILE_ID_INFO_CLASS: i32 = 18;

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
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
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
        fn GetSystemPowerStatus(system_power_status: *mut SystemPowerStatus) -> i32;
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FileIdentity {
        pub volume_serial: u64,
        pub file_id: u128,
        pub file_attributes: u32,
        pub reparse_tag: u32,
    }

    impl FileIdentity {
        pub fn is_directory(self) -> bool {
            self.file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        }
    }

    pub fn encode_extended_wide(path: &Path, append_wildcard: bool) -> Option<Vec<u16>> {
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

    fn query_by_handle_info(handle: RawHandle) -> io::Result<ByHandleFileInformation> {
        let mut info = MaybeUninit::<ByHandleFileInformation>::zeroed();
        if unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { info.assume_init() })
    }

    /// Query OS file identity attributes from an open Win32 file handle.
    ///
    /// # Safety
    /// `handle` must be a valid, open Win32 file or directory handle for the duration of this call.
    pub unsafe fn query_handle_identity(handle: RawHandle) -> io::Result<FileIdentity> {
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

    pub fn handle_identity(file: &File) -> io::Result<FileIdentity> {
        // SAFETY: `file` owns a live Win32 handle for the duration of the call.
        unsafe { query_handle_identity(file.as_raw_handle()) }
    }

    pub fn open_no_recall(path: &Path) -> io::Result<File> {
        let wide = encode_extended_wide(path, false)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let extended = PathBuf::from(OsString::from_wide(&wide[..wide.len() - 1]));
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_NO_RECALL)
            .open(extended)
    }

    pub fn on_battery_power() -> bool {
        let mut status = MaybeUninit::<SystemPowerStatus>::zeroed();
        if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
            return false;
        }
        unsafe { status.assume_init() }.ac_line_status == 0
    }

    pub fn low_power_mode() -> bool {
        let mut status = MaybeUninit::<SystemPowerStatus>::zeroed();
        if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
            return false;
        }
        unsafe { status.assume_init() }.system_status_flag != 0
    }
}
