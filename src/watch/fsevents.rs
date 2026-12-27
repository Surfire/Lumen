use super::macos::Sink;
use anyhow::{Result, bail};
use std::{
    ffi::{CStr, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
};

type Cf = *const c_void;
type NativeStream = *mut c_void;
type DispatchQueue = *mut c_void;
type Callback =
    unsafe extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> Cf>,
}

#[repr(C)]
struct ArrayCallbacks {
    version: isize,
    retain: Option<unsafe extern "C" fn(Cf, Cf) -> Cf>,
    release: Option<unsafe extern "C" fn(Cf, Cf)>,
    copy_description: Option<unsafe extern "C" fn(Cf) -> Cf>,
    equal: Option<unsafe extern "C" fn(Cf, Cf) -> u8>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: ArrayCallbacks;
    fn CFStringCreateWithFileSystemRepresentation(allocator: Cf, text: *const c_char) -> Cf;
    fn CFArrayCreate(
        allocator: Cf,
        values: *const Cf,
        count: isize,
        callbacks: *const ArrayCallbacks,
    ) -> Cf;
    fn CFRelease(object: Cf);
    fn CFUUIDCreateString(allocator: Cf, uuid: Cf) -> Cf;
    fn CFStringGetCString(value: Cf, output: *mut u8, size: isize, encoding: u32) -> u8;
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: Cf,
        callback: Callback,
        context: *mut Context,
        paths: Cf,
        since_when: u64,
        latency: f64,
        flags: u32,
    ) -> NativeStream;
    fn FSEventStreamCreateRelativeToDevice(
        allocator: Cf,
        callback: Callback,
        context: *mut Context,
        device: libc::dev_t,
        paths: Cf,
        since_when: u64,
        latency: f64,
        flags: u32,
    ) -> NativeStream;
    fn FSEventStreamSetExclusionPaths(stream: NativeStream, paths_to_exclude: Cf) -> u8;
    fn FSEventsCopyUUIDForDevice(device: libc::dev_t) -> Cf;
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventStreamSetDispatchQueue(stream: NativeStream, queue: DispatchQueue);
    fn FSEventStreamStart(stream: NativeStream) -> u8;
    fn FSEventStreamStop(stream: NativeStream);
    fn FSEventStreamInvalidate(stream: NativeStream);
    fn FSEventStreamRelease(stream: NativeStream);
}

unsafe extern "C" {
    fn dispatch_queue_attr_make_with_qos_class(
        attr: DispatchQueue,
        qos_class: u32,
        relative_priority: i32,
    ) -> DispatchQueue;
    fn dispatch_queue_create(label: *const c_char, attr: DispatchQueue) -> DispatchQueue;
    fn dispatch_release(queue: DispatchQueue);
}

const SINCE_NOW: u64 = u64::MAX;
const WATCH_ROOT: u32 = 0x04;
const FILE_EVENTS: u32 = 0x10;
const FULL_HISTORY: u32 = 0x80;
const QOS_CLASS_UTILITY: u32 = 0x11;
const FSEVENTS_LATENCY_SECS: f64 = 0.6;
/// Hard macOS CoreServices kernel limit for `FSEventStreamSetExclusionPaths`
/// (`FSEvents.h`: maximum 8 directories; passing >8 returns `False`).
pub(super) const MAX_FSEVENTS_EXCLUSIONS: usize = 8;

const CURATED_IM_CONTAINERS: &[&str] = &[
    "com.tencent.xinWeChat",
    "com.tencent.WeWorkMac",
    "com.tencent.qq",
    "com.alibaba.DingTalkMac",
    "com.bytedance.feishu",
    "com.larksuite.larkApp",
];

const MUST_SCAN_SUBDIRS: u32 = 0x0001;
const LOST_EVENTS: u32 = 0x0002 | 0x0004 | 0x0008; // user dropped, kernel dropped, IDs wrapped
const HISTORY_DONE: u32 = 0x0010;
const ROOT_CHANGED: u32 = 0x0020;
const VOLUME_CHANGED: u32 = 0x0040 | 0x0080; // mount, unmount
const TREE_CHANGED: u32 = 0x0100 | 0x0200 | 0x0400 | 0x0800 | 0x4000 | 0x8000; // create, remove, inode metadata, rename, owner, xattrs
const IS_DIRECTORY: u32 = 0x0002_0000;

struct CfObject(Cf);
impl Drop for CfObject {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(super) fn uuid(device: libc::dev_t) -> Option<String> {
    let uuid = unsafe { FSEventsCopyUUIDForDevice(device) };
    if uuid.is_null() {
        return None;
    }
    let uuid = CfObject(uuid);
    let string = unsafe { CFUUIDCreateString(null(), uuid.0) };
    if string.is_null() {
        return None;
    }
    let string = CfObject(string);
    let mut output = [0; 37];
    let ok = unsafe { CFStringGetCString(string.0, output.as_mut_ptr(), 37, 0x0800_0100) };
    if ok == 0 {
        return None;
    }
    unsafe { CStr::from_ptr(output.as_ptr().cast()) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

pub(super) fn current_id() -> Option<u64> {
    // IDs are generated system-wide. A full walk covers the state through
    // this pre-subscription fence. Its volume UUID and boot session bound it
    // to the current host and journal.
    let id = unsafe { FSEventsGetCurrentEventId() };
    (id != 0 && id != SINCE_NOW).then_some(id)
}

fn cf_path_array(paths: &[PathBuf]) -> Result<(Vec<CfObject>, CfObject)> {
    let strings = paths
        .iter()
        .map(|path| {
            let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
            let value =
                unsafe { CFStringCreateWithFileSystemRepresentation(null(), path.as_ptr()) };
            if value.is_null() {
                bail!("could not convert watch path to a Core Foundation string");
            }
            Ok(CfObject(value))
        })
        .collect::<Result<Vec<_>>>()?;
    let values: Vec<_> = strings.iter().map(|s| s.0).collect();
    let array = unsafe {
        CFArrayCreate(
            null(),
            values.as_ptr(),
            values.len() as isize,
            &kCFTypeArrayCallBacks,
        )
    };
    if array.is_null() {
        bail!("could not allocate FSEvents path array");
    }
    Ok((strings, CfObject(array)))
}

fn infer_home_from_db_path(db_path: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for comp in db_path.components() {
        if let std::path::Component::Normal(seg) = comp
            && seg
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("Library"))
        {
            return (!prefix.as_os_str().is_empty() && prefix != Path::new("/")).then_some(prefix);
        }
        prefix.push(comp.as_os_str());
    }
    None
}

fn has_curated_im_container(containers_dir: &Path) -> bool {
    CURATED_IM_CONTAINERS
        .iter()
        .any(|bundle_id| std::fs::symlink_metadata(containers_dir.join(bundle_id)).is_ok())
}

/// Picks up to 8 highest-churn absolute directory paths under `roots` suitable
/// for kernel-level `FSEventStreamSetExclusionPaths` filtering.
///
/// Only includes existing directories that fall strictly below at least one
/// watched root (never equal to or above any watched root), deduplicated and
/// strictly truncated to `<= 8` (`MAX_FSEVENTS_EXCLUSIONS`).
pub(super) fn prioritized_fsevents_exclusions(roots: &[PathBuf], db_path: &Path) -> Vec<PathBuf> {
    if roots.is_empty() {
        return Vec::new();
    }

    let mut homes: Vec<PathBuf> = Vec::new();
    let mut push_home = |candidate: PathBuf| {
        if candidate.is_absolute()
            && candidate != Path::new("/")
            && !homes.iter().any(|existing| existing == &candidate)
        {
            homes.push(candidate);
        }
    };
    if let Some(home) = infer_home_from_db_path(db_path) {
        push_home(home);
    }
    if let Some(home) = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        push_home(home);
    }
    for root in roots {
        push_home(root.clone());
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(db_parent) = db_path.parent()
        && !db_parent.as_os_str().is_empty()
    {
        candidates.push(db_parent.to_path_buf());
    }
    for home in &homes {
        let library = home.join("Library");
        candidates.push(library.join("Caches"));
        candidates.push(library.join("Logs"));
        let containers = library.join("Containers");
        if !has_curated_im_container(&containers) {
            candidates.push(containers);
        }
        candidates.push(home.join(".Trash"));
    }
    for sys in ["/private/var", "/private/tmp", "/Volumes"] {
        candidates.push(PathBuf::from(sys));
    }
    for home in &homes {
        let library = home.join("Library");
        candidates.push(library.join("Saved Application State"));
        candidates.push(library.join("Metadata"));
        candidates.push(library.join("WebKit"));
    }
    for sys in ["/Library/Caches", "/Library/Logs"] {
        candidates.push(PathBuf::from(sys));
    }

    let mut selected: Vec<PathBuf> = Vec::with_capacity(MAX_FSEVENTS_EXCLUSIONS);
    for candidate in candidates {
        if selected.len() >= MAX_FSEVENTS_EXCLUSIONS {
            break;
        }
        if !candidate.is_absolute() {
            continue;
        }
        // Must fall strictly below a watched root and never subsume any watched root.
        if !roots
            .iter()
            .any(|root| &candidate != root && candidate.starts_with(root))
            || roots.iter().any(|root| root.starts_with(&candidate))
        {
            continue;
        }
        if selected
            .iter()
            .any(|existing| candidate.starts_with(existing))
        {
            continue;
        }
        if std::fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.is_dir()) {
            selected.push(candidate);
        }
    }
    selected.truncate(MAX_FSEVENTS_EXCLUSIONS);
    selected
}

struct SharedCallback {
    sink: Arc<Sink>,
    remaining_history: std::sync::atomic::AtomicUsize,
    history_watermark: std::sync::atomic::AtomicU64,
}

struct StreamCallbackCtx {
    shared: Arc<SharedCallback>,
    saw_history_done: std::sync::atomic::AtomicBool,
}

struct ManagedStream {
    raw: NativeStream,
    started: bool,
}

pub(super) struct Stream {
    streams: Vec<ManagedStream>,
}

fn apply_exclusions(
    raw_stream: NativeStream,
    exclusions: &[PathBuf],
    relative_to_device: bool,
) -> Result<bool> {
    if exclusions.is_empty() {
        return Ok(true);
    }
    let mut formatted = Vec::with_capacity(exclusions.len().min(MAX_FSEVENTS_EXCLUSIONS));
    for path in exclusions.iter().take(MAX_FSEVENTS_EXCLUSIONS) {
        if relative_to_device {
            if let Ok(rel) = path.strip_prefix("/")
                && !rel.as_os_str().is_empty()
            {
                formatted.push(rel.to_path_buf());
            }
        } else {
            formatted.push(path.clone());
        }
    }
    if formatted.is_empty() {
        return Ok(true);
    }
    let (_strings, array) = cf_path_array(&formatted)?;
    Ok(unsafe { FSEventStreamSetExclusionPaths(raw_stream, array.0) } != 0)
}

impl Stream {
    pub(super) fn start(
        paths: &[PathBuf],
        sink: &Arc<Sink>,
        replay: Option<(libc::dev_t, u64)>,
    ) -> Result<Self> {
        if paths.is_empty() {
            bail!("cannot start FSEvents stream with no paths");
        }
        let attr =
            unsafe { dispatch_queue_attr_make_with_qos_class(null_mut(), QOS_CLASS_UTILITY, 0) };
        // `dispatch_queue_attr_make_with_qos_class` returns a static attribute descriptor
        // that must not be passed to `dispatch_release`.
        let queue = unsafe { dispatch_queue_create(c"lumen.fsevents".as_ptr(), attr) };
        if queue.is_null() {
            bail!("could not create FSEvents dispatch queue");
        }
        struct QueueGuard(DispatchQueue);
        impl Drop for QueueGuard {
            fn drop(&mut self) {
                unsafe { dispatch_release(self.0) };
            }
        }
        let _queue_guard = QueueGuard(queue);

        let flags = WATCH_ROOT | FILE_EVENTS;
        let mut out = Self {
            streams: Vec::with_capacity(if replay.is_some() { paths.len() } else { 1 }),
        };

        if let Some((device, since)) = replay {
            // macOS CoreServices (`FSEvents.h`) enforces a single relative path per
            // `FSEventStreamCreateRelativeToDevice` handle (`FSEventStreamStart` returns `0`
            // if the `CFArray` contains >1 path), and `FSEventStreamSetExclusionPaths` on a
            // device-relative stream matches device-relative paths (without leading `/`).
            // Open one device-relative stream per root on the shared serial utility queue
            // and emit `history_done` once every sub-stream finishes historical replay.
            let shared = Arc::new(SharedCallback {
                sink: Arc::clone(sink),
                remaining_history: std::sync::atomic::AtomicUsize::new(paths.len()),
                history_watermark: std::sync::atomic::AtomicU64::new(0),
            });
            for rel_path in paths {
                let (_strings, array) = cf_path_array(std::slice::from_ref(rel_path))?;
                let ctx_arc = Arc::new(StreamCallbackCtx {
                    shared: Arc::clone(&shared),
                    saw_history_done: std::sync::atomic::AtomicBool::new(false),
                });
                let mut context = Context {
                    version: 0,
                    info: Arc::as_ptr(&ctx_arc).cast_mut().cast(),
                    retain: Some(retain),
                    release: Some(release),
                    copy_description: None,
                };
                let raw = unsafe {
                    FSEventStreamCreateRelativeToDevice(
                        null(),
                        callback,
                        &mut context,
                        device,
                        array.0,
                        since,
                        FSEVENTS_LATENCY_SECS,
                        flags | FULL_HISTORY,
                    )
                };
                if raw.is_null() {
                    bail!("could not create device-relative FSEvents stream");
                }
                let abs_root = Path::new("/").join(rel_path);
                let exclusions = sink.filter_exclusions(prioritized_fsevents_exclusions(
                    std::slice::from_ref(&abs_root),
                    &sink.db_path,
                ));
                let _ = apply_exclusions(raw, &exclusions, true)?;
                unsafe { FSEventStreamSetDispatchQueue(raw, queue) };
                let started = unsafe { FSEventStreamStart(raw) } != 0;
                out.streams.push(ManagedStream { raw, started });
                if !started {
                    bail!("macOS refused to start the FSEvents stream");
                }
            }
        } else {
            let shared = Arc::new(SharedCallback {
                sink: Arc::clone(sink),
                remaining_history: std::sync::atomic::AtomicUsize::new(0),
                history_watermark: std::sync::atomic::AtomicU64::new(0),
            });
            let (_strings, array) = cf_path_array(paths)?;
            let ctx_arc = Arc::new(StreamCallbackCtx {
                shared,
                saw_history_done: std::sync::atomic::AtomicBool::new(true),
            });
            let mut context = Context {
                version: 0,
                info: Arc::as_ptr(&ctx_arc).cast_mut().cast(),
                retain: Some(retain),
                release: Some(release),
                copy_description: None,
            };
            let raw = unsafe {
                FSEventStreamCreate(
                    null(),
                    callback,
                    &mut context,
                    array.0,
                    SINCE_NOW,
                    FSEVENTS_LATENCY_SECS,
                    flags,
                )
            };
            if raw.is_null() {
                bail!("could not create FSEvents stream");
            }
            let exclusions =
                sink.filter_exclusions(prioritized_fsevents_exclusions(paths, &sink.db_path));
            let _ = apply_exclusions(raw, &exclusions, false)?;
            unsafe { FSEventStreamSetDispatchQueue(raw, queue) };
            let started = unsafe { FSEventStreamStart(raw) } != 0;
            out.streams.push(ManagedStream { raw, started });
            if !started {
                bail!("macOS refused to start the FSEvents stream");
            }
        }
        Ok(out)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        for managed in &self.streams {
            unsafe {
                if managed.started {
                    FSEventStreamStop(managed.raw);
                }
                FSEventStreamInvalidate(managed.raw);
                FSEventStreamRelease(managed.raw);
            }
        }
    }
}

unsafe extern "C" fn retain(info: *const c_void) -> *const c_void {
    unsafe { Arc::increment_strong_count(info.cast::<StreamCallbackCtx>()) };
    info
}

unsafe extern "C" fn release(info: *const c_void) {
    unsafe { Arc::decrement_strong_count(info.cast::<StreamCallbackCtx>()) };
}

unsafe extern "C" fn callback(
    _: *const c_void,
    info: *mut c_void,
    count: usize,
    raw_paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    if count == 0 {
        return;
    }
    let ctx = unsafe { &*info.cast::<StreamCallbackCtx>() };
    let sink = &ctx.shared.sink;
    let paths = unsafe { std::slice::from_raw_parts(raw_paths.cast::<*const c_char>(), count) };
    let flags = unsafe { std::slice::from_raw_parts(flags, count) };
    let ids = unsafe { std::slice::from_raw_parts(ids, count) };
    let mut watermark = 0;
    for ((&raw_path, &flag), &id) in paths.iter().zip(flags).zip(ids) {
        if flag & LOST_EVENTS != 0 {
            sink.lost();
        } else if flag & HISTORY_DONE != 0 {
            if ctx
                .saw_history_done
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_ok()
            {
                ctx.shared
                    .history_watermark
                    .fetch_max(watermark, std::sync::atomic::Ordering::AcqRel);
                if ctx
                    .shared
                    .remaining_history
                    .fetch_sub(1, std::sync::atomic::Ordering::AcqRel)
                    == 1
                {
                    let final_wm = ctx
                        .shared
                        .history_watermark
                        .load(std::sync::atomic::Ordering::Acquire)
                        .max(watermark);
                    sink.checkpoint(final_wm, true);
                } else if watermark != 0 {
                    sink.checkpoint(watermark, false);
                }
            }
            watermark = 0;
        } else {
            if raw_path.is_null() {
                sink.lost();
                continue;
            }
            let path = unsafe { CStr::from_ptr(raw_path) }.to_bytes();
            let path = Path::new(std::ffi::OsStr::from_bytes(path));
            let rearm = flag & (ROOT_CHANGED | VOLUME_CHANGED) != 0;
            let subtree = rearm
                || flag & MUST_SCAN_SUBDIRS != 0
                || flag == 0
                || flag & IS_DIRECTORY != 0 && flag & TREE_CHANGED != 0;
            if sink.native_change(path, id, subtree, rearm, flag & MUST_SCAN_SUBDIRS != 0) {
                watermark = watermark.max(id);
            }
        }
    }
    if watermark != 0 {
        sink.checkpoint(watermark, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn prioritized_exclusions_caps_at_eight_and_includes_db_and_caches() {
        let base = std::env::temp_dir().join(format!(
            "lumen-fsevents-excl-{}-{}",
            std::process::id(),
            current_id().unwrap_or(0)
        ));
        let home_a = base.join("alice");
        let home_b = base.join("bob");
        let db_dir = home_a.join("Library/Application Support/Lumen");
        let db_path = db_dir.join("index.sqlite");

        for dir in [
            &db_dir,
            &home_a.join("Library/Caches"),
            &home_a.join("Library/Logs"),
            &home_a.join("Library/Containers"),
            &home_a.join(".Trash"),
            &home_a.join("Library/Saved Application State"),
            &home_a.join("Library/Metadata"),
            &home_a.join("Library/WebKit"),
            &home_b.join("Library/Caches"),
            &home_b.join("Library/Logs"),
            &home_b.join("Library/Containers"),
            &home_b.join(".Trash"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }

        let roots = vec![home_a.clone(), home_b.clone()];
        let exclusions = prioritized_fsevents_exclusions(&roots, &db_path);
        assert!(
            exclusions.len() <= MAX_FSEVENTS_EXCLUSIONS,
            "exclusions exceeded 8-path kernel limit: {exclusions:?}"
        );
        assert_eq!(exclusions.len(), MAX_FSEVENTS_EXCLUSIONS);
        assert!(
            exclusions.contains(&db_dir),
            "must include Lumen DB parent dir: {exclusions:?}"
        );
        assert!(
            exclusions.contains(&home_a.join("Library/Caches")),
            "must include Library/Caches under watched root: {exclusions:?}"
        );
        assert!(
            exclusions.contains(&home_a.join("Library/Containers")),
            "should include Library/Containers when no curated IM container exists"
        );

        // When a curated IM container exists (e.g. WeChat), Library/Containers must NOT be
        // excluded wholesale at the kernel level so live IM file drops remain observable.
        fs::create_dir_all(home_a.join("Library/Containers/com.tencent.xinWeChat")).unwrap();
        let with_im = prioritized_fsevents_exclusions(std::slice::from_ref(&home_a), &db_path);
        assert!(with_im.len() <= MAX_FSEVENTS_EXCLUSIONS);
        assert!(with_im.contains(&db_dir));
        assert!(with_im.contains(&home_a.join("Library/Caches")));
        assert!(
            !with_im.contains(&home_a.join("Library/Containers")),
            "must not exclude Library/Containers when curated IM container exists"
        );

        // Never exclude a watched root itself even if db_path sits directly inside it.
        let root_db = home_a.join("index.sqlite");
        let root_db_excl = prioritized_fsevents_exclusions(std::slice::from_ref(&home_a), &root_db);
        assert!(!root_db_excl.contains(&home_a));

        let _ = fs::remove_dir_all(&base);
    }
}
