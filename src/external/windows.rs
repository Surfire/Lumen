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

const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const INVALID_HANDLE_VALUE: *mut c_void = (-1_isize) as *mut c_void;

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const STORAGE_DEVICE_PROPERTY: u32 = 0;
const PROPERTY_STANDARD_QUERY: u32 = 0;

const BUS_TYPE_1394: u32 = 4;
const BUS_TYPE_USB: u32 = 7;
const BUS_TYPE_SD: u32 = 12;
const BUS_TYPE_MMC: u32 = 13;

type FarProc = Option<unsafe extern "system" fn() -> isize>;

#[repr(C)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[repr(C)]
struct StoragePropertyQuery {
    property_id: u32,
    query_type: u32,
    additional_parameters: [u8; 1],
}

#[repr(C, align(4))]
struct AlignedDescriptorBuf([u8; 512]);

struct HandleGuard(*mut c_void);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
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
    fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *mut c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: *mut c_void,
    ) -> *mut c_void;
    fn DeviceIoControl(
        device: *mut c_void,
        io_control_code: u32,
        in_buffer: *const c_void,
        in_buffer_size: u32,
        out_buffer: *mut c_void,
        out_buffer_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn CloseHandle(object: *mut c_void) -> i32;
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

fn parse_system_drive_letter(value: Option<&str>) -> u8 {
    if let Some(raw) = value {
        let trimmed = raw.trim();
        let bytes = trimmed.as_bytes();
        if bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && (bytes.len() == 1 || bytes.get(1) == Some(&b':'))
        {
            return bytes[0].to_ascii_uppercase();
        }
    }
    b'C'
}

fn is_system_drive_with_env(drive: u8, system_drive_env: Option<&str>) -> bool {
    drive.is_ascii_alphabetic()
        && drive.to_ascii_uppercase() == parse_system_drive_letter(system_drive_env)
}

fn system_drive_env() -> Option<String> {
    std::env::var_os("SystemDrive")
        .or_else(|| std::env::var_os("SYSTEMDRIVE"))
        .and_then(|v| v.into_string().ok())
}

fn parse_storage_bus_type(descriptor: &[u8]) -> Option<u32> {
    // STORAGE_DEVICE_DESCRIPTOR places `BusType` (`STORAGE_BUS_TYPE`, u32) at offset 28..32.
    if descriptor.len() < 32 {
        return None;
    }
    let size = u32::from_le_bytes(descriptor[4..8].try_into().ok()?);
    if size < 32 {
        return None;
    }
    Some(u32::from_le_bytes(descriptor[28..32].try_into().ok()?))
}

fn is_external_bus_type(bus_type: u32) -> bool {
    matches!(
        bus_type,
        BUS_TYPE_1394 | BUS_TYPE_USB | BUS_TYPE_SD | BUS_TYPE_MMC
    )
}

fn classify_fixed_drive(
    drive: u8,
    system_drive_env: Option<&str>,
    probe_bus_type: impl FnOnce(u8) -> Option<u32>,
) -> bool {
    if !drive.is_ascii_alphabetic() || is_system_drive_with_env(drive, system_drive_env) {
        return false;
    }
    probe_bus_type(drive).is_some_and(is_external_bus_type)
}

fn probe_drive_bus_type(drive: u8) -> Option<u32> {
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let device_path = [
        u16::from(b'\\'),
        u16::from(b'\\'),
        u16::from(b'.'),
        u16::from(b'\\'),
        u16::from(drive.to_ascii_uppercase()),
        u16::from(b':'),
        0,
    ];
    let handle = unsafe {
        CreateFileW(
            device_path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null_mut(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let _guard = HandleGuard(handle);
    let query = StoragePropertyQuery {
        property_id: STORAGE_DEVICE_PROPERTY,
        query_type: PROPERTY_STANDARD_QUERY,
        additional_parameters: [0],
    };
    let mut out = AlignedDescriptorBuf([0_u8; 512]);
    let mut returned = 0_u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of::<StoragePropertyQuery>() as u32,
            out.0.as_mut_ptr().cast(),
            size_of::<AlignedDescriptorBuf>() as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let len = (returned as usize).min(out.0.len());
    parse_storage_bus_type(&out.0[..len])
}

fn is_external_fixed_drive(drive: u8) -> bool {
    let env = system_drive_env();
    classify_fixed_drive(drive, env.as_deref(), probe_drive_bus_type)
}

fn drive_letter_from_wide(root_w: &[u16]) -> Option<u8> {
    let first = *root_w.first()?;
    let second = *root_w.get(1)?;
    if second == u16::from(b':') {
        u8::try_from(first).ok().filter(u8::is_ascii_alphabetic)
    } else {
        None
    }
}

pub(super) fn is_external(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => true,
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            drive_type_letter(drive).is_some_and(|kind| match kind {
                DRIVE_REMOVABLE | DRIVE_REMOTE => true,
                DRIVE_FIXED => is_external_fixed_drive(drive),
                _ => false,
            })
        }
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

fn push_physical_mount(
    eligible: &mut Vec<Mount>,
    path: PathBuf,
    root_w: &[u16],
    boot: &mut Option<String>,
) {
    let Some(uuid) = volume_uuid_w(root_w) else {
        return;
    };
    let Some(serial) = volume_serial_w(root_w) else {
        return;
    };
    let boot = boot.get_or_insert_with(boot_id).clone();
    eligible.push(Mount {
        path,
        uuid,
        kind: MountKind::Physical {
            media_id: u64::from(serial),
            filesystem_id: [i32::from_ne_bytes(serial.to_ne_bytes()), 0],
            boot,
        },
    });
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
                result.points.push(path.clone());
                if drive_letter_from_wide(&root_w).is_some_and(is_external_fixed_drive) {
                    push_physical_mount(&mut result.eligible, path, &root_w, &mut boot);
                }
            }
            DRIVE_REMOVABLE => {
                result.points.push(path.clone());
                push_physical_mount(&mut result.eligible, path, &root_w, &mut boot);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor_with_bus(size: u32, bus_type: u32) -> Vec<u8> {
        let mut buf = vec![0_u8; 40];
        buf[0..4].copy_from_slice(&40_u32.to_le_bytes()); // Version
        buf[4..8].copy_from_slice(&size.to_le_bytes()); // Size
        buf[28..32].copy_from_slice(&bus_type.to_le_bytes()); // BusType
        buf
    }

    #[test]
    fn storage_descriptor_bus_type_parsing_handles_valid_and_truncated_buffers() {
        assert_eq!(parse_storage_bus_type(&[0_u8; 31]), None);
        assert_eq!(
            parse_storage_bus_type(&descriptor_with_bus(24, BUS_TYPE_USB)),
            None
        );
        assert_eq!(
            parse_storage_bus_type(&descriptor_with_bus(40, BUS_TYPE_USB)),
            Some(BUS_TYPE_USB)
        );
        assert_eq!(
            parse_storage_bus_type(&descriptor_with_bus(32, BUS_TYPE_1394)),
            Some(BUS_TYPE_1394)
        );
        assert!(is_external_bus_type(BUS_TYPE_1394));
        assert!(is_external_bus_type(BUS_TYPE_USB));
        assert!(is_external_bus_type(BUS_TYPE_SD));
        assert!(is_external_bus_type(BUS_TYPE_MMC));
        assert!(!is_external_bus_type(11)); // BusTypeSata
        assert!(!is_external_bus_type(17)); // BusTypeNvme
    }

    #[test]
    fn fixed_drive_classification_excludes_system_drive_and_internal_buses() {
        let mut probed = false;
        assert!(!classify_fixed_drive(b'c', Some("C:"), |_| {
            probed = true;
            Some(BUS_TYPE_USB)
        }));
        assert!(!probed, "SystemDrive must never be treated as external");

        assert!(!classify_fixed_drive(b'D', Some(r"D:\"), |_| {
            Some(BUS_TYPE_USB)
        }));
        assert!(!classify_fixed_drive(b'C', None, |_| Some(BUS_TYPE_USB)));

        assert!(classify_fixed_drive(b'E', Some("C:"), |_| Some(
            BUS_TYPE_USB
        )));
        assert!(classify_fixed_drive(b'F', Some("C:"), |_| Some(
            BUS_TYPE_1394
        )));
        assert!(classify_fixed_drive(b'G', Some("C:"), |_| Some(
            BUS_TYPE_SD
        )));
        assert!(classify_fixed_drive(b'H', Some("C:"), |_| Some(
            BUS_TYPE_MMC
        )));
        assert!(!classify_fixed_drive(b'E', Some("C:"), |_| Some(17))); // NVMe
        assert!(!classify_fixed_drive(b'E', Some("C:"), |_| Some(11))); // SATA
        assert!(!classify_fixed_drive(b'E', Some("C:"), |_| None));
    }
}
