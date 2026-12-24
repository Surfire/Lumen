#[cfg(any(target_os = "macos", test))]
use anyhow::Context;
use anyhow::{Result, bail};
#[cfg(any(target_os = "macos", test))]
use std::cell::Cell;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
#[cfg(target_os = "macos")]
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(windows)]
#[path = "platform_windows.rs"]
pub(crate) mod windows;

pub fn availability(path: &Path, meta: &fs::Metadata) -> &'static str {
    classify(path, dataless(meta))
}

pub fn classify(path: &Path, dataless: bool) -> &'static str {
    if dataless {
        "placeholder"
    } else if provider(path) {
        "provider_metadata_only"
    } else {
        "local"
    }
}

fn is_provider_folder_name(value: &[u8]) -> bool {
    let equals = |name: &[u8]| value.eq_ignore_ascii_case(name);
    let starts = |prefix: &[u8]| {
        value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    equals(b"onedrive")
        || equals(b"dropbox")
        || equals(b"google drive")
        || equals(b"icloud drive")
        || equals(b"iclouddrive")
        || equals(b"box sync")
        || starts(b"onedrive - ")
        || starts(b"onedrive-")
}

pub(crate) fn home_env() -> Option<std::ffi::OsString> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").filter(|value| !value.is_empty())
    }
}

fn strip_data_volume_prefix_components<'a>(
    mut parts: std::path::Components<'a>,
) -> Option<std::path::Components<'a>> {
    use std::path::Component;
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return None;
    }
    for expected in [b"system".as_slice(), b"volumes", b"data"] {
        match parts.next() {
            Some(Component::Normal(seg))
                if seg.as_encoded_bytes().eq_ignore_ascii_case(expected) => {}
            _ => return None,
        }
    }
    Some(parts)
}

#[cfg(target_os = "macos")]
fn component_eq_macos(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
    use std::{os::unix::ffi::OsStrExt, path::Component};
    match (a, b) {
        (Component::Normal(x), Component::Normal(y)) => {
            let (xb, yb) = (x.as_bytes(), y.as_bytes());
            xb == yb
                || xb.eq_ignore_ascii_case(yb)
                || ((!xb.is_ascii() || !yb.is_ascii()) && cf_equal_folded(xb, yb) == Some(true))
        }
        _ => a == b,
    }
}

#[cfg(windows)]
fn component_eq_windows(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
    use std::path::{Component, Prefix};
    match (a, b) {
        (Component::Prefix(px), Component::Prefix(py)) => match (px.kind(), py.kind()) {
            (
                Prefix::Disk(da) | Prefix::VerbatimDisk(da),
                Prefix::Disk(db) | Prefix::VerbatimDisk(db),
            ) => da.eq_ignore_ascii_case(&db),
            (
                Prefix::UNC(sa, sha) | Prefix::VerbatimUNC(sa, sha),
                Prefix::UNC(sb, shb) | Prefix::VerbatimUNC(sb, shb),
            ) => {
                let seg_eq = |x: &std::ffi::OsStr, y: &std::ffi::OsStr| {
                    x == y
                        || x.to_str().zip(y.to_str()).is_some_and(|(xs, ys)| {
                            xs.eq_ignore_ascii_case(ys)
                                || ((!xs.is_ascii() || !ys.is_ascii())
                                    && xs.to_lowercase() == ys.to_lowercase())
                        })
                };
                seg_eq(sa, sb) && seg_eq(sha, shb)
            }
            (ka, kb) => {
                ka == kb
                    || px
                        .as_os_str()
                        .to_str()
                        .zip(py.as_os_str().to_str())
                        .is_some_and(|(xs, ys)| xs.eq_ignore_ascii_case(ys))
            }
        },
        (Component::Normal(x), Component::Normal(y)) => {
            x == y
                || x.to_str().zip(y.to_str()).is_some_and(|(xs, ys)| {
                    xs.eq_ignore_ascii_case(ys)
                        || ((!xs.is_ascii() || !ys.is_ascii())
                            && xs.to_lowercase() == ys.to_lowercase())
                })
        }
        _ => a == b,
    }
}

pub(crate) fn strip_prefix_folded<'a>(path: &'a Path, prefix: &Path) -> Option<&'a Path> {
    #[cfg(target_os = "macos")]
    {
        use std::path::Component;
        if let Some(after_data) = strip_data_volume_prefix_components(path.components())
            && strip_data_volume_prefix_components(prefix.components()).is_none()
        {
            let mut prefix_comps = prefix.components();
            if matches!(prefix_comps.next(), Some(Component::RootDir)) {
                let mut actual = after_data;
                if prefix_comps.all(|p| actual.next().is_some_and(|a| component_eq_macos(a, p))) {
                    return Some(actual.as_path());
                }
            }
        }
        let mut actual = path.components();
        let matched = prefix
            .components()
            .all(|p| actual.next().is_some_and(|a| component_eq_macos(a, p)));
        matched.then_some(actual.as_path())
    }
    #[cfg(windows)]
    {
        let mut actual = path.components();
        let matched = prefix
            .components()
            .all(|p| actual.next().is_some_and(|a| component_eq_windows(a, p)));
        matched.then_some(actual.as_path())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        path.strip_prefix(prefix).ok()
    }
}

fn direct_home_provider_with(path: &Path, home: Option<&Path>) -> bool {
    use std::path::Component;
    if let Some(home) = home
        && let Some(tail) = strip_prefix_folded(path, home)
        && let Some(Component::Normal(first)) = tail.components().next()
        && is_provider_folder_name(first.as_encoded_bytes())
    {
        return true;
    }
    let mut parts = strip_data_volume_prefix_components(path.components()).unwrap_or_else(|| {
        let mut raw = path.components();
        while matches!(
            raw.clone().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) {
            raw.next();
        }
        raw
    });
    if !matches!(
        parts.next(),
        Some(Component::Normal(users)) if users.as_encoded_bytes().eq_ignore_ascii_case(b"users")
    ) {
        return false;
    }
    if !matches!(parts.next(), Some(Component::Normal(_))) {
        return false;
    }
    matches!(
        parts.next(),
        Some(Component::Normal(first)) if is_provider_folder_name(first.as_encoded_bytes())
    )
}

fn direct_home_provider(path: &Path) -> bool {
    static HOME: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let home = HOME.get_or_init(|| crate::absolute(Path::new(&home_env()?)).ok());
    direct_home_provider_with(path, home.as_deref())
}

fn provider(path: &Path) -> bool {
    let mut prior_library = false;
    for part in path.components() {
        let value = part.as_os_str().as_encoded_bytes();
        let equals = |name: &[u8]| value.eq_ignore_ascii_case(name);
        if prior_library && (equals(b"cloudstorage") || equals(b"mobile documents")) {
            return true;
        }
        prior_library = equals(b"library");
    }
    direct_home_provider(path)
}

#[cfg(target_os = "macos")]
fn dataless(meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    dataless_flags(meta.st_flags())
}
#[cfg(target_os = "macos")]
pub(super) fn dataless_flags(flags: u32) -> bool {
    flags & 0x4000_0000 != 0 // SF_DATALESS, Darwin <sys/stat.h>.
}
#[cfg(windows)]
fn dataless(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    dataless_win_attributes(meta.file_attributes())
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn dataless_win_attributes(attrs: u32) -> bool {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    attrs
        & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_OFFLINE)
        != 0
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_windows_reparse_point(attrs: u32) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_cloud_filter_reparse_tag(tag: u32) -> bool {
    const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
    const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;
    const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;
    (tag & IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD || tag == IO_REPARSE_TAG_ONEDRIVE
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_disallowed_windows_reparse(attrs: u32, tag: u32) -> bool {
    is_windows_reparse_point(attrs) && !is_cloud_filter_reparse_tag(tag)
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn can_descend_windows_directory(attrs: u32, reparse_tag: u32) -> bool {
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
        && !is_disallowed_windows_reparse(attrs, reparse_tag)
        && !dataless_win_attributes(attrs)
}
#[cfg(windows)]
pub(crate) use windows::{
    file_identity as windows_file_identity, handle_identity as windows_handle_identity,
};
#[cfg(windows)]
pub(crate) fn open_no_recall(path: &Path) -> io::Result<File> {
    windows::open_no_recall(path)
}
#[cfg(all(windows, test))]
pub(crate) fn directory_id(path: &Path) -> Option<(u64, u128)> {
    windows::directory_id(path)
}
#[cfg(windows)]
pub(crate) fn inspect_windows_directory(path: &Path) -> io::Result<Option<(u64, u128)>> {
    windows::inspect_directory_for_walk(path)
}
#[cfg(windows)]
pub(crate) fn stat_mft_regular_file(path: &Path) -> io::Result<Option<(FastInfo, u32)>> {
    windows::stat_mft_regular_file(path)
}
#[cfg(windows)]
pub(crate) fn enumerate_hard_link_paths(path: &Path) -> Vec<PathBuf> {
    windows::enumerate_hard_link_paths(path)
}
pub(crate) fn check_directory_list_access(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::check_directory_list_access(path)
    }
    #[cfg(not(windows))]
    {
        fs::read_dir(path).map(|_| ())
    }
}
pub(crate) fn volume_serial(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        windows::volume_serial(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}
pub(crate) fn is_disallowed_reparse_entry(path: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if !is_windows_reparse_point(attrs) {
            return false;
        }
        windows::file_identity(path)
            .map(|id| is_disallowed_windows_reparse(id.file_attributes, id.reparse_tag))
            .unwrap_or(true)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, meta);
        false
    }
}
pub(crate) fn is_allowed_symlink(path: &Path, meta: &fs::Metadata) -> bool {
    if !meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        windows::file_identity(path).is_ok_and(|id| {
            is_windows_reparse_point(id.file_attributes)
                && id.reparse_tag == windows::IO_REPARSE_TAG_SYMLINK
        })
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}
#[cfg(not(any(target_os = "macos", windows)))]
fn dataless(_: &fs::Metadata) -> bool {
    false
}

const DEFAULT_PHYSICAL_MEMORY_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

/// Coarse hardware RAM tier used to scale in-memory index and vector budgets
/// automatically without exposing low-level tuning knobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryTier {
    /// <= 10 GiB physical RAM (8 GiB MacBook Air / 8 GiB Windows laptops).
    Low,
    /// > 10 GiB and < 64 GiB physical RAM (16 / 24 / 32 / 48 GiB hosts).
    Balanced,
    /// >= 64 GiB physical RAM (workstations / high-RAM laptops).
    High,
}

impl MemoryTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Balanced => "balanced",
            Self::High => "high",
        }
    }
}

pub fn memory_tier_for_bytes(ram_bytes: u64) -> MemoryTier {
    if ram_bytes <= 10 * GIB {
        MemoryTier::Low
    } else if ram_bytes < 64 * GIB {
        MemoryTier::Balanced
    } else {
        MemoryTier::High
    }
}

/// Optional benchmark/test RAM override (`LUMEN_RAM_TIER_GIB`, integer 4..=256)
/// so multi-tier memory budgets can be benchmarked reproducibly on any host.
pub(crate) fn effective_memory_bytes() -> u64 {
    if let Ok(raw) = std::env::var("LUMEN_RAM_TIER_GIB")
        && let Ok(gib) = raw.trim().parse::<u64>()
        && (4..=256).contains(&gib)
    {
        return gib * GIB;
    }
    physical_memory_bytes()
}

pub fn memory_tier() -> MemoryTier {
    memory_tier_for_bytes(effective_memory_bytes())
}

/// Returns effective physical RAM rounded to the nearest GiB (respecting `LUMEN_RAM_TIER_GIB`).
pub fn effective_memory_gib() -> u64 {
    effective_memory_bytes().saturating_add(GIB / 2) / GIB
}

pub fn idle_matrix_ttl_for_memory(ram_bytes: u64) -> std::time::Duration {
    match memory_tier_for_bytes(ram_bytes) {
        MemoryTier::Low => std::time::Duration::from_secs(300),
        MemoryTier::Balanced => std::time::Duration::from_secs(900),
        MemoryTier::High => std::time::Duration::from_secs(1800),
    }
}

pub fn idle_matrix_ttl() -> std::time::Duration {
    idle_matrix_ttl_for_memory(effective_memory_bytes())
}

#[cfg(target_os = "macos")]
pub(crate) fn physical_memory_bytes() -> u64 {
    let mut memsize: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    let ok = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut memsize).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok == 0 && size == std::mem::size_of::<u64>() && memsize > 0 {
        memsize
    } else {
        DEFAULT_PHYSICAL_MEMORY_BYTES
    }
}

#[cfg(windows)]
pub(crate) fn physical_memory_bytes() -> u64 {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut status = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    if ok != 0 && status.total_phys > 0 {
        status.total_phys
    } else {
        DEFAULT_PHYSICAL_MEMORY_BYTES
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn physical_memory_bytes() -> u64 {
    DEFAULT_PHYSICAL_MEMORY_BYTES
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThermalPressure {
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[cfg(target_os = "macos")]
pub(crate) fn thermal_pressure() -> ThermalPressure {
    use std::ffi::c_char;
    unsafe extern "C" {
        fn notify_register_check(name: *const c_char, out_token: *mut i32) -> u32;
        fn notify_get_state(token: i32, state64: *mut u64) -> u32;
        fn notify_cancel(token: i32) -> u32;
    }
    let mut token = 0_i32;
    let mut level = 0_u64;
    let reg = unsafe {
        notify_register_check(
            c"com.apple.system.thermalpressurelevel".as_ptr(),
            &raw mut token,
        )
    };
    if reg != 0 {
        return ThermalPressure::Nominal;
    }
    let status = unsafe { notify_get_state(token, &raw mut level) };
    unsafe {
        notify_cancel(token);
    }
    if status != 0 {
        return ThermalPressure::Nominal;
    }
    match level {
        0 => ThermalPressure::Nominal,
        1 => ThermalPressure::Fair,
        2 => ThermalPressure::Serious,
        _ => ThermalPressure::Critical,
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn thermal_pressure() -> ThermalPressure {
    ThermalPressure::Nominal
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

/// Coarse power and thermal policy for background indexing throttling and concurrency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerPolicy {
    AcFull,
    BatteryConserve,
    LowPowerOrHot,
}

pub fn power_policy_for(
    on_battery: bool,
    low_power: bool,
    thermal: ThermalPressure,
) -> PowerPolicy {
    if low_power || thermal >= ThermalPressure::Serious {
        PowerPolicy::LowPowerOrHot
    } else if on_battery {
        PowerPolicy::BatteryConserve
    } else {
        PowerPolicy::AcFull
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn power_policy() -> PowerPolicy {
    power_policy_for(on_battery_power(), low_power_mode(), thermal_pressure())
}

/// Lower the current thread onto efficiency cores / EcoQoS for background indexing work.
#[cfg(target_os = "macos")]
pub fn set_background_thread_priority() {
    const QOS_CLASS_UTILITY: u32 = 0x11;
    const QOS_CLASS_BACKGROUND: u32 = 0x09;
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    let qos = match power_policy() {
        PowerPolicy::AcFull => QOS_CLASS_UTILITY,
        PowerPolicy::BatteryConserve | PowerPolicy::LowPowerOrHot => QOS_CLASS_BACKGROUND,
    };
    unsafe {
        let _ = pthread_set_qos_class_self_np(qos, 0);
    }
}

#[cfg(windows)]
pub fn set_background_thread_priority() {
    windows::set_background_thread_priority();
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn set_background_thread_priority() {}

/// Lower the current process (and calling thread) for background watcher / extractor workers.
pub fn set_background_process_priority() {
    #[cfg(unix)]
    unsafe {
        let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    set_background_thread_priority();
}

const PACE_SLICE: Duration = Duration::from_millis(50);
const PACE_SERIOUS_POLL: Duration = Duration::from_secs(1);
const PACE_SERIOUS_CAP: Duration = Duration::from_secs(30);
const PACE_RECOVERY_MIN_REST: Duration = Duration::from_millis(500);

pub(crate) fn stream_rest_duration(
    work: Duration,
    thermal: ThermalPressure,
    on_battery: bool,
) -> Duration {
    if thermal >= ThermalPressure::Serious {
        return Duration::from_secs(1);
    }
    if work < Duration::from_millis(50) {
        return Duration::ZERO;
    }
    let bounded = work.min(Duration::from_secs(60));
    match (thermal, on_battery) {
        (ThermalPressure::Nominal, false) => bounded
            .mul_f64(2.0)
            .clamp(Duration::from_millis(200), Duration::from_secs(5)),
        (ThermalPressure::Fair, false) => bounded
            .mul_f64(3.5)
            .clamp(Duration::from_millis(300), Duration::from_secs(8)),
        // Enforce a real energy-saving rest floor on battery so fast Apple Silicon
        // GPUs (e.g. 250ms/batch) do not wake the GPU every second.
        (ThermalPressure::Nominal, true) => bounded
            .mul_f64(4.0)
            .clamp(Duration::from_secs(10), Duration::from_secs(20)),
        (ThermalPressure::Fair, true) => bounded
            .mul_f64(7.0)
            .clamp(Duration::from_secs(15), Duration::from_secs(30)),
        (ThermalPressure::Serious | ThermalPressure::Critical, _) => Duration::from_secs(1),
    }
}

pub(crate) fn pace_stream_batch_with(
    work: Duration,
    stop: &AtomicBool,
    sample: impl Fn() -> (ThermalPressure, bool),
    mut sleep_step: impl FnMut(Duration),
) {
    let mut sleep_sliced = |mut remaining: Duration| -> Duration {
        let mut slept = Duration::ZERO;
        while !remaining.is_zero() && !stop.load(Ordering::Acquire) {
            let step = remaining.min(PACE_SLICE);
            sleep_step(step);
            remaining = remaining.saturating_sub(step);
            slept += step;
        }
        slept
    };

    let mut cooled = Duration::ZERO;
    while !stop.load(Ordering::Acquire) {
        let (thermal, on_battery) = sample();
        if thermal >= ThermalPressure::Serious {
            let remaining_cap = PACE_SERIOUS_CAP.saturating_sub(cooled);
            if remaining_cap.is_zero() {
                break;
            }
            cooled += sleep_sliced(PACE_SERIOUS_POLL.min(remaining_cap));
            if cooled >= PACE_SERIOUS_CAP {
                break;
            }
            continue;
        }
        let rest = stream_rest_duration(work, thermal, on_battery);
        if !cooled.is_zero() {
            let target = rest.max(PACE_RECOVERY_MIN_REST);
            sleep_sliced(target.saturating_sub(cooled));
        } else {
            sleep_sliced(rest);
        }
        break;
    }
}

pub(crate) fn pace_stream_batch(work: Duration, stop: &AtomicBool) {
    if work < Duration::from_millis(50) {
        return;
    }
    pace_stream_batch_with(
        work,
        stop,
        || {
            let thermal = thermal_pressure();
            let battery = on_battery_power();
            let low_power = low_power_mode();
            match power_policy_for(battery, low_power, thermal) {
                PowerPolicy::LowPowerOrHot if low_power => {
                    (thermal.max(ThermalPressure::Fair), true)
                }
                PowerPolicy::LowPowerOrHot | PowerPolicy::BatteryConserve | PowerPolicy::AcFull => {
                    (thermal, battery)
                }
            }
        },
        std::thread::sleep,
    );
}

#[cfg(any(target_os = "macos", test))]
struct ReentrantPolicyTracker {
    state: Cell<Option<(usize, i32)>>,
}

#[cfg(any(target_os = "macos", test))]
impl ReentrantPolicyTracker {
    const fn new() -> Self {
        Self {
            state: Cell::new(None),
        }
    }

    fn enter(
        &self,
        get_policy: impl FnOnce() -> i32,
        set_policy: impl FnOnce(i32) -> i32,
    ) -> Result<()> {
        match self.state.get() {
            None => {
                let old = get_policy();
                if old < 0 || set_policy(1) != 0 {
                    return Err(std::io::Error::last_os_error())
                        .context("disable APFS materialization");
                }
                self.state.set(Some((1, old)));
                Ok(())
            }
            Some((depth, old)) => {
                let Some(next) = depth.checked_add(1) else {
                    bail!("APFS materialization guard depth overflow");
                };
                self.state.set(Some((next, old)));
                Ok(())
            }
        }
    }

    fn exit(&self, set_policy: impl FnOnce(i32) -> i32) {
        match self.state.get() {
            Some((1, old)) => {
                self.state.set(None);
                let rc = set_policy(old);
                #[cfg(target_os = "macos")]
                if rc != 0 {
                    eprintln!("lumen: could not restore thread I/O policy");
                }
                #[cfg(not(target_os = "macos"))]
                let _ = rc;
            }
            Some((depth, old)) if depth > 1 => {
                self.state.set(Some((depth - 1, old)));
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    static NO_MATERIALIZATION: ReentrantPolicyTracker = const { ReentrantPolicyTracker::new() };
}

#[cfg(target_os = "macos")]
pub struct NoMaterialization(PhantomData<*const ()>);
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
}
#[cfg(target_os = "macos")]
impl NoMaterialization {
    pub fn enter() -> Result<Self> {
        // Darwin <sys/resource.h>: materialization policy, current thread, OFF.
        NO_MATERIALIZATION.with(|tracker| {
            tracker.enter(
                || unsafe { getiopolicy_np(3, 1) },
                |policy| unsafe { setiopolicy_np(3, 1, policy) },
            )
        })?;
        Ok(Self(PhantomData))
    }
}
#[cfg(target_os = "macos")]
impl Drop for NoMaterialization {
    fn drop(&mut self) {
        // Destructor only restores the policy on the originating thread once
        // the outermost active guard exits.
        let _ = NO_MATERIALIZATION.try_with(|tracker| {
            tracker.exit(|policy| unsafe { setiopolicy_np(3, 1, policy) });
        });
    }
}

fn is_resident(path: &Path, meta: &fs::Metadata) -> bool {
    !dataless(meta) && matches!(availability(path, meta), "local" | "provider_metadata_only")
}

/// Open handle to a verified resident regular file (local or hydrated cloud
/// file with `SF_DATALESS == 0`), keeping thread-level `NoMaterialization`
/// active until the file descriptor is closed.
pub(crate) struct CheckedLocalFile {
    file: File,
    path: PathBuf,
    limit: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume_serial: u64,
    #[cfg(windows)]
    file_id: u128,
    expected_stamp: String,
    #[cfg(target_os = "macos")]
    _io: NoMaterialization,
}

impl CheckedLocalFile {
    /// Re-verify via descriptor metadata that the open file remained a resident
    /// regular file within `limit` and with an unchanged metadata stamp.
    pub(crate) fn verify_unchanged(&self) -> Result<()> {
        let after = self.file.metadata()?;
        if !after.is_file()
            || after.len() > self.limit
            || !is_resident(&self.path, &after)
            || !crate::index::stamp_matches(&self.expected_stamp, &crate::index::stamp(&after))
        {
            bail!("file changed while reading");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if after.dev() != self.dev || after.ino() != self.ino {
                bail!("file changed while reading");
            }
        }
        #[cfg(windows)]
        {
            let id = windows::handle_identity(&self.file)?;
            let path_id = windows::file_identity(&self.path)?;
            if id.is_directory()
                || path_id.is_directory()
                || id.volume_serial != self.volume_serial
                || id.file_id != self.file_id
                || path_id.volume_serial != self.volume_serial
                || path_id.file_id != self.file_id
                || is_disallowed_windows_reparse(id.file_attributes, id.reparse_tag)
                || is_disallowed_windows_reparse(path_id.file_attributes, path_id.reparse_tag)
                || dataless_win_attributes(id.file_attributes)
                || dataless_win_attributes(path_id.file_attributes)
            {
                bail!("file changed while reading");
            }
        }
        Ok(())
    }
}

impl Read for CheckedLocalFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for CheckedLocalFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

/// Both indexing and on-demand reads must reject symlinks in ancestors.
#[cfg(unix)]
pub(crate) fn open_document_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::{ffi::OsStrExt, io::FromRawFd};
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: zero is valid for every open_how field. The syscall
        // borrows the NUL-terminated name and this fixed-size input only.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_NO_SYMLINKS;
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                libc::AT_FDCWD,
                name.as_ptr(),
                &how,
                size_of::<libc::open_how>(),
            )
        };
        if fd >= 0 {
            // SAFETY: openat2 returned a fresh owned descriptor.
            return Ok(unsafe { File::from_raw_fd(fd as libc::c_int) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOSYS) {
            return Err(error);
        }
    }
    #[cfg(target_os = "macos")]
    let flags = libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK;
    #[cfg(not(target_os = "macos"))]
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    #[cfg(target_os = "linux")]
    {
        // Older kernels and some emulators lack openat2. Check the actual
        // descriptor's resolved path before handing out any bytes.
        use std::os::fd::AsRawFd;
        let resolved = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        if resolved != std::path::absolute(path)? {
            return Err(io::Error::from_raw_os_error(libc::ELOOP));
        }
    }
    Ok(file)
}

/// Open a resident regular file (local or hydrated cloud file) without following
/// symlinks/reparse points and without materializing cloud placeholders.
#[cfg(unix)]
pub(crate) fn open_local_checked(
    path: &Path,
    limit: u64,
    stamp: Option<&str>,
) -> Result<CheckedLocalFile> {
    #[cfg(target_os = "macos")]
    let io = NoMaterialization::enter()?;
    let preflight = fs::symlink_metadata(path)?;
    if !preflight.is_file() || preflight.len() > limit || !is_resident(path, &preflight) {
        bail!("not a small resident regular file");
    }
    use std::os::unix::fs::MetadataExt;
    let file = open_document_no_follow(path)?;
    let opened = file.metadata()?;
    if !opened.is_file()
        || opened.dev() != preflight.dev()
        || opened.ino() != preflight.ino()
        || opened.len() > limit
        || !is_resident(path, &opened)
    {
        bail!("file changed or is not resident");
    }
    let opened_stamp = crate::index::stamp(&opened);
    if stamp.is_some_and(|expected| !crate::index::stamp_matches(expected, &opened_stamp)) {
        bail!("file changed before reading");
    }
    Ok(CheckedLocalFile {
        file,
        path: path.to_path_buf(),
        limit,
        dev: opened.dev(),
        ino: opened.ino(),
        expected_stamp: opened_stamp,
        #[cfg(target_os = "macos")]
        _io: io,
    })
}

/// Open a resident regular file on Windows (local or hydrated Cloud Filter file),
/// rejecting disallowed reparse points and cloud placeholders without recall.
#[cfg(windows)]
pub(crate) fn open_local_checked(
    path: &Path,
    limit: u64,
    stamp: Option<&str>,
) -> Result<CheckedLocalFile> {
    let preflight = fs::symlink_metadata(path)?;
    let preflight_id = windows::file_identity(path)?;
    if !preflight.is_file()
        || preflight_id.is_directory()
        || is_disallowed_windows_reparse(preflight_id.file_attributes, preflight_id.reparse_tag)
        || dataless_win_attributes(preflight_id.file_attributes)
        || preflight.len() > limit
        || !is_resident(path, &preflight)
    {
        bail!("not a small resident regular file");
    }
    let file = windows::open_no_recall(path)?;
    let opened = file.metadata()?;
    let opened_id = windows::handle_identity(&file)?;
    let preflight_stamp = crate::index::stamp(&preflight);
    let opened_stamp = crate::index::stamp(&opened);
    if !opened.is_file()
        || opened_id.is_directory()
        || opened_id.volume_serial != preflight_id.volume_serial
        || opened_id.file_id != preflight_id.file_id
        || is_disallowed_windows_reparse(opened_id.file_attributes, opened_id.reparse_tag)
        || dataless_win_attributes(opened_id.file_attributes)
        || opened.len() != preflight.len()
        || opened.len() > limit
        || !is_resident(path, &opened)
        || !crate::index::stamp_matches(&preflight_stamp, &opened_stamp)
    {
        bail!("file changed or is not resident");
    }
    if stamp.is_some_and(|expected| !crate::index::stamp_matches(expected, &opened_stamp)) {
        bail!("file changed before reading");
    }
    Ok(CheckedLocalFile {
        file,
        path: path.to_path_buf(),
        limit,
        volume_serial: opened_id.volume_serial,
        file_id: opened_id.file_id,
        expected_stamp: opened_stamp,
    })
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn open_local_checked(
    path: &Path,
    limit: u64,
    stamp: Option<&str>,
) -> Result<CheckedLocalFile> {
    let preflight = fs::symlink_metadata(path)?;
    if !preflight.is_file() || preflight.len() > limit || !is_resident(path, &preflight) {
        bail!("not a small resident regular file");
    }
    let file = File::open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || opened.len() > limit || !is_resident(path, &opened) {
        bail!("file changed or is not resident");
    }
    let opened_stamp = crate::index::stamp(&opened);
    if stamp.is_some_and(|expected| !crate::index::stamp_matches(expected, &opened_stamp)) {
        bail!("file changed before reading");
    }
    Ok(CheckedLocalFile {
        file,
        path: path.to_path_buf(),
        limit,
        expected_stamp: opened_stamp,
    })
}

/// Accept resident regular files only (local or hydrated cloud files with
/// `SF_DATALESS == 0`), no symlink of any component on macOS. Placeholders
/// remain unreadable even if a race changes flags after preflight.
#[allow(dead_code)]
pub fn read_local(path: &Path, limit: u64) -> Result<Vec<u8>> {
    read_local_checked(path, limit, None)
}

pub(crate) fn read_local_checked(path: &Path, limit: u64, stamp: Option<&str>) -> Result<Vec<u8>> {
    let mut file = open_local_checked(path, limit, stamp)?;
    let mut data = Vec::new();
    Read::take(&mut file, limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        bail!("file exceeded size limit");
    }
    file.verify_unchanged()?;
    Ok(data)
}

/// Decode a Windows codepage byte slice (e.g. 936 GBK, 950 Big5, 932 Shift-JIS,
/// 1252 Windows-1252) to UTF-8 via CoreFoundation on macOS.
#[cfg(target_os = "macos")]
pub(crate) fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    use std::ffi::c_void;
    type Cf = *const c_void;
    #[repr(C)]
    struct CfRange {
        location: isize,
        length: isize,
    }
    const K_CF_STRING_ENCODING_INVALID_ID: u32 = 0xffff_ffff;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringConvertWindowsCodepageToEncoding(codepage: u32) -> u32;
        fn CFStringCreateWithBytes(
            allocator: Cf,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external: u8,
        ) -> Cf;
        fn CFStringGetLength(text: Cf) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetBytes(
            text: Cf,
            range: CfRange,
            encoding: u32,
            loss_byte: u8,
            is_external: u8,
            buffer: *mut u8,
            max_buf_len: isize,
            used_buf_len: *mut isize,
        ) -> isize;
        fn CFRelease(object: Cf);
    }
    let encoding = unsafe { CFStringConvertWindowsCodepageToEncoding(codepage) };
    if encoding == K_CF_STRING_ENCODING_INVALID_ID {
        return None;
    }
    let len = isize::try_from(bytes.len()).ok()?;
    let cf = unsafe { CFStringCreateWithBytes(std::ptr::null(), bytes.as_ptr(), len, encoding, 0) };
    if cf.is_null() {
        return None;
    }
    let cf_len = unsafe { CFStringGetLength(cf) };
    if cf_len == 0 {
        unsafe { CFRelease(cf) };
        return Some(String::new());
    }
    if cf_len < 0 {
        unsafe { CFRelease(cf) };
        return None;
    }
    let max_size = unsafe { CFStringGetMaximumSizeForEncoding(cf_len, K_CF_STRING_ENCODING_UTF8) };
    if max_size < 0 {
        unsafe { CFRelease(cf) };
        return None;
    }
    let cap = usize::try_from(max_size).ok()?;
    let mut buf = vec![0u8; cap];
    let mut used_len: isize = 0;
    let converted = unsafe {
        let converted = CFStringGetBytes(
            cf,
            CfRange {
                location: 0,
                length: cf_len,
            },
            K_CF_STRING_ENCODING_UTF8,
            0,
            0,
            buf.as_mut_ptr(),
            buf.len() as isize,
            &mut used_len,
        );
        CFRelease(cf);
        converted
    };
    if converted != cf_len || used_len < 0 || (used_len as usize) > buf.len() {
        return None;
    }
    buf.truncate(used_len as usize);
    String::from_utf8(buf).ok()
}

#[cfg(windows)]
pub(crate) fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if codepage == 65001 {
        return std::str::from_utf8(bytes).ok().map(str::to_owned);
    }
    if codepage == 1252 {
        return Some(
            bytes
                .iter()
                .map(|&b| crate::legacy_office::cp1252_byte(b))
                .collect(),
        );
    }
    let len = i32::try_from(bytes.len()).ok()?;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            multi_byte_str: *const u8,
            multi_byte_len: i32,
            wide_char_str: *mut u16,
            wide_char_len: i32,
        ) -> i32;
    }
    let wide_len =
        unsafe { MultiByteToWideChar(codepage, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    if wide_len <= 0 {
        return None;
    }
    let mut wide = vec![0u16; wide_len as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            wide_len,
        )
    };
    if written <= 0 {
        return None;
    }
    String::from_utf16(&wide[..written as usize]).ok()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    match codepage {
        65001 => std::str::from_utf8(bytes).ok().map(str::to_owned),
        1252 => Some(
            bytes
                .iter()
                .map(|&b| crate::legacy_office::cp1252_byte(b))
                .collect(),
        ),
        #[cfg(target_os = "linux")]
        932 | 936 | 949 | 950 => {
            // These Windows code pages are stateless. Even single-byte
            // half-width katakana require at most three UTF-8 bytes.
            let from = std::ffi::CString::new(format!("CP{codepage}")).ok()?;
            let mut output = vec![0u8; bytes.len().checked_mul(3)?];
            let mut src = bytes.as_ptr().cast_mut().cast();
            let mut dst = output.as_mut_ptr().cast();
            let mut left = bytes.len();
            let mut room = output.len();
            // SAFETY: iconv advances the pointers within the supplied bounds
            // without mutating the source. Each call owns its converter.
            let converted = unsafe {
                let cd = libc::iconv_open(c"UTF-8".as_ptr(), from.as_ptr());
                if cd == (-1isize) as libc::iconv_t {
                    return None;
                }
                let n = libc::iconv(cd, &mut src, &mut left, &mut dst, &mut room);
                libc::iconv_close(cd);
                n
            };
            if converted != 0 || left != 0 {
                return None;
            }
            output.truncate(output.len() - room);
            String::from_utf8(output).ok()
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
#[inline]
fn is_bmp_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

#[cfg(target_os = "macos")]
#[inline]
fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{2ffff}')
}

#[cfg(target_os = "macos")]
mod cf_pinyin {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;

    type Cf = *const c_void;
    type CfMut = *mut c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: Cf,
            bytes: *const u8,
            n: isize,
            encoding: u32,
            is_external: u8,
        ) -> Cf;
        fn CFStringCreateMutableCopy(allocator: Cf, capacity: isize, text: Cf) -> CfMut;
        fn CFStringTransform(text: CfMut, range: *mut c_void, transform: Cf, reverse: u8) -> u8;
        fn CFStringGetCString(text: Cf, buffer: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFRelease(object: Cf);
        static kCFStringTransformMandarinLatin: Cf;
        static kCFStringTransformStripDiacritics: Cf;
    }

    const SEGMENT_CACHE_CAP: usize = 8192;
    const BATCH_MAX_BYTES: usize = 4096;
    const BATCH_DELIM: char = '\x1f';

    struct State {
        segments: HashMap<String, String>,
        c_buf: Vec<u8>,
        latin_buf: String,
    }

    impl State {
        fn new() -> Self {
            Self {
                segments: HashMap::new(),
                c_buf: Vec::new(),
                latin_buf: String::new(),
            }
        }
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::new());
    }

    fn transform_raw(text: &str, buf: &mut Vec<u8>) -> Option<String> {
        let null = std::ptr::null();
        let raw = unsafe {
            CFStringCreateWithBytes(null, text.as_ptr(), text.len() as isize, 0x0800_0100, 0)
        };
        if raw.is_null() {
            return None;
        }
        let mutable = unsafe { CFStringCreateMutableCopy(null, 0, raw) };
        unsafe { CFRelease(raw) };
        if mutable.is_null() {
            return None;
        }
        let needed = text.len().saturating_mul(8).saturating_add(16);
        buf.clear();
        buf.resize(needed, 0);
        let ok = unsafe {
            let range = std::ptr::null_mut();
            let ok = CFStringTransform(mutable, range, kCFStringTransformMandarinLatin, 0) != 0
                && CFStringTransform(mutable, range, kCFStringTransformStripDiacritics, 0) != 0
                && CFStringGetCString(mutable, buf.as_mut_ptr(), buf.len() as isize, 0x0800_0100)
                    != 0;
            CFRelease(mutable);
            ok
        };
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let out = String::from_utf8_lossy(&buf[..end]).into_owned();
        if buf.capacity() > 65_536 {
            buf.shrink_to(4096);
        }
        Some(out)
    }

    fn finish_latin(latin: &str) -> (String, String) {
        let mut full = String::with_capacity(latin.len());
        let mut initials = String::new();
        for word in latin
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            if let Some(&first) = word.as_bytes().first() {
                initials.push(first.to_ascii_lowercase() as char);
            }
            for &b in word.as_bytes() {
                full.push(b.to_ascii_lowercase() as char);
            }
        }
        (full, initials)
    }

    /// Reassemble cached BMP-Han segments with ASCII boundaries so the resulting
    /// token stream is bit-for-bit identical to running `CFStringTransform` on
    /// `contextual` as a whole: ICU inserts spaces between BMP Han and ASCII
    /// letters, leaves digits unspaced, and splits on non-alphanumeric ASCII.
    fn try_fast_from_contextual(contextual: &str, state: &mut State) -> Option<(String, String)> {
        if !contextual
            .chars()
            .all(|c| (c.is_ascii() && c != '\0') || super::is_bmp_han(c))
        {
            return None;
        }
        state.latin_buf.clear();
        let bytes = contextual.as_bytes();
        let mut i = 0;
        while i < contextual.len() {
            if bytes[i] < 0x80 {
                let start = i;
                while i < contextual.len() && bytes[i] < 0x80 {
                    i += 1;
                }
                state.latin_buf.push_str(&contextual[start..i]);
            } else {
                let start = i;
                let mut end = i;
                while end < contextual.len() && bytes[end] >= 0x80 {
                    let ch = contextual[end..].chars().next()?;
                    end += ch.len_utf8();
                }
                let seg = &contextual[start..end];
                if !state.segments.contains_key(seg) {
                    let transformed = transform_raw(seg, &mut state.c_buf)?;
                    if state.segments.len() >= SEGMENT_CACHE_CAP {
                        state.segments.clear();
                    }
                    state.segments.insert(seg.to_owned(), transformed);
                }
                let trans = &state.segments[seg];
                if trans.is_empty()
                    || !trans.bytes().all(|b| b.is_ascii_lowercase() || b == b' ')
                    || !trans.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                    || !trans.bytes().last().is_some_and(|b| b.is_ascii_lowercase())
                {
                    return None;
                }
                if start > 0 && bytes[start - 1].is_ascii_alphabetic() {
                    state.latin_buf.push(' ');
                }
                state.latin_buf.push_str(trans);
                if end < contextual.len() && bytes[end].is_ascii_alphabetic() {
                    state.latin_buf.push(' ');
                }
                i = end;
            }
        }
        Some(finish_latin(&state.latin_buf))
    }

    pub(super) fn pinyin(name: &str) -> (String, String) {
        if name.is_ascii() || !name.chars().any(super::is_han) {
            return Default::default();
        }
        let contextual = crate::pinyin::contextual_input(name);
        if let Ok(result) = STATE.try_with(|cell| {
            let mut state = cell.borrow_mut();
            if let Some(pair) = try_fast_from_contextual(&contextual, &mut state) {
                return pair;
            }
            transform_raw(&contextual, &mut state.c_buf)
                .map(|latin| finish_latin(&latin))
                .unwrap_or_default()
        }) {
            return result;
        }
        let mut buf = Vec::new();
        transform_raw(&contextual, &mut buf)
            .map(|latin| finish_latin(&latin))
            .unwrap_or_default()
    }

    /// Convert a slice of names to `(full, initials)` pinyin pairs using the
    /// thread-local Han-segment cache and `\x1f`-isolated batch transforms for
    /// non-fast-path entries.
    pub(super) fn pinyin_batch(names: &[&str]) -> Vec<(String, String)> {
        let mut out = vec![Default::default(); names.len()];
        let Ok(()) = STATE.try_with(|cell| {
            let mut state = cell.borrow_mut();
            let mut fallback: Vec<(usize, String)> = Vec::new();
            for (idx, &name) in names.iter().enumerate() {
                if name.is_ascii() || !name.chars().any(super::is_han) {
                    continue;
                }
                let contextual = crate::pinyin::contextual_input(name);
                if let Some(pair) = try_fast_from_contextual(&contextual, &mut state) {
                    out[idx] = pair;
                } else if contextual.contains(BATCH_DELIM) || contextual.contains('\0') {
                    if let Some(latin) = transform_raw(&contextual, &mut state.c_buf) {
                        out[idx] = finish_latin(&latin);
                    }
                } else {
                    fallback.push((idx, contextual.into_owned()));
                }
            }
            let mut pos = 0;
            while pos < fallback.len() {
                let start = pos;
                let mut joined = String::new();
                while pos < fallback.len()
                    && (pos == start || joined.len() + 1 + fallback[pos].1.len() <= BATCH_MAX_BYTES)
                {
                    if pos > start {
                        joined.push(BATCH_DELIM);
                    }
                    joined.push_str(&fallback[pos].1);
                    pos += 1;
                }
                let slice = &fallback[start..pos];
                if slice.len() == 1 {
                    if let Some(latin) = transform_raw(&slice[0].1, &mut state.c_buf) {
                        out[slice[0].0] = finish_latin(&latin);
                    }
                } else if let Some(latin) = transform_raw(&joined, &mut state.c_buf)
                    && latin.split(BATCH_DELIM).count() == slice.len()
                {
                    for ((idx, _), part) in slice.iter().zip(latin.split(BATCH_DELIM)) {
                        out[*idx] = finish_latin(part);
                    }
                } else {
                    for (idx, item) in slice {
                        if let Some(latin) = transform_raw(item, &mut state.c_buf) {
                            out[*idx] = finish_latin(&latin);
                        }
                    }
                }
            }
        }) else {
            return names.iter().map(|name| pinyin(name)).collect();
        };
        out
    }
}

#[cfg(target_os = "macos")]
pub fn pinyin(name: &str) -> (String, String) {
    cf_pinyin::pinyin(name)
}

#[cfg(target_os = "macos")]
pub fn pinyin_batch(names: &[&str]) -> Vec<(String, String)> {
    cf_pinyin::pinyin_batch(names)
}

#[cfg(not(target_os = "macos"))]
pub fn pinyin(name: &str) -> (String, String) {
    crate::pinyin::offline_pinyin(name)
}

#[cfg(not(target_os = "macos"))]
pub fn pinyin_batch(names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .map(|name| crate::pinyin::offline_pinyin(name))
        .collect()
}

#[derive(Debug)]
pub struct FastInfo {
    pub directory: bool,
    pub dataless: bool,
    pub mtime: i64,
    pub size_bytes: i64,
}
type Children = Vec<(std::ffi::OsString, Option<FastInfo>)>;

/// Darwin batch metadata enumeration. If the filesystem or any record layout
/// is not compatible, discard the incomplete batch and use normal enumeration.
#[cfg(target_os = "macos")]
pub fn bulk_children(path: &Path, scratch: &mut Vec<u64>) -> Option<Children> {
    use std::ffi::OsString;
    use std::os::{
        fd::AsRawFd,
        unix::{ffi::OsStringExt, fs::OpenOptionsExt},
    };
    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        common: u32,
        vol: u32,
        dir: u32,
        file: u32,
        fork: u32,
    }
    const NAME: u32 = 0x0000_0001;
    const KIND: u32 = 0x0000_0008;
    const MODTIME: u32 = 0x0000_0400;
    const FLAGS: u32 = 0x0004_0000;
    const ERROR: u32 = 0x2000_0000;
    const RETURNED: u32 = 0x8000_0000;
    const DATALESS: u32 = 0x4000_0000;
    const FILE_DATALENGTH: u32 = 0x0000_0200;
    let mut a = AttrList {
        bitmapcount: 5,
        reserved: 0,
        common: RETURNED | NAME | KIND | MODTIME | FLAGS | ERROR,
        vol: 0,
        dir: 0,
        file: FILE_DATALENGTH,
        fork: 0,
    };
    let fd = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)
        .ok()?;
    scratch.resize(8192, 0);
    let buf = scratch;
    let mut children = Vec::new();
    let u32at = |data: &[u8], offset: usize| {
        Some(u32::from_ne_bytes(
            data.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    loop {
        let found = unsafe {
            libc::getattrlistbulk(
                fd.as_raw_fd(),
                (&mut a as *mut AttrList).cast(),
                buf.as_mut_ptr().cast(),
                buf.len() * 8,
                0,
            )
        };
        if found < 0 {
            return None;
        }
        if found == 0 {
            return Some(children);
        }
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8) };
        let mut base = 0usize;
        for _ in 0..found {
            let len = u32at(bytes, base)? as usize;
            if len < 24 {
                return None;
            }
            let r = bytes.get(base..base + len)?;
            base += len;
            let fields = u32at(r, 4)?;
            let file_fields = u32at(r, 16)?;
            if fields & ERROR != 0 && u32at(r, 24)? != 0 {
                return None;
            }
            if fields & NAME == 0 {
                return None;
            }
            let i = 24 + if fields & ERROR != 0 { 4 } else { 0 };
            let relative = u32at(r, i)? as i32;
            let start = i.checked_add_signed(relative as isize)?;
            let size = u32at(r, i + 4)? as usize;
            let name = r.get(start..start.checked_add(size)?)?.strip_suffix(&[0])?;
            if name.is_empty()
                || name == b"."
                || name == b".."
                || name.contains(&0)
                || name.contains(&b'/')
            {
                return None;
            }
            let info = if fields & (KIND | MODTIME | FLAGS) == (KIND | MODTIME | FLAGS) {
                let kind = u32at(r, i + 8)?;
                if kind == 5 {
                    // Emit VSYMLINK (VLNK) with None so Walk::visit handles 1-level symlinks.
                    None
                } else if matches!(kind, 1 | 2) {
                    let dataless = u32at(r, i + 28)? & DATALESS != 0;
                    let size_bytes = if kind == 1 && !dataless && file_fields & FILE_DATALENGTH != 0
                    {
                        r.get(i + 32..i + 40)
                            .and_then(|s| s.try_into().ok())
                            .map(i64::from_ne_bytes)
                            .filter(|&v| v >= 0)
                            .unwrap_or(-1)
                    } else if kind == 2 {
                        0
                    } else {
                        -1
                    };
                    Some(FastInfo {
                        directory: kind == 2,
                        // Darwin packs attributes on 4-byte boundaries; MODTIME
                        // is a timespec between the object type and flags.
                        mtime: i64::from_ne_bytes(r.get(i + 12..i + 20)?.try_into().ok()?),
                        dataless,
                        size_bytes,
                    })
                } else {
                    continue;
                }
            } else {
                None
            };
            children.push((OsString::from_vec(name.to_vec()), info));
        }
    }
}

#[cfg(all(windows, test))]
pub fn bulk_children(path: &Path, scratch: &mut Vec<u64>) -> Option<Children> {
    windows::bulk_children(path, scratch)
}

#[cfg(windows)]
pub(crate) fn bulk_children_verified(path: &Path, scratch: &mut Vec<u64>) -> Option<Children> {
    windows::bulk_children_verified(path, scratch)
}

#[cfg(not(windows))]
pub(crate) fn bulk_children_verified(path: &Path, scratch: &mut Vec<u64>) -> Option<Children> {
    bulk_children(path, scratch)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn bulk_children(_: &Path, _: &mut Vec<u64>) -> Option<Children> {
    None
}

/// The fallback also opens by descriptor to retain the bulk path's nofollow
/// policy if a directory is swapped for a symlink between metadata and listing.
#[cfg(target_os = "macos")]
pub fn children_on_device(
    path: &Path,
    device: Option<u64>,
) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::{
        ffi::OsString,
        io,
        os::{
            fd::IntoRawFd,
            unix::{ffi::OsStringExt, fs::OpenOptionsExt},
        },
    };
    let directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)?;
    if let Some(device) = device {
        use std::os::unix::fs::MetadataExt;
        if directory.metadata()?.dev() != device {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
    }
    let fd = directory.into_raw_fd();
    let directory = unsafe { libc::fdopendir(fd) };
    if directory.is_null() {
        let error = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(error);
    }
    let mut children = Vec::new();
    let result = loop {
        // readdir distinguishes EOF and failure through errno.
        let entry = unsafe {
            *libc::__error() = 0;
            libc::readdir(directory)
        };
        if entry.is_null() {
            let errno = unsafe { *libc::__error() };
            break if errno == 0 {
                Ok(children)
            } else {
                Err(io::Error::from_raw_os_error(errno))
            };
        }
        let entry = unsafe { &*entry };
        let name = unsafe {
            std::slice::from_raw_parts(entry.d_name.as_ptr().cast(), entry.d_namlen.into())
        };
        if name != b"." && name != b".." {
            children.push(OsString::from_vec(name.to_vec()));
        }
    };
    unsafe { libc::closedir(directory) };
    result
}

#[cfg(windows)]
pub fn children_on_device(
    path: &Path,
    device: Option<u64>,
) -> std::io::Result<Vec<std::ffi::OsString>> {
    windows::children_on_device(path, device)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn children_on_device(path: &Path, _: Option<u64>) -> std::io::Result<Vec<std::ffi::OsString>> {
    fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

#[cfg(target_os = "macos")]
pub(super) fn descriptor_path(fd: &File) -> Option<std::path::PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let mut bytes = [0u8; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETPATH, bytes.as_mut_ptr()) } != 0 {
        return None;
    }
    let result = CStr::from_bytes_until_nul(&bytes).ok()?;
    let path = Path::new(OsStr::from_bytes(result.to_bytes()));
    path.is_absolute().then(|| {
        path.strip_prefix("/System/Volumes/Data")
            .map_or_else(|_| path.to_path_buf(), |rest| Path::new("/").join(rest))
    })
}

/// APFS can resolve a path whose spelling differs from the spelling FSEvents
/// delivers. Resolve only through the nearest real, reachable prefix.
#[cfg(target_os = "macos")]
pub fn filesystem_spelling(path: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::OpenOptionsExt;
    for prefix in path.ancestors() {
        let Ok(fd) = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EVTONLY | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
            .open(prefix)
        else {
            continue;
        };
        if let Some(canonical) = descriptor_path(&fd) {
            let suffix = path.strip_prefix(prefix).expect("ancestor prefix");
            return if suffix.as_os_str().is_empty() {
                canonical
            } else {
                canonical.join(suffix)
            };
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
pub fn filesystem_spelling(path: &Path) -> std::path::PathBuf {
    windows::filesystem_spelling(path)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn filesystem_spelling(path: &Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(target_os = "macos")]
fn normalized_macos_components(path: &Path) -> Vec<&std::ffi::OsStr> {
    use std::path::Component;
    let parts: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|c| match c {
            Component::CurDir => None,
            _ => Some(c.as_os_str()),
        })
        .collect();
    let rest: &[&std::ffi::OsStr] = &parts;
    if rest.len() > 4
        && rest[0] == std::ffi::OsStr::new("/")
        && rest[1].as_encoded_bytes().eq_ignore_ascii_case(b"system")
        && rest[2].as_encoded_bytes().eq_ignore_ascii_case(b"volumes")
        && rest[3].as_encoded_bytes().eq_ignore_ascii_case(b"data")
    {
        // Keep a root marker at index 0 alongside the remaining segments.
        let mut out = Vec::with_capacity(rest.len() - 3);
        out.push(rest[0]);
        out.extend_from_slice(&rest[4..]);
        return normalize_macos_private_firmlink(out);
    }
    normalize_macos_private_firmlink(rest.to_vec())
}

#[cfg(target_os = "macos")]
fn normalize_macos_private_firmlink(mut parts: Vec<&std::ffi::OsStr>) -> Vec<&std::ffi::OsStr> {
    if parts.len() >= 2 && parts[0] == std::ffi::OsStr::new("/") {
        let seg = parts[1].as_encoded_bytes();
        if seg.eq_ignore_ascii_case(b"tmp")
            || seg.eq_ignore_ascii_case(b"var")
            || seg.eq_ignore_ascii_case(b"etc")
        {
            parts.insert(1, std::ffi::OsStr::new("private"));
        }
    }
    parts
}

#[cfg(windows)]
fn windows_prefix_denied_match(a: std::path::Prefix<'_>, b: std::path::Prefix<'_>) -> bool {
    use std::path::Prefix;
    match (a, b) {
        (
            Prefix::Disk(da) | Prefix::VerbatimDisk(da),
            Prefix::Disk(db) | Prefix::VerbatimDisk(db),
        ) => da.eq_ignore_ascii_case(&db),
        (
            Prefix::UNC(sa, sha) | Prefix::VerbatimUNC(sa, sha),
            Prefix::UNC(sb, shb) | Prefix::VerbatimUNC(sb, shb),
        ) => match (sa.to_str(), sha.to_str(), sb.to_str(), shb.to_str()) {
            (Some(sa), Some(sha), Some(sb), Some(shb)) => {
                (sa.eq_ignore_ascii_case(sb) || sa.to_lowercase() == sb.to_lowercase())
                    && (sha.eq_ignore_ascii_case(shb) || sha.to_lowercase() == shb.to_lowercase())
            }
            _ => true,
        },
        _ => {
            a == b
                || matches!(a, Prefix::Verbatim(_) | Prefix::DeviceNS(_))
                || matches!(b, Prefix::Verbatim(_) | Prefix::DeviceNS(_))
        }
    }
}

/// Be conservative about denies on macOS, including a future case or Unicode
/// alias of a deny path that does not exist when the scope is configured.
/// Fails closed (returns `true`) on non-UTF-8 or ambiguous paths.
pub fn denied_by(path: &Path, rule: &Path) -> bool {
    use std::path::Component;
    if path.as_os_str().is_empty()
        || rule.as_os_str().is_empty()
        || path.to_str().is_none()
        || rule.to_str().is_none()
        || !path.is_absolute()
        || !rule.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || rule.components().any(|c| c == Component::ParentDir)
    {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let actual = normalized_macos_components(path);
        let expected = normalized_macos_components(rule);
        if actual.len() < expected.len() {
            return false;
        }
        expected.iter().zip(actual.iter()).all(|(prefix, part)| {
            let a = part.as_bytes();
            let b = prefix.as_bytes();
            a.eq_ignore_ascii_case(b) || (!a.is_ascii() || !b.is_ascii()) && equal_folded(a, b)
        })
    }
    #[cfg(windows)]
    {
        let mut actual = path.components().filter(|c| *c != Component::CurDir);
        rule.components()
            .filter(|c| *c != Component::CurDir)
            .all(|prefix| {
                actual.next().is_some_and(|part| match (part, prefix) {
                    (Component::Prefix(pa), Component::Prefix(pb)) => {
                        windows_prefix_denied_match(pa.kind(), pb.kind())
                    }
                    (Component::Normal(pa), Component::Normal(pb)) => {
                        pa == pb
                            || match (pa.to_str(), pb.to_str()) {
                                (Some(a), Some(b)) => {
                                    a.eq_ignore_ascii_case(b)
                                        || ((!a.is_ascii() || !b.is_ascii())
                                            && a.to_lowercase() == b.to_lowercase())
                                }
                                _ => true,
                            }
                    }
                    _ => part == prefix,
                })
            })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut actual = path.components().filter(|c| *c != Component::CurDir);
        rule.components()
            .filter(|c| *c != Component::CurDir)
            .all(|prefix| actual.next() == Some(prefix))
    }
}

#[cfg(target_os = "macos")]
fn cf_equal_folded(a: &[u8], b: &[u8]) -> Option<bool> {
    if std::str::from_utf8(a).is_err() || std::str::from_utf8(b).is_err() {
        return None;
    }
    use std::{ffi::c_void, ptr::null};
    type Cf = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            alloc: Cf,
            bytes: *const u8,
            count: isize,
            encoding: u32,
            external: u8,
        ) -> Cf;
        fn CFStringCompare(left: Cf, right: Cf, flags: usize) -> isize;
        fn CFRelease(object: Cf);
    }
    let cf = |bytes: &[u8]| unsafe {
        CFStringCreateWithBytes(null(), bytes.as_ptr(), bytes.len() as isize, 0x0800_0100, 0)
    };
    let (ca, cb) = (cf(a), cf(b));
    let same =
        (!ca.is_null() && !cb.is_null()).then(|| unsafe { CFStringCompare(ca, cb, 1 | 16) } == 0); // case insensitive + nonliteral
    for pointer in [ca, cb] {
        if !pointer.is_null() {
            unsafe { CFRelease(pointer) };
        }
    }
    same
}

#[cfg(target_os = "macos")]
fn equal_folded(a: &[u8], b: &[u8]) -> bool {
    cf_equal_folded(a, b).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn bulk_enumeration_reuses_scratch_between_directories() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-bulk-scratch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(first.join("one.txt"), "one").unwrap();
        fs::write(second.join("two.txt"), "two").unwrap();
        let mut scratch = Vec::new();
        let entries = bulk_children(&first, &mut scratch).expect("APFS batch enumeration");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "one.txt");
        assert!(!entries[0].1.as_ref().unwrap().directory);
        let allocation = scratch.as_ptr();
        let entries = bulk_children(&second, &mut scratch).expect("APFS batch enumeration");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "two.txt");
        assert_eq!(scratch.as_ptr(), allocation);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dataless_win_attributes_detects_cloud_placeholders_cross_platform() {
        const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x0000_0020;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

        assert!(!dataless_win_attributes(0));
        assert!(!dataless_win_attributes(FILE_ATTRIBUTE_NORMAL));
        assert!(!dataless_win_attributes(FILE_ATTRIBUTE_ARCHIVE));
        assert!(!dataless_win_attributes(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(dataless_win_attributes(FILE_ATTRIBUTE_OFFLINE));
        assert!(dataless_win_attributes(FILE_ATTRIBUTE_RECALL_ON_OPEN));
        assert!(dataless_win_attributes(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        assert!(dataless_win_attributes(
            FILE_ATTRIBUTE_ARCHIVE
                | FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        assert!(!is_windows_reparse_point(FILE_ATTRIBUTE_ARCHIVE));
        assert!(is_windows_reparse_point(FILE_ATTRIBUTE_REPARSE_POINT));
    }

    #[test]
    fn cloud_filter_reparse_boundary_cross_platform() {
        const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x0000_0020;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const PLACEHOLDER_CLOUD_ATTRS: u32 = 0x0040_1620;
        const HYDRATED_CLOUD_ATTRS: u32 = 0x0018_0420;

        // Cloud Filter tags (IO_REPARSE_TAG_CLOUD*, IO_REPARSE_TAG_ONEDRIVE)
        assert!(is_cloud_filter_reparse_tag(0x9000_701A));
        assert!(is_cloud_filter_reparse_tag(0x9000_001A));
        assert!(is_cloud_filter_reparse_tag(0x8000_0021));

        // Symlinks, NTFS junctions, and unknown tags are NOT Cloud Filter tags.
        assert!(!is_cloud_filter_reparse_tag(0xA000_000C));
        assert!(!is_cloud_filter_reparse_tag(0xA000_0003));
        assert!(!is_cloud_filter_reparse_tag(0));
        assert!(!is_cloud_filter_reparse_tag(0x8000_001B));

        // Real Windows 11 OneDrive attribute sets: placeholder vs hydrated.
        assert!(is_windows_reparse_point(PLACEHOLDER_CLOUD_ATTRS));
        assert!(dataless_win_attributes(PLACEHOLDER_CLOUD_ATTRS));
        assert!(!is_disallowed_windows_reparse(
            PLACEHOLDER_CLOUD_ATTRS,
            0x9000_701A
        ));
        assert!(!is_disallowed_windows_reparse(
            PLACEHOLDER_CLOUD_ATTRS,
            0x9000_001A
        ));
        assert!(!is_disallowed_windows_reparse(
            PLACEHOLDER_CLOUD_ATTRS,
            0x8000_0021
        ));

        assert!(is_windows_reparse_point(HYDRATED_CLOUD_ATTRS));
        assert!(!dataless_win_attributes(HYDRATED_CLOUD_ATTRS));
        assert!(!is_disallowed_windows_reparse(
            HYDRATED_CLOUD_ATTRS,
            0x9000_701A
        ));
        assert!(!is_disallowed_windows_reparse(
            HYDRATED_CLOUD_ATTRS,
            0x9000_001A
        ));
        assert!(!is_disallowed_windows_reparse(
            HYDRATED_CLOUD_ATTRS,
            0x8000_0021
        ));

        // Symlinks, NTFS junctions, and unknown tags on reparse points are always disallowed.
        for attrs in [
            FILE_ATTRIBUTE_REPARSE_POINT,
            PLACEHOLDER_CLOUD_ATTRS,
            HYDRATED_CLOUD_ATTRS,
        ] {
            assert!(is_disallowed_windows_reparse(attrs, 0xA000_000C));
            assert!(is_disallowed_windows_reparse(attrs, 0xA000_0003));
            assert!(is_disallowed_windows_reparse(attrs, 0));
            assert!(is_disallowed_windows_reparse(attrs, 0x8000_001B));
        }

        // Non-reparse entries ignore any residual tag bits.
        assert!(!is_disallowed_windows_reparse(
            FILE_ATTRIBUTE_ARCHIVE,
            0xA000_000C
        ));
    }

    #[test]
    fn can_descend_windows_directory_allows_cloud_filter_and_blocks_junctions_and_symlinks() {
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_PINNED: u32 = 0x0008_0000;
        const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

        // Regular local directory always descends.
        assert!(can_descend_windows_directory(FILE_ATTRIBUTE_DIRECTORY, 0));

        // Hydrated OneDrive / cldflt.sys sync directories must descend cleanly.
        for attrs in [
            FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_PINNED,
            FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_UNPINNED,
        ] {
            for cloud_tag in [0x9000_001A, 0x9000_401A, 0x9000_701A, 0x8000_0021] {
                assert!(
                    can_descend_windows_directory(attrs, cloud_tag),
                    "hydrated cloud dir attrs={attrs:#x} tag={cloud_tag:#x} must descend"
                );
            }
            // Junctions, directory symlinks, and unknown reparse tags remain blocked.
            for blocked_tag in [0xA000_0003, 0xA000_000C, 0, 0x8000_001B] {
                assert!(
                    !can_descend_windows_directory(attrs, blocked_tag),
                    "non-cloud reparse dir attrs={attrs:#x} tag={blocked_tag:#x} must stay blocked"
                );
            }
        }

        // Dataless / offline cloud directory placeholders must never descend (zero materialization).
        for dataless_flag in [
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            assert!(!can_descend_windows_directory(
                FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT | dataless_flag,
                0x9000_701A
            ));
        }

        // Non-directory entries never descend even with a cloud-filter tag.
        assert!(!can_descend_windows_directory(
            FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_PINNED,
            0x9000_701A
        ));
    }

    #[cfg(windows)]
    #[test]
    fn inspect_directory_for_walk_allows_regular_dir_and_blocks_junction() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-win-inspect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let regular = root.join("regular");
        let target = root.join("target");
        fs::create_dir_all(&regular).unwrap();
        fs::create_dir_all(&target).unwrap();

        let junction = root.join("junction_dir");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().unwrap(),
                target.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J must succeed");

        assert!(inspect_windows_directory(&regular).unwrap().is_some());
        assert!(inspect_windows_directory(&junction).unwrap().is_none());

        let _ = fs::remove_dir(&junction);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_enumeration_spelling_and_identity() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-win-fs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sub = root.join("CamelDir");
        let empty = root.join("EmptyDir");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir(&empty).unwrap();
        let file = sub.join("NoteFile.txt");
        fs::write(&file, b"hello windows").unwrap();

        let mut scratch = Vec::new();
        let entries = bulk_children(&sub, &mut scratch).expect("FindFirstFileExW enumeration");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "NoteFile.txt");
        let info = entries[0].1.as_ref().expect("regular file FastInfo");
        assert!(!info.directory);
        assert!(!info.dataless);

        assert!(
            bulk_children(&empty, &mut scratch)
                .expect("empty dir enumeration")
                .is_empty()
        );

        let serial = volume_serial(&sub).expect("volume serial");
        assert_eq!(
            children_on_device(&sub, Some(serial)).unwrap(),
            vec![std::ffi::OsString::from("NoteFile.txt")]
        );
        assert!(children_on_device(&sub, Some(serial.wrapping_add(1))).is_err());

        let dir_id = directory_id(&sub).expect("directory FILE_ID_INFO");
        assert_ne!(dir_id.1, 0);
        assert!(directory_id(&file).is_none());

        let path_id = windows_file_identity(&file).unwrap();
        let opened = open_no_recall(&file).unwrap();
        let fd_id = windows_handle_identity(&opened).unwrap();
        assert_eq!(
            (path_id.volume_serial, path_id.file_id),
            (fd_id.volume_serial, fd_id.file_id)
        );
        drop(opened);

        // Verbatim input preserves its `\\?\` prefix while fixing case.
        let spelled_verbatim = filesystem_spelling(&sub);
        assert!(spelled_verbatim.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(
            filesystem_spelling(&root.join("cameldir").join("MissingTail.txt")),
            spelled_verbatim.join("MissingTail.txt")
        );

        // Non-verbatim input stays non-verbatim (no `\\?\`) while fixing case.
        let non_verbatim_sub = std::env::temp_dir()
            .join(format!("lumen-win-fs-{}", std::process::id()))
            .join("CamelDir");
        let canonical_sub = filesystem_spelling(&non_verbatim_sub);
        assert!(!canonical_sub.to_string_lossy().starts_with(r"\\?\"));
        let wrong_case = canonical_sub
            .parent()
            .unwrap()
            .join("cameldir")
            .join("MissingTail.txt");
        let spelled = filesystem_spelling(&wrong_case);
        assert_eq!(spelled, canonical_sub.join("MissingTail.txt"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn provider_narrows_to_cloud_roots_and_direct_home_folders() {
        for local in [
            "/Users/alice/Projects/dropbox/readme.md",
            "/Users/alice/Documents/OneDrive/plan.md",
            "/Users/alice/Documents/Google Drive/export.pdf",
            "/Users/alice/Desktop/Box Sync/notes.txt",
            "/private/tmp/OneDrive-Fixture/image.heic",
        ] {
            assert_eq!(classify(Path::new(local), false), "local", "{local}");
        }
        for cloud in [
            "/Users/alice/Library/CloudStorage/OneDrive-Personal/doc.md",
            "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/doc.md",
            "/Users/alice/OneDrive/doc.md",
            "/Users/alice/OneDrive - Contoso/doc.md",
            "/Users/alice/OneDrive-Work/doc.md",
            "/Users/alice/Dropbox/doc.md",
            "/Users/alice/Google Drive/doc.md",
            "/Users/alice/iCloud Drive/doc.md",
            "/Users/alice/iCloudDrive/doc.md",
            "/Users/alice/Box Sync/doc.md",
        ] {
            assert_eq!(
                classify(Path::new(cloud), false),
                "provider_metadata_only",
                "{cloud}"
            );
            assert_eq!(classify(Path::new(cloud), true), "placeholder", "{cloud}");
        }

        #[cfg(windows)]
        {
            for local in [
                r"C:\Users\alice\Projects\dropbox\readme.md",
                r"C:\Users\alice\Documents\OneDrive\plan.md",
                r"D:\Temp\OneDrive-Fixture\image.heic",
            ] {
                assert_eq!(classify(Path::new(local), false), "local", "{local}");
            }
            for cloud in [
                r"C:\Users\alice\OneDrive\doc.md",
                r"C:\Users\alice\OneDrive - Contoso\doc.md",
                r"C:\Users\alice\OneDrive-Work\doc.md",
                r"C:\Users\alice\Dropbox\doc.md",
                r"C:\Users\alice\Google Drive\doc.md",
                r"C:\Users\alice\iCloudDrive\doc.md",
                r"C:\Users\alice\Box Sync\doc.md",
            ] {
                assert_eq!(
                    classify(Path::new(cloud), false),
                    "provider_metadata_only",
                    "{cloud}"
                );
                assert_eq!(classify(Path::new(cloud), true), "placeholder", "{cloud}");
            }
        }
    }

    #[test]
    fn read_local_checked_reads_resident_cloud_and_ignores_ctime() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-read-cloud-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cloud_dir = root
            .join("Library")
            .join("CloudStorage")
            .join("OneDrive-Test");
        fs::create_dir_all(&cloud_dir).unwrap();
        let file = cloud_dir.join("resident.txt");
        fs::write(&file, b"resident cloud payload").unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        assert_eq!(availability(&file, &meta), "provider_metadata_only");
        let five_field = crate::index::stamp(&meta);
        assert_eq!(five_field.split(':').count(), 5);
        let legacy_seven_field = format!("{five_field}:999999:123456");
        assert_eq!(
            read_local_checked(&file, 1024, Some(&five_field)).unwrap(),
            b"resident cloud payload"
        );
        assert_eq!(
            read_local_checked(&file, 1024, Some(&legacy_seven_field)).unwrap(),
            b"resident cloud payload"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bulk_enumeration_emits_symlinks_instead_of_dropping_them() {
        use std::os::unix::fs::symlink;
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-bulk-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let target = root.join("real.txt");
        fs::write(&target, "real").unwrap();
        symlink(&target, root.join("link.txt")).unwrap();
        let mut scratch = Vec::new();
        let entries = bulk_children(&root, &mut scratch).expect("APFS batch enumeration");
        let link = entries
            .iter()
            .find(|(name, _)| name == "link.txt")
            .expect("bulk_children must emit VSYMLINK entries");
        assert!(link.1.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn physical_memory_bytes_reports_at_least_one_gib() {
        assert!(physical_memory_bytes() >= 1024 * 1024 * 1024);
    }

    #[test]
    fn stream_rest_duration_covers_all_thermal_and_battery_states() {
        use ThermalPressure::{Critical, Fair, Nominal, Serious};
        let ms = Duration::from_millis;
        let secs = Duration::from_secs;

        // Fast batches stay zero-wait below Serious so stub/unit tests never stall.
        for (thermal, battery) in [
            (Nominal, false),
            (Nominal, true),
            (Fair, false),
            (Fair, true),
        ] {
            assert_eq!(
                stream_rest_duration(ms(0), thermal, battery),
                Duration::ZERO
            );
            assert_eq!(
                stream_rest_duration(ms(49), thermal, battery),
                Duration::ZERO
            );
        }
        for (thermal, battery) in [
            (Serious, false),
            (Serious, true),
            (Critical, false),
            (Critical, true),
        ] {
            assert_eq!(stream_rest_duration(ms(10), thermal, battery), secs(1));
            assert_eq!(stream_rest_duration(secs(2), thermal, battery), secs(1));
        }

        // Nominal on AC: 2.0x clamped to [200ms, 5s] (~33% GPU duty cycle).
        assert_eq!(stream_rest_duration(ms(50), Nominal, false), ms(200));
        assert_eq!(stream_rest_duration(ms(1000), Nominal, false), secs(2));
        assert_eq!(stream_rest_duration(secs(5), Nominal, false), secs(5));

        // Fair on AC: 3.5x clamped to [300ms, 8s].
        assert_eq!(stream_rest_duration(ms(50), Fair, false), ms(300));
        assert_eq!(stream_rest_duration(ms(1000), Fair, false), ms(3500));
        assert_eq!(stream_rest_duration(secs(3), Fair, false), secs(8));

        // Nominal on battery: 4.0x clamped to [10s, 20s] so fast GPUs rest properly.
        assert_eq!(stream_rest_duration(ms(50), Nominal, true), secs(10));
        assert_eq!(stream_rest_duration(ms(250), Nominal, true), secs(10));
        assert_eq!(stream_rest_duration(secs(3), Nominal, true), secs(12));
        assert_eq!(stream_rest_duration(secs(10), Nominal, true), secs(20));

        // Fair on battery: 7.0x clamped to [15s, 30s].
        assert_eq!(stream_rest_duration(ms(50), Fair, true), secs(15));
        assert_eq!(stream_rest_duration(ms(1000), Fair, true), secs(15));
        assert_eq!(stream_rest_duration(secs(3), Fair, true), secs(21));
        assert_eq!(stream_rest_duration(secs(5), Fair, true), secs(30));
    }

    #[test]
    fn power_policy_for_covers_all_battery_low_power_and_thermal_states() {
        use PowerPolicy::{AcFull, BatteryConserve, LowPowerOrHot};
        use ThermalPressure::{Critical, Fair, Nominal, Serious};

        assert_eq!(power_policy_for(false, false, Nominal), AcFull);
        assert_eq!(power_policy_for(false, false, Fair), AcFull);
        assert_eq!(power_policy_for(true, false, Nominal), BatteryConserve);
        assert_eq!(power_policy_for(true, false, Fair), BatteryConserve);
        for on_battery in [false, true] {
            for thermal in [Nominal, Fair, Serious, Critical] {
                assert_eq!(power_policy_for(on_battery, true, thermal), LowPowerOrHot);
            }
            assert_eq!(power_policy_for(on_battery, false, Serious), LowPowerOrHot);
            assert_eq!(power_policy_for(on_battery, false, Critical), LowPowerOrHot);
        }
        let _live: PowerPolicy = power_policy();
    }

    #[test]
    fn pace_stream_batch_with_wakes_immediately_on_stop_and_recovers_from_serious() {
        use ThermalPressure::{Critical, Fair, Nominal, Serious};
        use std::cell::Cell;
        let ms = Duration::from_millis;
        let secs = Duration::from_secs;

        // Pre-set stop exits before sampling or sleeping.
        let preset_stop = AtomicBool::new(true);
        let sampled = Cell::new(0usize);
        let mut sleeps = Vec::new();
        pace_stream_batch_with(
            secs(1),
            &preset_stop,
            || {
                sampled.set(sampled.get() + 1);
                (Nominal, false)
            },
            |d| sleeps.push(d),
        );
        assert_eq!(sampled.get(), 0);
        assert!(sleeps.is_empty());

        // Immediate wakeup on stop during normal rest (2s -> stops after 3x50ms = 150ms).
        let stop = AtomicBool::new(false);
        let mut normal_sleeps = Vec::new();
        pace_stream_batch_with(
            secs(1),
            &stop,
            || (Nominal, false),
            |d| {
                normal_sleeps.push(d);
                if normal_sleeps.len() == 3 {
                    stop.store(true, Ordering::Release);
                }
            },
        );
        assert_eq!(normal_sleeps, vec![ms(50), ms(50), ms(50)]);

        // Immediate wakeup on stop during Serious thermal wait.
        let hot_stop = AtomicBool::new(false);
        let mut hot_sleeps = Vec::new();
        pace_stream_batch_with(
            ms(200),
            &hot_stop,
            || (Serious, false),
            |d| {
                hot_sleeps.push(d);
                if hot_sleeps.len() == 4 {
                    hot_stop.store(true, Ordering::Release);
                }
            },
        );
        assert_eq!(hot_sleeps, vec![ms(50); 4]);

        // Serious -> Nominal recovery cools in 1s chunks then breaks once below Serious (>=500ms).
        let stop = AtomicBool::new(false);
        let calls = Cell::new(0usize);
        let mut recovery_total = Duration::ZERO;
        pace_stream_batch_with(
            ms(200),
            &stop,
            || {
                let n = calls.get();
                calls.set(n + 1);
                if n < 2 {
                    (Serious, false)
                } else {
                    (Nominal, false)
                }
            },
            |d| {
                assert!(d <= ms(50));
                recovery_total += d;
            },
        );
        assert_eq!(calls.get(), 3);
        assert_eq!(recovery_total, secs(2));

        // Serious -> Fair on battery honors full Fair+battery rest target rather than under-resting.
        let calls = Cell::new(0usize);
        let mut fair_recovery = Duration::ZERO;
        pace_stream_batch_with(
            secs(1),
            &stop,
            || {
                let n = calls.get();
                calls.set(n + 1);
                if n == 0 {
                    (Critical, true)
                } else {
                    (Fair, true)
                }
            },
            |d| {
                assert!(d <= ms(50));
                fair_recovery += d;
            },
        );
        assert_eq!(calls.get(), 2);
        assert_eq!(fair_recovery, secs(15));

        // Stuck Serious yields cleanly at the 30s cap.
        let mut cap_total = Duration::ZERO;
        pace_stream_batch_with(
            ms(200),
            &stop,
            || (Serious, false),
            |d| {
                assert!(d <= ms(50));
                cap_total += d;
            },
        );
        assert_eq!(cap_total, secs(30));
    }

    #[test]
    fn thermal_pressure_and_battery_power_live_smoke() {
        let pressure = thermal_pressure();
        assert!(pressure <= ThermalPressure::Critical);
        let _on_battery: bool = on_battery_power();
        // Fast (<50ms) stub batches must never stall even if the host is thermally hot.
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        pace_stream_batch(Duration::from_millis(10), &stop);
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn open_local_checked_enforces_symlink_cap_stamp_seek_and_verify() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-open-checked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let file_path = root.join("sample.bin");
        fs::write(&file_path, b"0123456789abcdef").unwrap();
        let meta = fs::symlink_metadata(&file_path).unwrap();
        let live_stamp = crate::index::stamp(&meta);

        // Symlink leaf and symlink ancestor must be rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link_file = root.join("link.bin");
            symlink(&file_path, &link_file).unwrap();
            assert!(open_local_checked(&link_file, 64, None).is_err());

            let subdir = root.join("real_dir");
            fs::create_dir_all(&subdir).unwrap();
            let nested = subdir.join("inside.bin");
            fs::write(&nested, b"hello").unwrap();
            let link_dir = root.join("link_dir");
            symlink(&subdir, &link_dir).unwrap();
            let through_link = link_dir.join("inside.bin");
            assert!(open_local_checked(&through_link, 64, None).is_err());
            assert!(!crate::index::can_open_document(
                &through_link,
                &fs::metadata(&nested).unwrap()
            ));
        }

        // Size cap rejection.
        assert!(open_local_checked(&file_path, 8, None).is_err());

        // Stamp mismatch rejection.
        assert!(open_local_checked(&file_path, 64, Some("0:0:16:0:0")).is_err());

        // Seek + read + verify_unchanged on valid resident file.
        assert_eq!(read_local(&file_path, 64).unwrap(), b"0123456789abcdef");
        let mut checked = open_local_checked(&file_path, 64, Some(&live_stamp)).unwrap();
        assert_eq!(checked.seek(SeekFrom::Start(10)).unwrap(), 10);
        let mut tail = [0u8; 6];
        checked.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"abcdef");
        checked.verify_unchanged().unwrap();

        // In-place mutation invalidates verify_unchanged().
        fs::write(&file_path, b"mutated payload with different size").unwrap();
        assert!(checked.verify_unchanged().is_err());

        drop(checked);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn decode_codepage_handles_cjk_and_western_codepages() {
        // Empty input always succeeds.
        assert_eq!(decode_codepage(936, b"").as_deref(), Some(""));
        // Windows-1252: Euro sign + smart quotes + accented Latin.
        assert_eq!(
            decode_codepage(1252, &[0x80, b' ', 0x93, b'c', b'a', b'f', 0xE9, 0x94]).as_deref(),
            Some("€ “café”")
        );
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            // GBK (936): "中文测试"
            assert_eq!(
                decode_codepage(936, &[0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4]).as_deref(),
                Some("中文测试")
            );
            // Big5 (950): "繁體中文"
            assert_eq!(
                decode_codepage(950, &[0xC1, 0x63, 0xC5, 0xE9, 0xA4, 0xA4, 0xA4, 0xE5]).as_deref(),
                Some("繁體中文")
            );
            // Shift-JIS (932): "日本語"
            assert_eq!(
                decode_codepage(932, &[0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA]).as_deref(),
                Some("日本語")
            );
        }
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                decode_codepage(949, &[0xC7, 0xD1, 0xB1, 0xDB]).as_deref(),
                Some("한글")
            );
            assert_eq!(decode_codepage(936, &[0xD6]), None);
        }
        // Unknown Windows codepage returns None.
        assert_eq!(decode_codepage(999_999, b"abc"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_materialization_and_checked_local_file_are_not_send_or_sync() {
        struct Probe<T: ?Sized>(PhantomData<T>);
        impl<T: Send + ?Sized> Probe<T> {
            const IS_SEND: bool = true;
        }
        impl<T: Sync + ?Sized> Probe<T> {
            const IS_SYNC: bool = true;
        }
        trait FallbackSend {
            const IS_SEND: bool = false;
        }
        impl<T: ?Sized> FallbackSend for Probe<T> {}
        trait FallbackSync {
            const IS_SYNC: bool = false;
        }
        impl<T: ?Sized> FallbackSync for Probe<T> {}

        const _: () = {
            assert!(Probe::<u32>::IS_SEND);
            assert!(Probe::<u32>::IS_SYNC);
            assert!(!Probe::<NoMaterialization>::IS_SEND);
            assert!(!Probe::<NoMaterialization>::IS_SYNC);
            assert!(!Probe::<CheckedLocalFile>::IS_SEND);
            assert!(!Probe::<CheckedLocalFile>::IS_SYNC);
        };

        let _ = Probe::<u32>(PhantomData).0;
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_materialization_non_lifo_nested_drop_restores_policy_only_on_outermost() {
        let before = unsafe { getiopolicy_np(3, 1) };
        assert!(before >= 0);

        let a = NoMaterialization::enter().unwrap();
        assert_eq!(unsafe { getiopolicy_np(3, 1) }, 1);

        let b = NoMaterialization::enter().unwrap();
        assert_eq!(unsafe { getiopolicy_np(3, 1) }, 1);

        drop(a);
        assert_eq!(unsafe { getiopolicy_np(3, 1) }, 1);

        drop(b);
        assert_eq!(unsafe { getiopolicy_np(3, 1) }, before);
    }

    #[test]
    fn reentrant_policy_tracker_exhaustive_interleavings_and_error_paths() {
        #[derive(Clone, Copy)]
        enum EnterError {
            GetFails,
            SetFails,
        }

        #[allow(clippy::too_many_arguments)]
        fn explore(
            tracker: &ReentrantPolicyTracker,
            os_policy: &Cell<i32>,
            initial_policy: i32,
            n: usize,
            entered_mask: u8,
            exited_mask: u8,
            active: usize,
            tracked_old: i32,
            branch_restore_errors: bool,
            had_restore_error: bool,
            leaves: &mut usize,
        ) {
            let full_mask = (1u8 << n) - 1;
            if entered_mask == full_mask && exited_mask == full_mask {
                assert_eq!(active, 0);
                assert_eq!(tracker.state.get(), None);
                if !had_restore_error {
                    assert_eq!(os_policy.get(), initial_policy);
                }
                *leaves += 1;
                return;
            }

            for i in 0..n {
                let bit = 1u8 << i;
                if entered_mask & bit == 0 {
                    // Exercise enter error paths on every 0 -> 1 transition without altering state.
                    if active == 0 {
                        for err_mode in [EnterError::GetFails, EnterError::SetFails] {
                            let saved_state = tracker.state.get();
                            let saved_policy = os_policy.get();
                            let get_calls = Cell::new(0usize);
                            let set_calls = Cell::new(0usize);
                            let res = tracker.enter(
                                || {
                                    get_calls.set(get_calls.get() + 1);
                                    match err_mode {
                                        EnterError::GetFails => -1,
                                        EnterError::SetFails => os_policy.get(),
                                    }
                                },
                                |policy| {
                                    set_calls.set(set_calls.get() + 1);
                                    assert_eq!(policy, 1);
                                    match err_mode {
                                        EnterError::SetFails => -1,
                                        EnterError::GetFails => unreachable!(),
                                    }
                                },
                            );
                            assert!(res.is_err());
                            assert_eq!(get_calls.get(), 1);
                            assert_eq!(
                                set_calls.get(),
                                usize::from(matches!(err_mode, EnterError::SetFails))
                            );
                            assert_eq!(tracker.state.get(), saved_state);
                            assert_eq!(os_policy.get(), saved_policy);
                        }
                    }

                    let saved_state = tracker.state.get();
                    let saved_policy = os_policy.get();
                    let expected_old = if active == 0 {
                        saved_policy
                    } else {
                        tracked_old
                    };
                    let get_calls = Cell::new(0usize);
                    let set_calls = Cell::new(0usize);
                    tracker
                        .enter(
                            || {
                                get_calls.set(get_calls.get() + 1);
                                os_policy.get()
                            },
                            |policy| {
                                set_calls.set(set_calls.get() + 1);
                                assert_eq!(policy, 1);
                                os_policy.set(policy);
                                0
                            },
                        )
                        .unwrap();
                    if active == 0 {
                        assert_eq!(get_calls.get(), 1);
                        assert_eq!(set_calls.get(), 1);
                    } else {
                        assert_eq!(get_calls.get(), 0);
                        assert_eq!(set_calls.get(), 0);
                    }
                    assert_eq!(os_policy.get(), 1);
                    assert_eq!(tracker.state.get(), Some((active + 1, expected_old)));

                    explore(
                        tracker,
                        os_policy,
                        initial_policy,
                        n,
                        entered_mask | bit,
                        exited_mask,
                        active + 1,
                        expected_old,
                        branch_restore_errors,
                        had_restore_error,
                        leaves,
                    );

                    tracker.state.set(saved_state);
                    os_policy.set(saved_policy);
                } else if exited_mask & bit == 0 {
                    let saved_state = tracker.state.get();
                    let saved_policy = os_policy.get();
                    let set_calls = Cell::new(0usize);
                    tracker.exit(|policy| {
                        set_calls.set(set_calls.get() + 1);
                        assert_eq!(policy, tracked_old);
                        os_policy.set(policy);
                        0
                    });
                    if active == 1 {
                        assert_eq!(set_calls.get(), 1);
                        assert_eq!(os_policy.get(), tracked_old);
                        assert_eq!(tracker.state.get(), None);
                    } else {
                        assert_eq!(set_calls.get(), 0);
                        assert_eq!(os_policy.get(), 1);
                        assert_eq!(tracker.state.get(), Some((active - 1, tracked_old)));
                    }

                    explore(
                        tracker,
                        os_policy,
                        initial_policy,
                        n,
                        entered_mask,
                        exited_mask | bit,
                        active - 1,
                        tracked_old,
                        branch_restore_errors,
                        had_restore_error,
                        leaves,
                    );

                    tracker.state.set(saved_state);
                    os_policy.set(saved_policy);

                    // Also explore failure on outermost exit (set_policy(old) != 0):
                    // tracker state must still reset to None so future enters are unblocked.
                    if branch_restore_errors && active == 1 {
                        let set_calls = Cell::new(0usize);
                        tracker.exit(|policy| {
                            set_calls.set(set_calls.get() + 1);
                            assert_eq!(policy, tracked_old);
                            -1
                        });
                        assert_eq!(set_calls.get(), 1);
                        assert_eq!(tracker.state.get(), None);
                        assert_eq!(os_policy.get(), 1);

                        explore(
                            tracker,
                            os_policy,
                            initial_policy,
                            n,
                            entered_mask,
                            exited_mask | bit,
                            0,
                            tracked_old,
                            branch_restore_errors,
                            true,
                            leaves,
                        );

                        tracker.state.set(saved_state);
                        os_policy.set(saved_policy);
                    }
                }
            }
        }

        // Exact interleaving counts (2n)! / 2^n for n = 1..=4 guards across initial policies.
        let expected_pure_leaves = [1usize, 6, 90, 2520];
        for initial_policy in [0, 1, 2] {
            for n in 1..=4 {
                let tracker = ReentrantPolicyTracker::new();
                let os_policy = Cell::new(initial_policy);
                let mut leaves = 0usize;
                explore(
                    &tracker,
                    &os_policy,
                    initial_policy,
                    n,
                    0,
                    0,
                    0,
                    initial_policy,
                    false,
                    false,
                    &mut leaves,
                );
                assert_eq!(leaves, expected_pure_leaves[n - 1]);
            }
        }

        // Full interleavings including restore-failure error branches for n = 1..=4 guards.
        for n in 1..=4 {
            let tracker = ReentrantPolicyTracker::new();
            let os_policy = Cell::new(0);
            let mut leaves = 0usize;
            explore(
                &tracker,
                &os_policy,
                0,
                n,
                0,
                0,
                0,
                0,
                true,
                false,
                &mut leaves,
            );
            assert!(leaves > expected_pure_leaves[n - 1]);
        }

        // Verify depth overflow check via checked_add(1).
        let overflow = ReentrantPolicyTracker::new();
        overflow.state.set(Some((usize::MAX, 0)));
        assert!(
            overflow
                .enter(|| unreachable!(), |_| unreachable!())
                .is_err()
        );
        assert_eq!(overflow.state.get(), Some((usize::MAX, 0)));
    }

    #[test]
    fn decode_codepage_preserves_embedded_nuls() {
        for codepage in [1252, 65001] {
            assert_eq!(
                decode_codepage(codepage, b"abc\0def").as_deref(),
                Some("abc\0def"),
                "codepage {codepage} truncated embedded NUL"
            );
            assert_eq!(
                decode_codepage(codepage, b"\0\0").as_deref(),
                Some("\0\0"),
                "codepage {codepage} truncated all-NUL input"
            );
            assert_eq!(
                decode_codepage(codepage, b"\0").as_deref(),
                Some("\0"),
                "codepage {codepage} truncated single-NUL input"
            );
        }
        assert_eq!(
            decode_codepage(1252, &[0x80, 0x00, b'a', 0xE9, 0x00, b'b']).as_deref(),
            Some("€\0aé\0b")
        );
        assert_eq!(
            decode_codepage(65001, "中文\0abc".as_bytes()).as_deref(),
            Some("中文\0abc")
        );

        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            for codepage in [936, 950, 932] {
                assert_eq!(
                    decode_codepage(codepage, b"abc\0def").as_deref(),
                    Some("abc\0def"),
                    "codepage {codepage} truncated embedded NUL"
                );
                assert_eq!(
                    decode_codepage(codepage, b"\0\0").as_deref(),
                    Some("\0\0"),
                    "codepage {codepage} truncated all-NUL input"
                );
            }
            // Mixed CJK + \0 + ASCII across GBK (936), Big5 (950), Shift-JIS (932).
            assert_eq!(
                decode_codepage(
                    936,
                    &[
                        0xD6, 0xD0, 0xCE, 0xC4, 0x00, b'A', b'B', 0xB2, 0xE2, 0xCA, 0xD4
                    ]
                )
                .as_deref(),
                Some("中文\0AB测试")
            );
            assert_eq!(
                decode_codepage(
                    950,
                    &[
                        0xC1, 0x63, 0xC5, 0xE9, 0x00, b'x', b'y', 0xA4, 0xA4, 0xA4, 0xE5
                    ]
                )
                .as_deref(),
                Some("繁體\0xy中文")
            );
            assert_eq!(
                decode_codepage(932, &[0x93, 0xFA, 0x96, 0x7B, 0x00, b'z', 0x8C, 0xEA]).as_deref(),
                Some("日本\0z語")
            );
        }
    }

    #[test]
    fn direct_home_provider_handles_case_unicode_and_custom_mounts() {
        #[cfg(target_os = "macos")]
        {
            let custom = Path::new("/Volumes/Homes/\u{00c5}lice");
            assert!(direct_home_provider_with(
                Path::new("/volumes/homes/A\u{030a}lice/OneDrive/doc.md"),
                Some(custom)
            ));
            assert!(!direct_home_provider_with(
                Path::new("/volumes/homes/A\u{030a}lice/Projects/OneDrive/doc.md"),
                Some(custom)
            ));
            let users_alice = Path::new("/Users/Alice");
            assert!(direct_home_provider_with(
                Path::new("/users/alice/Dropbox/doc.md"),
                Some(users_alice)
            ));
            assert!(direct_home_provider_with(
                Path::new("/system/volumes/data/users/alice/OneDrive - Contoso/doc.md"),
                Some(users_alice)
            ));
        }

        #[cfg(windows)]
        {
            let custom = Path::new(r"D:\Homes\Alice");
            assert!(direct_home_provider_with(
                Path::new(r"d:\homes\alice\OneDrive\doc.md"),
                Some(custom)
            ));
            assert!(direct_home_provider_with(
                Path::new(r"\\?\D:\Homes\Alice\OneDrive\doc.md"),
                Some(custom)
            ));
            assert_eq!(
                strip_prefix_folded(
                    Path::new(r"\\?\D:\Homes\Alice\AppData\Roaming"),
                    Path::new(r"D:\Homes\Alice")
                ),
                Some(Path::new(r"AppData\Roaming"))
            );
            assert_eq!(
                strip_prefix_folded(
                    Path::new(r"\\?\UNC\server\Share\dir"),
                    Path::new(r"\\SERVER\share")
                ),
                Some(Path::new("dir"))
            );
            assert!(!direct_home_provider_with(
                Path::new(r"d:\homes\alice\Projects\OneDrive\doc.md"),
                Some(custom)
            ));
        }
    }

    #[test]
    fn denied_by_fails_closed_on_aliases_ambiguous_and_non_utf8_paths() {
        // Empty, relative, and '..' paths must fail closed across all platforms.
        assert!(denied_by(Path::new(""), Path::new("/Users/alice/secret")));
        assert!(denied_by(Path::new("/Users/alice/docs"), Path::new("")));
        assert!(denied_by(
            Path::new("relative/file"),
            Path::new("/Users/alice/secret")
        ));
        assert!(denied_by(
            Path::new("/Users/alice/docs"),
            Path::new("relative/secret")
        ));
        assert!(denied_by(
            Path::new("/Users/alice/docs/../allowed/file"),
            Path::new("/Users/alice/secret")
        ));

        #[cfg(unix)]
        {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            let invalid = Path::new(OsStr::from_bytes(b"/Users/alice/bad\xff/file"));
            assert!(denied_by(invalid, Path::new("/Users/alice/secret")));
            assert!(denied_by(Path::new("/Users/alice/allowed/file"), invalid));
        }

        #[cfg(target_os = "macos")]
        {
            assert!(!equal_folded(b"alpha", b"beta"));
            assert!(equal_folded(
                "caf\u{00e9}".as_bytes(),
                "cafe\u{0301}".as_bytes()
            ));
            assert!(equal_folded(b"bad\xff", b"secret"));

            let rule = Path::new("/Users/alice/Caf\u{00e9}");
            assert!(denied_by(
                Path::new("/users/alice/cafe\u{0301}/notes.md"),
                rule
            ));
            assert!(denied_by(
                Path::new("/system/volumes/data/users/alice/cafe\u{0301}/notes.md"),
                rule
            ));
            assert!(denied_by(
                Path::new("/tmp/secret/key.txt"),
                Path::new("/private/tmp/secret")
            ));
            assert!(denied_by(
                Path::new("/private/var/secret/key.txt"),
                Path::new("/var/secret")
            ));
            assert!(!denied_by(Path::new("/Users/alice/docs/notes.md"), rule));
        }

        #[cfg(windows)]
        {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt};
            let wide_bad = OsString::from_wide(&[
                u16::from(b'C'),
                u16::from(b':'),
                u16::from(b'\\'),
                0xD800,
                u16::from(b'\\'),
                u16::from(b'a'),
            ]);
            assert!(denied_by(
                Path::new(&wide_bad),
                Path::new(r"C:\Users\alice\secret")
            ));
            assert!(denied_by(
                Path::new(r"\\?\C:\Users\alice\SECRET\key.txt"),
                Path::new(r"C:\Users\alice\secret")
            ));
            assert!(denied_by(
                Path::new(r"C:\Users\alice\docs\..\allowed.txt"),
                Path::new(r"C:\Users\alice\secret")
            ));
            assert!(!denied_by(
                Path::new(r"D:\docs\note.md"),
                Path::new(r"C:\Users\alice\secret")
            ));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_verify_unchanged_detects_replacement_and_size_mtime_changes() {
        let root = std::env::temp_dir().join(format!("lumen-win-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("sample.bin");
        fs::write(&path, b"0123456789abcdef").unwrap();

        let checked = open_local_checked(&path, 64, None).unwrap();
        checked.verify_unchanged().unwrap();

        // Replacing the underlying file while handle stays open must fail verify_unchanged.
        let replacement = root.join("replacement.bin");
        fs::write(&replacement, b"replaced payload with different size").unwrap();
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(checked.verify_unchanged().is_err());

        drop(checked);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pinyin_fast_and_batched_match_reference_cfstring_across_600_cases() {
        fn reference_pinyin(name: &str) -> (String, String) {
            use std::ffi::c_void;
            type Cf = *const c_void;
            type CfMut = *mut c_void;
            #[link(name = "CoreFoundation", kind = "framework")]
            unsafe extern "C" {
                fn CFStringCreateWithBytes(
                    allocator: Cf,
                    bytes: *const u8,
                    n: isize,
                    encoding: u32,
                    is_external: u8,
                ) -> Cf;
                fn CFStringCreateMutableCopy(allocator: Cf, capacity: isize, text: Cf) -> CfMut;
                fn CFStringTransform(
                    text: CfMut,
                    range: *mut c_void,
                    transform: Cf,
                    reverse: u8,
                ) -> u8;
                fn CFStringGetCString(text: Cf, buffer: *mut u8, size: isize, encoding: u32) -> u8;
                fn CFRelease(object: Cf);
                static kCFStringTransformMandarinLatin: Cf;
                static kCFStringTransformStripDiacritics: Cf;
            }
            if !name
                .chars()
                .any(|c| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{2ffff}'))
            {
                return Default::default();
            }
            let name = crate::pinyin::contextual_input(name);
            let null = std::ptr::null();
            let raw = unsafe {
                CFStringCreateWithBytes(null, name.as_ptr(), name.len() as isize, 0x0800_0100, 0)
            };
            if raw.is_null() {
                return Default::default();
            }
            let mutable = unsafe { CFStringCreateMutableCopy(null, 0, raw) };
            unsafe { CFRelease(raw) };
            if mutable.is_null() {
                return Default::default();
            }
            let mut data = vec![0u8; name.len() * 8 + 16];
            let ok = unsafe {
                let range = std::ptr::null_mut();
                let ok = CFStringTransform(mutable, range, kCFStringTransformMandarinLatin, 0) != 0
                    && CFStringTransform(mutable, range, kCFStringTransformStripDiacritics, 0) != 0
                    && CFStringGetCString(
                        mutable,
                        data.as_mut_ptr(),
                        data.len() as isize,
                        0x0800_0100,
                    ) != 0;
                CFRelease(mutable);
                ok
            };
            if !ok {
                return Default::default();
            }
            let latin = String::from_utf8_lossy(
                &data[..data.iter().position(|&b| b == 0).unwrap_or(data.len())],
            );
            let words: Vec<_> = latin
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            let full = words.join("").to_ascii_lowercase();
            let initials = words
                .iter()
                .filter_map(|w| w.chars().next())
                .collect::<String>()
                .to_ascii_lowercase();
            (full, initials)
        }

        let mut cases: Vec<String> = [
            "",
            "alpha",
            "Équipe.txt",
            "成都",
            "成都1",
            "成都卫生Health.PDF",
            "长沙银行纪要.md",
            "重庆火锅",
            "西安",
            "西'安",
            "中a",
            "a中",
            "中1",
            "1中",
            "第1章",
            "第10章",
            "v2版本",
            "a1中",
            "中1a",
            "中-a",
            "中_a",
            "中.a",
            "a.中",
            "中(a)",
            "(a)中",
            "中[a]",
            "{a}中",
            "中\u{20000}",
            "\u{20000}中",
            "中\u{3402}",
            "\u{3402}",
            "\u{3402}a",
            "a\u{3402}",
            "Équipe松林",
            "松林Équipe",
            "松林ü",
            "中。",
            "。中",
            "中、文",
            "〇",
            "中〇",
            "中\0文",
            "成都\0卫生",
            "中\x1f文",
            "中\n文",
            "中\t文",
            "代谢研究-0000000-alpha report.txt",
            "心脏影像-0000002-alpha report.txt",
            "便宜",
            "朝阳",
            "银行",
            "音乐",
            "长安",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let tokens = [
            "中",
            "国",
            "成",
            "都",
            "长",
            "沙",
            "银",
            "行",
            "音",
            "乐",
            "西",
            "安",
            "第",
            "章",
            "代",
            "谢",
            "研",
            "究",
            "\u{3400}",
            "\u{3402}",
            "\u{9fff}",
            "\u{20000}",
            "〇",
            "々",
            "a",
            "Z",
            "m",
            "0",
            "1",
            "9",
            "-",
            "_",
            ".",
            "'",
            " ",
            "/",
            "(",
            ")",
            "[",
            "]",
            ":",
            ",",
            "!",
            "?",
            "é",
            "É",
            "ü",
            "ñ",
            "。",
            "、",
            "（",
            "）",
            "\x1f",
            "\n",
            "\t",
            "α",
            "あ",
            "한",
        ];
        let mut seed: u64 = 0x5eed_cafe_beef_1234;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..640 {
            let count = (next() % 12) + 1;
            let mut s = String::new();
            for _ in 0..count {
                s.push_str(tokens[(next() as usize) % tokens.len()]);
            }
            if (next() % 23) == 0 {
                s.push('\0');
                s.push('尾');
            }
            cases.push(s);
        }
        assert!(cases.len() >= 650);

        let expected: Vec<(String, String)> = cases.iter().map(|s| reference_pinyin(s)).collect();
        // Verify both cold-segment population and warm-cache single calls.
        for (s, exp) in cases.iter().zip(&expected) {
            assert_eq!(&pinyin(s), exp, "single cold/warm mismatch for {s:?}");
        }
        for (s, exp) in cases.iter().zip(&expected) {
            assert_eq!(&pinyin(s), exp, "single cached mismatch for {s:?}");
        }
        // Verify delimited batch execution across chunk boundaries.
        for chunk in cases.chunks(47) {
            let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let got = pinyin_batch(&refs);
            for (i, pair) in got.iter().enumerate() {
                let idx = (chunk.as_ptr() as usize - cases.as_ptr() as usize)
                    / std::mem::size_of::<String>()
                    + i;
                assert_eq!(pair, &expected[idx], "batch mismatch for {:?}", refs[i]);
            }
        }
        // Verify multithreaded CoreFoundation + thread-local cache parity.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let refs: Vec<&str> = cases.iter().map(String::as_str).collect();
                    assert_eq!(pinyin_batch(&refs), expected);
                    for (s, exp) in cases.iter().zip(&expected).take(120) {
                        assert_eq!(&pinyin(s), exp);
                    }
                });
            }
        });
    }
}
