use super::{
    Mount, MountKind, Mounted, extract_volume_guid, network_uuid, sanitize_network_source,
};
use std::{
    ffi::{OsString, c_char, c_void},
    mem::{MaybeUninit, size_of},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;

const NO_ERROR: u32 = 0;
const ERROR_MORE_DATA: u32 = 234;

type FarProc = Option<unsafe extern "system" fn() -> isize>;

#[repr(C)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLogicalDriveStringsW(buffer_length: u32, buffer: *mut u16) -> u32;
    fn GetDriveTypeW(root_path_name: *const u16) -> u32;
    fn GetVolumeNameForVolumeMountPointW(
        mount_point: *const u16,
        volume_name: *mut u16,
        buffer_length: u32,
    ) -> i32;
    fn GetVolumeInformationW(
        root_path_name: *const u16,
        volume_name_buffer: *mut u16,
        volume_name_size: u32,
        volume_serial_number: *mut u32,
        maximum_component_length: *mut u32,
        file_system_flags: *mut u32,
        file_system_name_buffer: *mut u16,
        file_system_name_size: u32,
    ) -> i32;
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> FarProc;
    fn GetSystemTimeAsFileTime(system_time_as_file_time: *mut FileTime);
    fn GetTickCount64() -> u64;
}

#[link(name = "mpr")]
unsafe extern "system" {
    fn WNetGetConnectionW(local_name: *const u16, remote_name: *mut u16, length: *mut u32) -> u32;
}

fn wide_str(wide: &[u16]) -> Option<String> {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16(&wide[..end]).ok()
}

fn root_wide(path: &Path) -> Vec<u16> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if !matches!(wide.last().copied(), Some(c) if c == u16::from(b'\\') || c == u16::from(b'/')) {
        wide.push(u16::from(b'\\'));
    }
    wide.push(0);
    wide
}

fn drive_type_letter(drive: u8) -> Option<u32> {
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let root = [
        u16::from(drive.to_ascii_uppercase()),
        u16::from(b':'),
        u16::from(b'\\'),
        0,
    ];
    Some(unsafe { GetDriveTypeW(root.as_ptr()) })
}

pub(super) fn is_external(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => true,
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive_type_letter(drive)
            .is_some_and(|kind| matches!(kind, DRIVE_REMOVABLE | DRIVE_REMOTE)),
        _ => false,
    }
}

pub(super) fn volume_serial(path: &Path) -> Option<u64> {
    let wide = root_wide(path);
    volume_serial_w(&wide).map(u64::from)
}

fn volume_serial_w(root_w: &[u16]) -> Option<u32> {
    let mut serial = 0_u32;
    let ok = unsafe {
        GetVolumeInformationW(
            root_w.as_ptr(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        )
    };
    (ok != 0).then_some(serial)
}

fn volume_uuid_w(root_w: &[u16]) -> Option<String> {
    let mut buffer = [0_u16; 128];
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(root_w.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    };
    if ok == 0 {
        return None;
    }
    extract_volume_guid(&wide_str(&buffer)?)
}

fn network_source_w(root_w: &[u16]) -> Option<String> {
    if root_w.len() < 3 || root_w[1] != u16::from(b':') {
        return None;
    }
    // WNetGetConnectionW requires a drive name without trailing backslash (e.g. "Z:").
    let local = [root_w[0], root_w[1], 0];
    let mut buffer = vec![0_u16; 260];
    let mut len = buffer.len() as u32;
    let mut rc = unsafe { WNetGetConnectionW(local.as_ptr(), buffer.as_mut_ptr(), &mut len) };
    if rc == ERROR_MORE_DATA && len > 0 {
        buffer.resize(len as usize, 0);
        rc = unsafe { WNetGetConnectionW(local.as_ptr(), buffer.as_mut_ptr(), &mut len) };
    }
    if rc != NO_ERROR {
        return None;
    }
    wide_str(&buffer)
}

fn boot_id() -> String {
    type NtQuerySystemInformationFn =
        unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
    const SYSTEM_TIME_OF_DAY_INFORMATION: u32 = 3;

    #[repr(C)]
    #[allow(dead_code)]
    struct SystemTimeOfDayInformation {
        boot_time: i64,
        current_time: i64,
        time_zone_bias: i64,
        time_zone_id: u32,
        reserved: u32,
        boot_time_bias: u64,
        sleep_time_bias: u64,
    }

    let ntdll: [u16; 10] = [
        u16::from(b'n'),
        u16::from(b't'),
        u16::from(b'd'),
        u16::from(b'l'),
        u16::from(b'l'),
        u16::from(b'.'),
        u16::from(b'd'),
        u16::from(b'l'),
        u16::from(b'l'),
        0,
    ];
    let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
    if !module.is_null()
        && let Some(proc) = unsafe { GetProcAddress(module, c"NtQuerySystemInformation".as_ptr()) }
    {
        let query = unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQuerySystemInformationFn>(
                proc,
            )
        };
        let mut info = MaybeUninit::<SystemTimeOfDayInformation>::zeroed();
        let mut returned = 0_u32;
        let status = unsafe {
            query(
                SYSTEM_TIME_OF_DAY_INFORMATION,
                info.as_mut_ptr().cast(),
                size_of::<SystemTimeOfDayInformation>() as u32,
                &mut returned,
            )
        };
        if status >= 0 && returned >= size_of::<i64>() as u32 {
            let info = unsafe { info.assume_init() };
            if info.boot_time != 0 {
                return format!("win-boot-{}", info.boot_time);
            }
        }
    }
    let mut ft = FileTime {
        low_date_time: 0,
        high_date_time: 0,
    };
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    let now_100ns = (u64::from(ft.high_date_time) << 32) | u64::from(ft.low_date_time);
    let uptime_100ns = unsafe { GetTickCount64() }.saturating_mul(10_000);
    let boot_min = now_100ns.saturating_sub(uptime_100ns) / 600_000_000;
    format!("win-boot-min-{boot_min}")
}

fn logical_drive_roots() -> Option<Vec<Vec<u16>>> {
    let mut buffer = vec![0_u16; 256];
    loop {
        let len = unsafe { GetLogicalDriveStringsW(buffer.len() as u32, buffer.as_mut_ptr()) };
        if len == 0 {
            return None;
        }
        let len = len as usize;
        if len < buffer.len() {
            let mut roots = Vec::new();
            for entry in buffer[..len].split(|&c| c == 0) {
                if entry.is_empty() {
                    break;
                }
                let mut nul = entry.to_vec();
                nul.push(0);
                roots.push(nul);
            }
            return Some(roots);
        }
        buffer.resize(len + 1, 0);
    }
}

pub(super) fn mounted() -> Option<Mounted> {
    let roots = logical_drive_roots()?;
    let mut result = Mounted::default();
    let mut boot: Option<String> = None;
    for root_w in roots {
        let drive_type = unsafe { GetDriveTypeW(root_w.as_ptr()) };
        let path = PathBuf::from(OsString::from_wide(&root_w[..root_w.len() - 1]));
        match drive_type {
            DRIVE_FIXED => {
                result.points.push(path);
            }
            DRIVE_REMOVABLE => {
                result.points.push(path.clone());
                let Some(uuid) = volume_uuid_w(&root_w) else {
                    continue;
                };
                let Some(serial) = volume_serial_w(&root_w) else {
                    continue;
                };
                let boot = boot.get_or_insert_with(boot_id).clone();
                result.eligible.push(Mount {
                    path,
                    uuid,
                    kind: MountKind::Physical {
                        media_id: u64::from(serial),
                        filesystem_id: [i32::from_ne_bytes(serial.to_ne_bytes()), 0],
                        boot,
                    },
                });
            }
            DRIVE_REMOTE => {
                result.points.push(path.clone());
                let Some(remote) = network_source_w(&root_w) else {
                    continue;
                };
                let sanitized_source = sanitize_network_source(&remote);
                let Some(uuid) = network_uuid("smb", &sanitized_source) else {
                    continue;
                };
                result.eligible.push(Mount {
                    path,
                    uuid,
                    kind: MountKind::Network {
                        protocol: "smb".into(),
                        sanitized_source,
                    },
                });
            }
            _ => {}
        }
    }
    Some(result)
}
