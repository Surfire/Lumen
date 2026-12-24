//! Owns a pinned llama.cpp child over a private Unix socket or loopback TCP port.
use crate::{
    model::{Role, Unencodable},
    semantic::http_pool,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::net::{SocketAddr, TcpListener, TcpStream};
#[cfg(any(unix, windows))]
use std::process::{Child, Command, Stdio};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use std::{
    ffi::c_void,
    os::windows::{
        ffi::OsStrExt, fs::MetadataExt as WinMetadataExt, io::AsRawHandle,
        process::CommandExt as WinCommandExt,
    },
};
#[cfg(unix)]
use std::{
    fs::DirBuilder,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
        process::CommandExt,
    },
};

// Keep the complete Unix socket path short enough for sockaddr_un even
// when the user's TMPDIR is deep (notably on macOS).
#[cfg(unix)]
fn worker_directory(name: &str) -> io::Result<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    };
    let private = Path::new(base).join(format!("lumen-gemma-{name}"));
    DirBuilder::new().mode(0o700).create(&private)?;
    Ok(private)
}

pub const DIMENSIONS: usize = 768;
pub const ID: &str = "gemma2/text/q8_0/b11457/retrieval-v1/768/l2/2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135";
const MODEL_FILE: &str = "embeddinggemma-2-Q8_0.gguf";
const PROJECTOR_FILE: &str = "mmproj-embeddinggemma-2-Q8_0.gguf";
const VERIFICATION_CACHE: &str = ".verified-assets-v1.json";
const MAX_CACHE_BYTES: u64 = 64 * 1024;
// Sixteen 768-dimensional JSON vectors stay well below this reply limit.
const MAX_FRAME: usize = 2 * 1024 * 1024;
#[cfg(any(unix, windows, test))]
const RESPONSE_LIMITS: http_pool::ResponseLimits = http_pool::ResponseLimits {
    label: "Gemma",
    max_headers: 64 * 1024,
    max_body: MAX_FRAME,
    max_chunk_line: 4096,
    max_trailers: 16 * 1024,
    reject_redirects: true,
};
const START_TIMEOUT: Duration = Duration::from_secs(15);
const ENCODE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_PASSAGE_BYTES: usize = 8192;
/// Passages sent per `POST /v1/embeddings` request.
pub(crate) const PASSAGE_BATCH: usize = 16;
const PASSAGE_BATCH_BYTES: usize = 24_000;
pub(crate) const PARALLEL_SLOTS: usize = 2;
const SLOT_CONTEXT: usize = 2048;
pub(crate) const IMAGE_MAX_BYTES: u64 = 2 * 1024 * 1024;
const IMAGE_TIMEOUT: Duration = Duration::from_secs(12);
const IMAGE_CONCURRENCY: usize = 2;
const STDERR_TAIL_LIMIT: usize = lumen_domain::diagnostics::MAX_EXCERPT_BYTES;

fn last_stderr_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Returns the redacted trailing stderr excerpt from the most recent failed `llama-server`
/// startup in this process, if any (cleared once a subsequent startup succeeds).
pub fn last_runtime_stderr_excerpt() -> Option<String> {
    last_stderr_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[cfg(any(unix, windows, test))]
fn set_last_runtime_stderr_excerpt(excerpt: Option<String>) {
    *last_stderr_slot().lock().unwrap_or_else(|e| e.into_inner()) = excerpt;
}

#[cfg(any(unix, windows, test))]
struct StderrTailCollector {
    shared: Arc<(Mutex<VecDeque<u8>>, Condvar, AtomicBool)>,
}

#[cfg(any(unix, windows, test))]
impl StderrTailCollector {
    fn spawn<R: Read + Send + 'static>(mut reader: R) -> Self {
        let shared = Arc::new((
            Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LIMIT)),
            Condvar::new(),
            AtomicBool::new(false),
        ));
        let bg = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("lumen-gemma-stderr".to_string())
            .spawn(move || {
                let mut buf = [0_u8; 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let (lock, _, _) = &*bg;
                            let mut ring = lock.lock().unwrap_or_else(|e| e.into_inner());
                            if n >= STDERR_TAIL_LIMIT {
                                ring.clear();
                                ring.extend(&buf[n - STDERR_TAIL_LIMIT..n]);
                            } else {
                                let overflow = ring
                                    .len()
                                    .saturating_add(n)
                                    .saturating_sub(STDERR_TAIL_LIMIT);
                                for _ in 0..overflow {
                                    ring.pop_front();
                                }
                                ring.extend(&buf[..n]);
                            }
                        }
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let (lock, cvar, done) = &*bg;
                let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                done.store(true, Ordering::Release);
                cvar.notify_all();
            });
        Self { shared }
    }

    fn snapshot(&self, wait: Duration) -> Option<String> {
        let (lock, cvar, done) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !done.load(Ordering::Acquire) && !wait.is_zero() {
            let deadline = Instant::now() + wait;
            while !done.load(Ordering::Acquire) {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next, res) = cvar
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next;
                if res.timed_out() {
                    break;
                }
            }
        }
        if guard.is_empty() {
            return None;
        }
        let bytes: Vec<u8> = guard.iter().copied().collect();
        let text = String::from_utf8_lossy(&bytes).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    }
}

#[cfg(any(unix, windows, test))]
fn record_and_format_startup_failure(base: &str, raw_stderr: Option<String>) -> anyhow::Error {
    let home_hint = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    let redacted = raw_stderr
        .map(|raw| lumen_domain::diagnostics::redact_diagnostic_text(&raw, home_hint.as_deref()))
        .map(|s| lumen_domain::diagnostics::truncate_utf8_tail(&s, STDERR_TAIL_LIMIT))
        .filter(|s| !s.trim().is_empty());
    set_last_runtime_stderr_excerpt(redacted.clone());
    let Some(excerpt) = redacted else {
        return anyhow::anyhow!("{base}");
    };
    let tail_lines: Vec<&str> = excerpt
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(2)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail_lines.is_empty() {
        anyhow::anyhow!("{base}")
    } else {
        let summary = lumen_domain::diagnostics::truncate_utf8_tail(&tail_lines.join(" | "), 220);
        anyhow::anyhow!("{base}: {summary}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum GemmaBackend {
    Metal,
    Vulkan,
    CpuAvx2,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GemmaInstallStatus {
    pub home: PathBuf,
    pub has_model: bool,
    pub has_projector: bool,
    pub has_runtime: bool,
    pub expected_model_bytes: u64,
    pub expected_model_sha256: &'static str,
    pub expected_projector_bytes: u64,
    pub expected_projector_sha256: &'static str,
}

#[derive(Deserialize)]
struct Asset {
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct ArchRuntime {
    #[cfg_attr(not(unix), allow(dead_code))]
    runtime: BTreeMap<String, Asset>,
}

#[derive(Deserialize)]
struct Manifest {
    model: Asset,
    image_projector: Asset,
    #[cfg_attr(not(unix), allow(dead_code))]
    runtime: BTreeMap<String, Asset>,
    #[cfg_attr(not(unix), allow(dead_code))]
    #[serde(default)]
    macos_x86_64: Option<ArchRuntime>,
}

#[cfg(unix)]
impl Manifest {
    fn macos_runtime_for_arch(&self, is_x86_64: bool) -> Result<&BTreeMap<String, Asset>> {
        if is_x86_64 {
            self.macos_x86_64
                .as_ref()
                .map(|arch| &arch.runtime)
                .context("missing macos_x86_64 Gemma runtime manifest")
        } else {
            Ok(&self.runtime)
        }
    }

    fn active_macos_runtime(&self) -> Result<&BTreeMap<String, Asset>> {
        self.macos_runtime_for_arch(cfg!(target_arch = "x86_64"))
    }
}

fn embedded_manifest() -> &'static Manifest {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(include_str!("../scripts/gemma-assets.json"))
            .expect("embedded scripts/gemma-assets.json must be valid")
    })
}

#[cfg(any(windows, test))]
fn windows_default_home_from(
    local_appdata: Option<&OsStr>,
    userprofile: Option<&OsStr>,
) -> Option<PathBuf> {
    local_appdata
        .map(PathBuf::from)
        .or_else(|| userprofile.map(|home| PathBuf::from(home).join("AppData").join("Local")))
        .map(|base| base.join("Lumen").join("Gemma2"))
}

#[cfg(any(not(windows), test))]
fn macos_default_home_from(home: Option<&OsStr>) -> Option<PathBuf> {
    home.map(|home| PathBuf::from(home).join("Library/Application Support/Lumen/Gemma2"))
}

#[derive(Debug)]
pub struct GemmaModel {
    home: PathBuf,
}

impl GemmaModel {
    pub fn installed(home: Option<&Path>) -> Result<Self> {
        let home = match home {
            Some(path) => crate::absolute(path)?,
            None => {
                #[cfg(windows)]
                {
                    windows_default_home_from(
                        std::env::var_os("LOCALAPPDATA").as_deref(),
                        std::env::var_os("USERPROFILE").as_deref(),
                    )
                    .context("cannot locate Gemma resources")?
                }
                #[cfg(not(windows))]
                {
                    macos_default_home_from(std::env::var_os("HOME").as_deref())
                        .context("cannot locate Gemma resources")?
                }
            }
        };
        Ok(Self { home })
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn install_status(&self) -> GemmaInstallStatus {
        let manifest = embedded_manifest();
        let model_path = self.home.join(MODEL_FILE);
        let projector_path = self.home.join(PROJECTOR_FILE);
        #[cfg(windows)]
        let runtime_path = self.home.join("runtime").join("llama-server.exe");
        #[cfg(not(windows))]
        let runtime_path = self.home.join("runtime").join("llama-server");
        GemmaInstallStatus {
            home: self.home.clone(),
            has_model: resident_asset_matches(&model_path, Some(manifest.model.size)),
            has_projector: resident_asset_matches(
                &projector_path,
                Some(manifest.image_projector.size),
            ),
            has_runtime: resident_runtime_present(&runtime_path),
            expected_model_bytes: manifest.model.size,
            expected_model_sha256: manifest.model.sha256.as_str(),
            expected_projector_bytes: manifest.image_projector.size,
            expected_projector_sha256: manifest.image_projector.sha256.as_str(),
        }
    }

    pub fn inspect(&self, verify: bool) -> Result<()> {
        if verify {
            let mut worker = self.start()?;
            return worker.probe();
        }
        self.assets(false, None)
    }

    fn assets(&self, verify: bool, projector: Option<&Path>) -> Result<()> {
        #[cfg(windows)]
        {
            self.check_assets_windows(embedded_manifest(), verify, projector)?;
            Ok(())
        }
        #[cfg(unix)]
        {
            ensure!(
                cfg!(all(
                    target_os = "macos",
                    any(target_arch = "aarch64", target_arch = "x86_64")
                )),
                "Gemma requires macOS (Apple Silicon or Intel)"
            );
            self.check_assets(embedded_manifest(), verify, projector)?;
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (verify, projector);
            bail!("Gemma requires macOS or Windows")
        }
    }

    // Return the number of assets actually hashed, not including cache hits.
    #[cfg(unix)]
    fn check_assets(
        &self,
        manifest: &Manifest,
        verify: bool,
        projector: Option<&Path>,
    ) -> Result<usize> {
        let runtime = self.home.join("runtime");
        let private_home = check_directory(&self.home)?.uid() == unsafe { libc::geteuid() };
        check_directory(&runtime)?;
        let cache_path = self.home.join(VERIFICATION_CACHE);
        let mut cache = if verify && private_home {
            read_verifications(&cache_path).unwrap_or_default()
        } else {
            Verifications::new()
        };
        let mut hashed = usize::from(asset(
            &self.home.join(MODEL_FILE),
            &manifest.model,
            verify,
            &mut cache,
        )?);
        for (name, expected) in manifest.active_macos_runtime()? {
            hashed += usize::from(asset(&runtime.join(name), expected, verify, &mut cache)?);
        }
        if let Some(projector) = projector {
            hashed += usize::from(asset(
                projector,
                &manifest.image_projector,
                verify,
                &mut cache,
            )?);
        }
        if hashed != 0 && private_home {
            // A read-only home or a failed cache write must not block verified assets.
            let _ = write_verifications(&self.home, &cache_path, &cache);
        }
        Ok(hashed)
    }

    /// Whether the optional image projector sits beside the text model.
    pub(crate) fn has_image_projector(&self) -> bool {
        #[cfg(windows)]
        {
            resident_asset_matches(&self.home.join(PROJECTOR_FILE), None)
        }
        #[cfg(not(windows))]
        {
            fs::symlink_metadata(self.home.join(PROJECTOR_FILE)).is_ok_and(|meta| meta.is_file())
        }
    }

    pub(crate) fn start(&self) -> Result<GemmaWorker> {
        self.start_profile(None, false)
    }

    /// Verify the image projector alongside the text model, then start only the
    /// 310 MB text tower (text queries produce bit-identical embeddings without `--mmproj`).
    pub(crate) fn start_text_with_verified_projector(
        &self,
        projector: &Path,
    ) -> Result<GemmaWorker> {
        self.start_profile(Some(crate::absolute(projector)?), false)
    }

    pub(crate) fn start_images(&self, projector: &Path) -> Result<GemmaWorker> {
        self.start_profile(Some(crate::absolute(projector)?), true)
    }

    #[cfg(unix)]
    fn start_profile(
        &self,
        verify_projector: Option<PathBuf>,
        load_projector: bool,
    ) -> Result<GemmaWorker> {
        self.assets(true, verify_projector.as_deref())?;
        let projector = load_projector.then_some(verify_projector).flatten();
        let mut random = [0_u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let address: String = random[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let key: String = random[16..]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let private = worker_directory(&address)?;
        let socket = private.join("worker.sock");
        let (backend, gpu_layers) = macos_backend_and_gpu_layers(cfg!(target_arch = "x86_64"));
        let cpus = thread::available_parallelism().map_or(4, |n| n.get());
        let on_battery_or_low_power =
            crate::platform::on_battery_power() || crate::platform::low_power_mode();
        let (parallel_slots, _, _) = server_concurrency(cpus, on_battery_or_low_power);
        let mut worker = GemmaWorker {
            owner: None,
            private: Some(private.clone()),
            transport: WorkerTransport::Unix {
                socket: socket.clone(),
                pool: http_pool::HttpPool::new(parallel_slots),
            },
            backend,
            key,
        };
        // The shell monitors the write end owned solely by Lumen. It reaps the
        // runtime after EOF, including when the launcher cancels Lumen by signal.
        let supervise = r#"
folder=$1
shift
trap 'exit 0' HUP INT TERM
"$@" </dev/null &
server=$!
trap 'kill -KILL "$server" 2>/dev/null; wait "$server" 2>/dev/null; /bin/rm -f "$folder/worker.sock"; /bin/rmdir "$folder" 2>/dev/null' EXIT
IFS= read -r owner || :
"#;
        let model = self.home.join(MODEL_FILE);
        let args = server_args_with_gpu_layers(
            &model,
            projector.as_deref(),
            &socket,
            gpu_layers,
            cpus,
            on_battery_or_low_power,
        );
        let mut command = Command::new("/bin/sh");
        let mut child = command
            .arg("-c")
            .arg(supervise)
            .arg("lumen-gemma-owner")
            .arg(&private)
            .arg(self.home.join("runtime/llama-server"))
            .args(args)
            // Give the supervisor and runtime a group entirely owned by this worker.
            .process_group(0)
            .current_dir(&private)
            .env_clear()
            .env("LLAMA_API_KEY", &worker.key)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("launch verified Gemma runtime")?;
        let stderr_tail = child.stderr.take().map(StderrTailCollector::spawn);
        worker.owner = Some(child);
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            let health_deadline = deadline.min(Instant::now() + Duration::from_millis(200));
            if let Ok((200, _)) = worker.request("GET /health", &[], health_deadline) {
                set_last_runtime_stderr_excerpt(None);
                return Ok(worker);
            }
            thread::sleep(Duration::from_millis(20));
        }
        drop(worker);
        let raw_stderr = stderr_tail.and_then(|c| c.snapshot(Duration::from_millis(120)));
        Err(record_and_format_startup_failure(
            "verified Gemma runtime did not become healthy before the startup deadline",
            raw_stderr,
        ))
    }

    #[cfg(windows)]
    fn start_profile(
        &self,
        verify_projector: Option<PathBuf>,
        load_projector: bool,
    ) -> Result<GemmaWorker> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        self.assets(true, verify_projector.as_deref())?;
        let projector = load_projector.then_some(verify_projector).flatten();
        let mut key_bytes = [0_u8; 32];
        win_random_bytes(&mut key_bytes)?;
        let key: String = key_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let cpus = thread::available_parallelism().map_or(4, |n| n.get());
        let on_battery_or_low_power =
            crate::platform::on_battery_power() || crate::platform::low_power_mode();
        let (parallel_slots, _, _) = server_concurrency(cpus, on_battery_or_low_power);
        let model = self.home.join(MODEL_FILE);
        let runtime = self.home.join("runtime");
        let exe = runtime.join("llama-server.exe");
        let backends: &[GemmaBackend] = if probe_vulkan_dll() {
            &[GemmaBackend::Vulkan, GemmaBackend::CpuAvx2]
        } else {
            &[GemmaBackend::CpuAvx2]
        };

        let mut last_raw_stderr: Option<String> = None;
        for &backend in backends {
            let gpu_layers = match backend {
                GemmaBackend::Vulkan => 99,
                GemmaBackend::CpuAvx2 | GemmaBackend::Metal => 0,
            };
            for _attempt in 0..3 {
                let listener = TcpListener::bind("127.0.0.1:0")
                    .context("reserve loopback port for Gemma runtime")?;
                let addr = listener.local_addr()?;
                drop(listener);
                let args = windows_server_args(
                    &model,
                    projector.as_deref(),
                    addr.port(),
                    gpu_layers,
                    cpus,
                    on_battery_or_low_power,
                );
                let mut command = Command::new(&exe);
                command
                    .args(args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .current_dir(&runtime)
                    .env_clear()
                    .env("LLAMA_API_KEY", &key)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                apply_windows_runtime_env(&mut command, &runtime);
                let mut child = command.spawn().context("launch verified Gemma runtime")?;
                let stderr_tail = child.stderr.take().map(StderrTailCollector::spawn);
                let job = match JobHandle::assign_child(&child) {
                    Ok(job) => job,
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error);
                    }
                };
                let mut worker = GemmaWorker {
                    child: Some(child),
                    job: Some(job),
                    transport: WorkerTransport::Tcp {
                        addr,
                        pool: http_pool::HttpPool::new(parallel_slots),
                    },
                    backend,
                    key: key.clone(),
                };
                let deadline = Instant::now() + START_TIMEOUT;
                let mut exited_early = false;
                while Instant::now() < deadline {
                    if let Some(child) = worker.child.as_mut()
                        && child.try_wait()?.is_some()
                    {
                        exited_early = true;
                        break;
                    }
                    let health_deadline = deadline.min(Instant::now() + Duration::from_millis(200));
                    if let Ok((200, _)) = worker.request("GET /health", &[], health_deadline) {
                        set_last_runtime_stderr_excerpt(None);
                        return Ok(worker);
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                drop(worker);
                if let Some(raw) = stderr_tail.and_then(|c| c.snapshot(Duration::from_millis(120)))
                {
                    last_raw_stderr = Some(raw);
                }
                if !exited_early {
                    return Err(record_and_format_startup_failure(
                        "verified Gemma runtime did not become healthy before the startup deadline",
                        last_raw_stderr,
                    ));
                }
            }
        }
        Err(record_and_format_startup_failure(
            "verified Gemma runtime exited before becoming healthy",
            last_raw_stderr,
        ))
    }

    #[cfg(not(any(unix, windows)))]
    fn start_profile(
        &self,
        _verify_projector: Option<PathBuf>,
        _load_projector: bool,
    ) -> Result<GemmaWorker> {
        bail!("Gemma requires macOS or Windows")
    }
}

fn resident_regular_file(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    #[cfg(windows)]
    if crate::platform::is_windows_reparse_point(meta.file_attributes())
        || crate::platform::availability(path, &meta) == "placeholder"
    {
        return None;
    }
    Some(meta)
}

fn resident_asset_matches(path: &Path, expected_size: Option<u64>) -> bool {
    resident_regular_file(path)
        .is_some_and(|meta| expected_size.is_none_or(|size| meta.len() == size))
}

fn resident_runtime_present(path: &Path) -> bool {
    resident_regular_file(path).is_some_and(|meta| {
        #[cfg(unix)]
        {
            meta.mode() & 0o111 != 0 && meta.len() > 0
        }
        #[cfg(not(unix))]
        {
            meta.len() > 0
        }
    })
}

pub(crate) fn server_concurrency(
    cpus: usize,
    on_battery_or_low_power: bool,
) -> (usize, usize, usize) {
    if on_battery_or_low_power {
        (1, 2, 2)
    } else {
        (
            PARALLEL_SLOTS,
            (cpus / 4).clamp(2, 4),
            (cpus / 2).clamp(2, 6),
        )
    }
}

fn build_server_args(
    model: &Path,
    projector: Option<&Path>,
    host_args: &[OsString],
    gpu_layers: usize,
    cpus: usize,
    on_battery_or_low_power: bool,
) -> Vec<OsString> {
    let (parallel_slots, threads, threads_batch) =
        server_concurrency(cpus, on_battery_or_low_power);
    let mut args: Vec<OsString> = vec!["--model".into(), model.as_os_str().to_owned()];
    if let Some(projector) = projector {
        args.push("--mmproj".into());
        args.push(projector.as_os_str().to_owned());
    }
    args.extend(host_args.iter().cloned());
    args.extend([
        "--offline".into(),
        "--embedding".into(),
        "--embd-normalize".into(),
        "2".into(),
        "--no-ui".into(),
        "--cache-ram".into(),
        "0".into(),
        "--poll".into(),
        "0".into(),
        // Non-causal EmbeddingGemma requires each input to fit in one physical ubatch;
        // derive --ubatch-size from SLOT_CONTEXT so full-slot chunks never trigger HTTP 500.
        "--batch-size".into(),
        "4096".into(),
        "--ubatch-size".into(),
        SLOT_CONTEXT.to_string().into(),
        "--gpu-layers".into(),
        gpu_layers.to_string().into(),
        // llama-server splits the context across slots; scale --ctx-size to parallel_slots * SLOT_CONTEXT.
        "--parallel".into(),
        parallel_slots.to_string().into(),
        "--ctx-size".into(),
        (parallel_slots * SLOT_CONTEXT).to_string().into(),
        "--threads".into(),
        threads.to_string().into(),
        "--threads-batch".into(),
        threads_batch.to_string().into(),
    ]);
    args
}

#[cfg(any(unix, test))]
fn macos_backend_and_gpu_layers(is_x86_64: bool) -> (GemmaBackend, usize) {
    if is_x86_64 {
        // Official llama.cpp macos-x64 builds ship CPU + Accelerate BLAS without Metal.
        (GemmaBackend::CpuAvx2, 0)
    } else {
        (GemmaBackend::Metal, 99)
    }
}

#[cfg(any(unix, test))]
fn server_args_with_gpu_layers(
    model: &Path,
    projector: Option<&Path>,
    socket: &Path,
    gpu_layers: usize,
    cpus: usize,
    on_battery_or_low_power: bool,
) -> Vec<OsString> {
    build_server_args(
        model,
        projector,
        &["--host".into(), socket.as_os_str().to_owned()],
        gpu_layers,
        cpus,
        on_battery_or_low_power,
    )
}

#[cfg(test)]
fn server_args(
    model: &Path,
    projector: Option<&Path>,
    socket: &Path,
    cpus: usize,
    on_battery_or_low_power: bool,
) -> Vec<OsString> {
    let (_, gpu_layers) = macos_backend_and_gpu_layers(cfg!(target_arch = "x86_64"));
    server_args_with_gpu_layers(
        model,
        projector,
        socket,
        gpu_layers,
        cpus,
        on_battery_or_low_power,
    )
}

#[cfg(any(windows, test))]
fn windows_server_args(
    model: &Path,
    projector: Option<&Path>,
    port: u16,
    gpu_layers: usize,
    cpus: usize,
    on_battery_or_low_power: bool,
) -> Vec<OsString> {
    build_server_args(
        model,
        projector,
        &[
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string().into(),
        ],
        gpu_layers,
        cpus,
        on_battery_or_low_power,
    )
}

#[cfg(unix)]
fn check_directory(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::metadata(path).context("Gemma resource directory is missing")?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o002 == 0,
        "Gemma resource directory must be a directory that is not world-writable"
    );
    Ok(meta)
}

#[cfg(unix)]
#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct AssetMetadata {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    mode: u32,
}

#[cfg(unix)]
impl From<&fs::Metadata> for AssetMetadata {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode(),
        }
    }
}

#[cfg(unix)]
#[derive(Deserialize, Serialize)]
struct Verification {
    metadata: AssetMetadata,
    sha256: String,
}

#[cfg(unix)]
type Verifications = BTreeMap<String, Verification>;

#[cfg(unix)]
fn read_verifications(path: &Path) -> Result<Verifications> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.mode() & 0o777 == 0o600 && meta.uid() == unsafe { libc::geteuid() },
        "unsafe Gemma verification cache"
    );
    let mut bytes = Vec::new();
    file.take(MAX_CACHE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_CACHE_BYTES,
        "oversized Gemma verification cache"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(unix)]
fn write_verifications(home: &Path, path: &Path, cache: &Verifications) -> Result<()> {
    let mut nonce = [0_u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    let temporary = home.join(format!(
        "{VERIFICATION_CACHE}.{:016x}.tmp",
        u64::from_ne_bytes(nonce)
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    // Publish complete JSON in one rename without following an existing symlink.
    let result = (|| -> Result<()> {
        serde_json::to_writer(file, cache)?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

// Return whether this call actually hashed the asset.
#[cfg(unix)]
fn asset(path: &Path, expected: &Asset, verify: bool, cache: &mut Verifications) -> Result<bool> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| {
            format!(
                "missing or unsafe Gemma asset {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == expected.size && meta.permissions().mode() & 0o002 == 0,
        "invalid Gemma asset type, size or permissions: {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    if !verify {
        return Ok(false);
    }
    let canonical = fs::canonicalize(path)?;
    let metadata = AssetMetadata::from(&meta);
    if canonical
        .to_str()
        .and_then(|path| cache.get(path))
        .is_some_and(|cached| cached.metadata == metadata && cached.sha256 == expected.sha256)
    {
        return Ok(false);
    }
    let digest = sha256_file(&mut file)?;
    ensure!(
        digest == expected.sha256,
        "Gemma asset failed SHA-256 verification: {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    ensure!(
        metadata == AssetMetadata::from(&file.metadata()?),
        "Gemma asset changed during SHA-256 verification"
    );
    if let Some(path) = canonical.to_str() {
        cache.insert(
            path.into(),
            Verification {
                metadata,
                sha256: expected.sha256.clone(),
            },
        );
    }
    Ok(true)
}

#[cfg(windows)]
#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct WinAssetMetadata {
    size: u64,
    modified: (i64, u32),
    attributes: u32,
}

#[cfg(windows)]
impl WinAssetMetadata {
    fn from_metadata(meta: &fs::Metadata) -> Result<Self> {
        let modified = meta.modified().context("read Gemma asset modified time")?;
        let stamp = match modified.duration_since(std::time::UNIX_EPOCH) {
            Ok(delta) => (
                i64::try_from(delta.as_secs()).unwrap_or(i64::MAX),
                delta.subsec_nanos(),
            ),
            Err(err) => {
                let delta = err.duration();
                (
                    -(i64::try_from(delta.as_secs()).unwrap_or(i64::MAX)),
                    delta.subsec_nanos(),
                )
            }
        };
        Ok(Self {
            size: meta.len(),
            modified: stamp,
            attributes: meta.file_attributes(),
        })
    }
}

#[cfg(windows)]
#[derive(Deserialize, Serialize)]
struct WinVerification {
    metadata: WinAssetMetadata,
    sha256: String,
}

#[cfg(windows)]
type WinVerifications = BTreeMap<String, WinVerification>;

#[cfg(windows)]
impl GemmaModel {
    fn check_assets_windows(
        &self,
        manifest: &Manifest,
        verify: bool,
        projector: Option<&Path>,
    ) -> Result<usize> {
        let home_meta = fs::metadata(&self.home).context("Gemma resource directory is missing")?;
        ensure!(
            home_meta.is_dir()
                && crate::platform::availability(&self.home, &home_meta) != "placeholder",
            "Gemma resource directory is invalid or non-local"
        );
        let runtime = self.home.join("runtime");
        let runtime_meta =
            fs::symlink_metadata(&runtime).context("Gemma runtime directory is missing")?;
        ensure!(
            runtime_meta.is_dir()
                && !runtime_meta.file_type().is_symlink()
                && !crate::platform::is_windows_reparse_point(runtime_meta.file_attributes())
                && crate::platform::availability(&runtime, &runtime_meta) != "placeholder",
            "Gemma runtime directory must be a local non-reparse directory"
        );
        let cache_path = self.home.join(VERIFICATION_CACHE);
        let mut cache = if verify {
            read_win_verifications(&cache_path).unwrap_or_default()
        } else {
            WinVerifications::new()
        };
        let mut hashed = usize::from(win_asset(
            &self.home.join(MODEL_FILE),
            &manifest.model,
            verify,
            &mut cache,
        )?);
        let exe_path = runtime.join("llama-server.exe");
        let exe_meta = check_win_regular_file(&exe_path)?;
        ensure!(exe_meta.len() > 0, "empty Gemma runtime binary");
        let runtime_manifest_path = runtime.join("runtime-manifest.json");
        if fs::symlink_metadata(&runtime_manifest_path).is_ok() {
            let entries = read_win_runtime_manifest(&runtime_manifest_path)?;
            for (name, expected) in &entries {
                ensure!(
                    is_safe_runtime_filename(name),
                    "unsafe runtime manifest entry: {name}"
                );
                hashed += usize::from(win_asset(
                    &runtime.join(name),
                    expected,
                    verify,
                    &mut cache,
                )?);
            }
        }
        if let Some(projector) = projector {
            hashed += usize::from(win_asset(
                projector,
                &manifest.image_projector,
                verify,
                &mut cache,
            )?);
        }
        if hashed != 0 {
            let _ = write_win_verifications(&self.home, &cache_path, &cache);
        }
        Ok(hashed)
    }
}

#[cfg(windows)]
fn is_safe_runtime_filename(name: &str) -> bool {
    let path = Path::new(name);
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && matches!(
            path.components().collect::<Vec<_>>().as_slice(),
            [std::path::Component::Normal(_)]
        )
}

#[cfg(windows)]
fn read_win_runtime_manifest(path: &Path) -> Result<BTreeMap<String, Asset>> {
    let meta = check_win_regular_file(path)?;
    ensure!(
        meta.len() <= MAX_CACHE_BYTES,
        "oversized Gemma runtime manifest"
    );
    let file = crate::platform::open_no_recall(path)?;
    ensure_win_opened_file_safe(&file, &meta)?;
    let mut bytes = Vec::new();
    file.take(MAX_CACHE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_CACHE_BYTES,
        "oversized Gemma runtime manifest"
    );
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse Gemma runtime-manifest.json")?;
    if let Some(section) = value.get("runtime").or_else(|| value.get("files")) {
        Ok(serde_json::from_value(section.clone())?)
    } else {
        Ok(serde_json::from_value(value)?)
    }
}

#[cfg(windows)]
fn check_win_regular_file(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path).with_context(|| {
        format!(
            "missing or unsafe Gemma asset {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })?;
    ensure!(
        meta.is_file()
            && !meta.file_type().is_symlink()
            && !crate::platform::is_windows_reparse_point(meta.file_attributes())
            && crate::platform::availability(path, &meta) != "placeholder",
        "invalid or non-local Gemma asset: {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(meta)
}

#[cfg(windows)]
fn ensure_win_opened_file_safe(file: &File, expected_meta: &fs::Metadata) -> Result<()> {
    let id = crate::platform::windows_handle_identity(file)?;
    ensure!(
        !id.is_directory()
            && !crate::platform::is_windows_reparse_point(id.file_attributes)
            && !crate::platform::dataless_win_attributes(id.file_attributes),
        "unsafe Gemma asset handle"
    );
    let opened = file.metadata()?;
    ensure!(
        WinAssetMetadata::from_metadata(&opened)?
            == WinAssetMetadata::from_metadata(expected_meta)?,
        "Gemma asset changed while opening"
    );
    Ok(())
}

#[cfg(windows)]
fn read_win_verifications(path: &Path) -> Result<WinVerifications> {
    let meta = check_win_regular_file(path)?;
    ensure!(
        meta.len() <= MAX_CACHE_BYTES,
        "oversized Gemma verification cache"
    );
    let file = crate::platform::open_no_recall(path)?;
    ensure_win_opened_file_safe(&file, &meta)?;
    let mut bytes = Vec::new();
    file.take(MAX_CACHE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_CACHE_BYTES,
        "oversized Gemma verification cache"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(windows)]
fn write_win_verifications(home: &Path, path: &Path, cache: &WinVerifications) -> Result<()> {
    if let Ok(existing) = fs::symlink_metadata(path) {
        ensure!(
            existing.is_file()
                && !existing.file_type().is_symlink()
                && !crate::platform::is_windows_reparse_point(existing.file_attributes()),
            "unsafe Gemma verification cache target"
        );
    }
    let mut nonce = [0_u8; 8];
    win_random_bytes(&mut nonce)?;
    let temporary = home.join(format!(
        "{VERIFICATION_CACHE}.{:016x}.tmp",
        u64::from_ne_bytes(nonce)
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer(file, cache)?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(windows)]
fn win_asset(
    path: &Path,
    expected: &Asset,
    verify: bool,
    cache: &mut WinVerifications,
) -> Result<bool> {
    let meta = check_win_regular_file(path)?;
    ensure!(
        meta.len() == expected.size,
        "invalid Gemma asset size: {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    if !verify {
        return Ok(false);
    }
    let metadata = WinAssetMetadata::from_metadata(&meta)?;
    let canonical = fs::canonicalize(path)?;
    if canonical
        .to_str()
        .and_then(|key| cache.get(key))
        .is_some_and(|cached| cached.metadata == metadata && cached.sha256 == expected.sha256)
    {
        return Ok(false);
    }
    let mut file = crate::platform::open_no_recall(path)?;
    ensure_win_opened_file_safe(&file, &meta)?;
    let digest = sha256_file(&mut file)?;
    ensure!(
        digest == expected.sha256,
        "Gemma asset failed SHA-256 verification: {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    ensure!(
        metadata == WinAssetMetadata::from_metadata(&file.metadata()?)?,
        "Gemma asset changed during SHA-256 verification"
    );
    if let Some(key) = canonical.to_str() {
        cache.insert(
            key.into(),
            WinVerification {
                metadata,
                sha256: expected.sha256.clone(),
            },
        );
    }
    Ok(true)
}

#[cfg(windows)]
fn win_random_bytes(buffer: &mut [u8]) -> Result<()> {
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    let len = u32::try_from(buffer.len()).context("random buffer size overflow")?;
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    ensure!(status == 0, "BCryptGenRandom failed ({status:#x})");
    Ok(())
}

#[cfg(windows)]
fn probe_vulkan_dll() -> bool {
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(
            lp_lib_file_name: *const u16,
            h_file: *mut c_void,
            dw_flags: u32,
        ) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }
    let wide: Vec<u16> = OsStr::new("vulkan-1.dll")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        false
    } else {
        unsafe { FreeLibrary(module) };
        true
    }
}

#[cfg(windows)]
fn apply_windows_runtime_env(command: &mut Command, runtime: &Path) {
    for name in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "ComSpec",
        "ProgramData",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "VK_ICD_FILENAMES",
        "VK_DRIVER_FILES",
        "VK_LAYER_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut path_entries = vec![runtime.to_path_buf()];
    if let Some(sys_root) = std::env::var_os("SystemRoot") {
        let root = PathBuf::from(sys_root);
        path_entries.push(root.join("System32"));
        path_entries.push(root);
    }
    if let Ok(joined) = std::env::join_paths(path_entries) {
        command.env("PATH", joined);
    }
}

#[cfg(windows)]
struct JobHandle(isize);

#[cfg(windows)]
impl JobHandle {
    fn assign_child(child: &Child) -> Result<Self> {
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectBasicLimitInformation {
            per_process_user_time_limit: i64,
            per_job_user_time_limit: i64,
            limit_flags: u32,
            minimum_working_set_size: usize,
            maximum_working_set_size: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
        }

        #[repr(C)]
        #[derive(Default)]
        struct IoCounters {
            read_operation_count: u64,
            write_operation_count: u64,
            other_operation_count: u64,
            read_transfer_count: u64,
            write_transfer_count: u64,
            other_transfer_count: u64,
        }

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectExtendedLimitInformation {
            basic_limit_information: JobObjectBasicLimitInformation,
            io_info: IoCounters,
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory_used: usize,
            peak_job_memory_used: usize,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateJobObjectW(
                lp_job_attributes: *const c_void,
                lp_name: *const u16,
            ) -> *mut c_void;
            fn SetInformationJobObject(
                h_job: *mut c_void,
                job_object_information_class: i32,
                lp_job_object_information: *const c_void,
                cb_job_object_information_length: u32,
            ) -> i32;
            fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        }

        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        ensure!(!handle.is_null(), "CreateJobObjectW failed");
        let job = Self(handle as isize);
        let mut info = JobObjectExtendedLimitInformation::default();
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set_ok = unsafe {
            SetInformationJobObject(
                handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&raw const info).cast(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        ensure!(set_ok != 0, "SetInformationJobObject failed");
        let assign_ok = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle().cast()) };
        ensure!(assign_ok != 0, "AssignProcessToJobObject failed");
        Ok(job)
    }
}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CloseHandle(h_object: *mut c_void) -> i32;
        }
        if self.0 != 0 {
            unsafe { CloseHandle(std::ptr::without_provenance_mut(self.0 as usize)) };
        }
    }
}

#[cfg(any(unix, windows, test))]
fn sha256_file(reader: &mut impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => hasher.update(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error).context("verify Gemma SHA-256"),
        }
    }
    Ok(hasher.finalize_hex())
}

#[cfg(any(unix, windows, test))]
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    len_bytes: u64,
}

#[cfg(any(unix, windows, test))]
impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::INIT,
            buffer: [0; 64],
            buffered: 0,
            len_bytes: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.len_bytes = self.len_bytes.wrapping_add(input.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(input.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&input[..take]);
            self.buffered += take;
            input = &input[take..];
            if self.buffered == 64 {
                Self::compress(&mut self.state, &self.buffer);
                self.buffered = 0;
            }
        }
        while input.len() >= 64 {
            let (block, rest) = input.split_at(64);
            Self::compress(&mut self.state, block.try_into().expect("64-byte block"));
            input = rest;
        }
        if !input.is_empty() {
            self.buffer[..input.len()].copy_from_slice(input);
            self.buffered = input.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = (u128::from(self.len_bytes) << 3) as u64;
        self.buffer[self.buffered] = 0x80;
        self.buffered += 1;
        if self.buffered > 56 {
            self.buffer[self.buffered..64].fill(0);
            Self::compress(&mut self.state, &self.buffer);
            self.buffered = 0;
        }
        self.buffer[self.buffered..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.state, &self.buffer);
        self.state
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for (i, word) in w[..16].iter_mut().enumerate() {
            let off = i * 4;
            *word =
                u32::from_be_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (&word, &k) in w.iter().zip(&Self::K) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k)
                .wrapping_add(word);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

enum WorkerTransport {
    #[cfg(unix)]
    Unix {
        socket: PathBuf,
        pool: http_pool::HttpPool<UnixStream>,
    },
    #[cfg(any(windows, test))]
    Tcp {
        addr: SocketAddr,
        pool: http_pool::HttpPool<TcpStream>,
    },
}

pub(crate) struct GemmaWorker {
    #[cfg(unix)]
    owner: Option<Child>,
    #[cfg(unix)]
    private: Option<PathBuf>,
    #[cfg(windows)]
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<JobHandle>,
    transport: WorkerTransport,
    backend: GemmaBackend,
    key: String,
}

impl GemmaWorker {
    #[allow(dead_code)]
    pub(crate) fn backend(&self) -> GemmaBackend {
        self.backend
    }
    #[cfg(test)]
    fn pool_idle_len(&self) -> usize {
        match &self.transport {
            #[cfg(unix)]
            WorkerTransport::Unix { pool, .. } => pool.idle_len(),
            #[cfg(any(windows, test))]
            WorkerTransport::Tcp { pool, .. } => pool.idle_len(),
        }
    }
    pub(crate) fn encode(&mut self, role: Role, text: &str) -> Result<Vec<f32>> {
        if !encodable(text) {
            return Err(Unencodable.into());
        }
        let input = match role {
            Role::Query => format!("task: search result | query: {text}"),
            Role::Passage => format!("title: none | text: {text}"),
        };
        self.encode_input(serde_json::json!(input), ENCODE_TIMEOUT)
    }

    pub(crate) fn encode_image(&mut self, bytes: &[u8]) -> Result<Vec<f32>> {
        self.encode_image_ref(bytes)
    }

    fn encode_image_ref(&self, bytes: &[u8]) -> Result<Vec<f32>> {
        ensure!(
            bytes.len() as u64 <= IMAGE_MAX_BYTES,
            "image exceeds the input size limit"
        );
        let mime = if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else {
            "image/png"
        };
        let url = format!("data:{mime};base64,{}", image_base64(bytes));
        self.encode_input(
            serde_json::json!({"content":[{"type":"image_url","image_url":{"url":url}}]}),
            IMAGE_TIMEOUT,
        )
    }

    /// Encodes up to `IMAGE_CONCURRENCY` images concurrently while preserving input order.
    pub(crate) fn encode_images(
        &self,
        images: &[&[u8]],
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<Option<Vec<f32>>>> {
        if images.is_empty() {
            return Ok(Vec::new());
        }
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(vec![None; images.len()]);
        }
        let next = AtomicUsize::new(0);
        let first_error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let results: Mutex<Vec<Option<Vec<f32>>>> = Mutex::new(vec![None; images.len()]);
        let workers = images.len().min(IMAGE_CONCURRENCY);
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                            break;
                        }
                        if first_error
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .is_some()
                        {
                            break;
                        }
                        let idx = next.fetch_add(1, Ordering::AcqRel);
                        if idx >= images.len() {
                            break;
                        }
                        match self.encode_image_ref(images[idx]) {
                            Ok(vector) => {
                                results.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                    Some(vector);
                            }
                            Err(error) => {
                                let mut latch =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if latch.is_none() {
                                    *latch = Some(error);
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });
        if let Some(error) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return Err(error);
        }
        Ok(results.into_inner().unwrap_or_else(|e| e.into_inner()))
    }

    /// Encodes passages in batched requests across up to `PARALLEL_SLOTS`
    /// concurrent connections. `None` marks an unencodable passage; `Err` is a
    /// hard runtime failure.
    pub(crate) fn encode_passages(&mut self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
        http_pool::encode_passages_concurrent(
            texts,
            PASSAGE_BATCH,
            PASSAGE_BATCH_BYTES,
            PARALLEL_SLOTS,
            encodable,
            |slice| {
                let inputs: Vec<String> = slice
                    .iter()
                    .map(|text| format!("title: none | text: {text}"))
                    .collect();
                let timeout = ENCODE_TIMEOUT + Duration::from_secs(2) * slice.len() as u32;
                self.embed(serde_json::json!(inputs), slice.len(), timeout)
            },
        )
    }

    fn encode_input(&self, input: serde_json::Value, timeout: Duration) -> Result<Vec<f32>> {
        Ok(self
            .embed(serde_json::json!([input]), 1, timeout)?
            .swap_remove(0))
    }

    fn embed(
        &self,
        inputs: serde_json::Value,
        count: usize,
        timeout: Duration,
    ) -> Result<Vec<Vec<f32>>> {
        let payload = serde_json::to_vec(&serde_json::json!({"input":inputs}))?;
        let (status, body) =
            self.request("POST /v1/embeddings", &payload, Instant::now() + timeout)?;
        let contains = |needle: &[u8]| body.windows(needle.len()).any(|s| s == needle);
        if (status == 400 && (contains(b"truncated") || contains(b"context")))
            || (status == 500 && contains(b"too large to process"))
        {
            return Err(Unencodable.into());
        }
        ensure!(
            status == 200,
            "Gemma inference failed (local HTTP {status})"
        );
        #[derive(Deserialize)]
        struct Response {
            data: Vec<Embedding>,
        }
        #[derive(Deserialize)]
        struct Embedding {
            embedding: Vec<f32>,
            index: usize,
        }
        let Response { data } =
            serde_json::from_slice(&body).context("invalid Gemma embedding reply")?;
        ensure!(
            data.len() == count,
            "Gemma returned a mismatched embedding count"
        );
        let mut vectors = vec![None; count];
        for row in data {
            let length: f32 = row.embedding.iter().map(|x| x * x).sum();
            ensure!(
                row.embedding.len() == DIMENSIONS && (length - 1.0).abs() < 0.01,
                "Gemma returned an invalid 768-dimensional normalized vector"
            );
            let slot = vectors
                .get_mut(row.index)
                .filter(|slot| slot.is_none())
                .context("Gemma returned an invalid embedding index")?;
            *slot = Some(row.embedding);
        }
        // Every slot is filled: `count` rows each claimed a distinct index below `count`.
        Ok(vectors.into_iter().flatten().collect())
    }

    pub(crate) fn probe(&mut self) -> Result<()> {
        let docs = [
            self.encode(
                Role::Passage,
                "Orient the solar panel toward the midday sun.",
            )?,
            self.encode(Role::Passage, "给闹钟换上新的电池以后重新调准时间。")?,
        ];
        for (index, query) in [
            "怎样摆放太阳能板才能让它朝着正午阳光？",
            "How do I get the clock to run after its battery died?",
        ]
        .into_iter()
        .enumerate()
        {
            let vector = self.encode(Role::Query, query)?;
            let score = |document: &[f32]| {
                document
                    .iter()
                    .zip(&vector)
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
            };
            ensure!(
                score(&docs[index]) - score(&docs[1 - index]) > 0.05,
                "Gemma failed the local bilingual retrieval check"
            );
        }
        Ok(())
    }

    #[cfg(any(unix, windows, test))]
    fn request(&self, route: &str, payload: &[u8], deadline: Instant) -> Result<(u16, Vec<u8>)> {
        let mut request = Vec::with_capacity(256 + payload.len());
        write!(
            request,
            "{route} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nConnection: keep-alive\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.key,
            payload.len()
        )?;
        request.extend_from_slice(payload);
        match &self.transport {
            #[cfg(unix)]
            WorkerTransport::Unix { socket, pool } => http_pool::send_request(
                pool,
                |_dl| UnixStream::connect(socket).map_err(Into::into),
                &request,
                deadline,
                &RESPONSE_LIMITS,
            ),
            #[cfg(any(windows, test))]
            WorkerTransport::Tcp { addr, pool } => http_pool::send_request(
                pool,
                |dl| {
                    let stream = TcpStream::connect_timeout(addr, remaining(dl)?)?;
                    let _ = stream.set_nodelay(true);
                    Ok(stream)
                },
                &request,
                deadline,
                &RESPONSE_LIMITS,
            ),
        }
    }

    #[cfg(not(any(unix, windows, test)))]
    fn request(&self, _route: &str, _payload: &[u8], _deadline: Instant) -> Result<(u16, Vec<u8>)> {
        bail!("Gemma requires macOS or Windows")
    }
}

#[cfg(unix)]
impl http_pool::HttpStream for UnixStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        UnixStream::set_read_timeout(self, timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        UnixStream::set_write_timeout(self, timeout)
    }

    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read(buf)
    }

    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write(buf)
    }
}

#[cfg(any(windows, test))]
impl http_pool::HttpStream for TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_write_timeout(self, timeout)
    }

    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read(buf)
    }

    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write(buf)
    }
}

fn encodable(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_PASSAGE_BYTES
}

fn image_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as usize;
        let b = chunk.get(1).copied().unwrap_or(0) as usize;
        let c = chunk.get(2).copied().unwrap_or(0) as usize;
        encoded.push(ALPHABET[a >> 2] as char);
        encoded.push(ALPHABET[((a & 3) << 4) | (b >> 4)] as char);
        encoded.push(if chunk.len() >= 2 {
            ALPHABET[((b & 15) << 2) | (c >> 6)] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() == 3 {
            ALPHABET[c & 63] as char
        } else {
            '='
        });
    }
    encoded
}

#[cfg(any(windows, test))]
fn remaining(deadline: Instant) -> io::Result<Duration> {
    let time = deadline.saturating_duration_since(Instant::now());
    if time.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Gemma inference deadline elapsed",
        ))
    } else {
        Ok(time)
    }
}

#[cfg(any(unix, windows))]
impl Drop for GemmaWorker {
    fn drop(&mut self) {
        match &self.transport {
            #[cfg(unix)]
            WorkerTransport::Unix { pool, .. } => pool.clear(),
            #[cfg(any(windows, test))]
            WorkerTransport::Tcp { pool, .. } => pool.clear(),
        }
        #[cfg(unix)]
        {
            if let Some(mut owner) = self.owner.take() {
                drop(owner.stdin.take());
                let deadline = Instant::now() + Duration::from_secs(2);
                while matches!(owner.try_wait(), Ok(None)) {
                    if Instant::now() >= deadline {
                        // The group leader is still our unreaped child. Killing the
                        // group also covers a stalled supervisor before its EXIT trap.
                        unsafe { libc::kill(-(owner.id() as libc::pid_t), libc::SIGKILL) };
                        let _ = owner.wait();
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            match &self.transport {
                WorkerTransport::Unix { socket, .. } => {
                    let _ = fs::remove_file(socket);
                }
                #[cfg(any(windows, test))]
                WorkerTransport::Tcp { .. } => {}
            }
            if let Some(private) = &self.private {
                let _ = fs::remove_dir(private);
            }
        }
        #[cfg(windows)]
        {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            drop(self.job.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::fs::FileTimes;
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    #[test]
    fn verification_cache_survives_fresh_models_and_invalidates_on_metadata_or_digest_change() {
        let home = std::env::temp_dir().join(format!("lumen-gemma-digest-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&home).unwrap();
        DirBuilder::new()
            .mode(0o700)
            .create(home.join("runtime"))
            .unwrap();
        let path = home.join(MODEL_FILE);
        let projector = home.join("projector.gguf");
        fs::write(&path, b"abc").unwrap();
        fs::write(&projector, b"abc").unwrap();
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let expected = || Asset {
            size: 3,
            sha256: sha256.into(),
        };
        let mut manifest = Manifest {
            model: expected(),
            image_projector: expected(),
            runtime: BTreeMap::new(),
            macos_x86_64: Some(ArchRuntime {
                runtime: BTreeMap::new(),
            }),
        };
        let check = |manifest: &Manifest, verify, projector: Option<&Path>| {
            GemmaModel::installed(Some(&home))
                .unwrap()
                .check_assets(manifest, verify, projector)
        };
        let cache = home.join(VERIFICATION_CACHE);
        assert_eq!(check(&manifest, false, None).unwrap(), 0);
        assert!(!cache.exists());
        assert_eq!(check(&manifest, true, None).unwrap(), 1);
        assert_eq!(fs::metadata(&cache).unwrap().mode() & 0o777, 0o600);
        assert_eq!(check(&manifest, true, Some(&projector)).unwrap(), 1);
        assert_eq!(check(&manifest, true, Some(&projector)).unwrap(), 0);
        assert_eq!(check(&manifest, true, None).unwrap(), 0);

        // An unsafe cache is a miss. Publishing a fresh cache must not follow
        // a symlink or modify its target, even if it contains valid entries.
        let target = home.join("moved-cache");
        fs::rename(&cache, &target).unwrap();
        let contents = fs::read(&target).unwrap();
        std::os::unix::fs::symlink(&target, &cache).unwrap();
        assert_eq!(check(&manifest, true, Some(&projector)).unwrap(), 2);
        assert_eq!(fs::read(&target).unwrap(), contents);
        assert!(fs::symlink_metadata(&cache).unwrap().is_file());

        manifest.model.sha256 = "0".repeat(64);
        assert!(
            check(&manifest, true, None)
                .unwrap_err()
                .to_string()
                .contains("failed SHA-256")
        );
        manifest.model = expected();
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let mtime: SystemTime = UNIX_EPOCH + Duration::new(1_700_000_000, 123456789);
        file.set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
        assert_eq!(check(&manifest, true, None).unwrap(), 1);
        assert_eq!(check(&manifest, true, None).unwrap(), 0);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(check(&manifest, true, None).unwrap(), 1);
        // This case exercises a ctime change with the same inode, size and
        // restored mtime. Linux may timestamp both writes in one coarse tick.
        // Establish the precondition on the actual filesystem clock first.
        #[cfg(target_os = "linux")]
        let previous = {
            let previous = file.metadata().unwrap();
            let start = std::time::Instant::now();
            loop {
                let mut now = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                // SAFETY: clock_gettime writes to the live timespec above.
                assert_eq!(
                    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME_COARSE, &mut now) },
                    0
                );
                if (now.tv_sec, now.tv_nsec) > (previous.ctime(), previous.ctime_nsec()) {
                    break previous;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(1),
                    "Linux coarse clock stalled"
                );
                thread::yield_now();
            }
        };
        (&file).write_all(b"bad").unwrap();
        file.set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
        #[cfg(target_os = "linux")]
        {
            let current = file.metadata().unwrap();
            assert_ne!(
                (previous.ctime(), previous.ctime_nsec()),
                (current.ctime(), current.ctime_nsec())
            );
        }
        assert!(
            check(&manifest, true, None)
                .unwrap_err()
                .to_string()
                .contains("failed SHA-256")
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn pure_rust_sha256_matches_nist_vectors_and_streaming_chunks() {
        let digest = |bytes: &[u8]| {
            let mut hasher = Sha256::new();
            hasher.update(bytes);
            hasher.finalize_hex()
        };
        assert_eq!(
            digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Multi-block (>64 bytes) NIST vector fed in uneven chunks and via File.
        let multi = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        let expected_multi = "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1";
        let mut streamed = Sha256::new();
        for chunk in multi.chunks(7) {
            streamed.update(chunk);
        }
        assert_eq!(streamed.finalize_hex(), expected_multi);

        let dir = std::env::temp_dir().join(format!("lumen-sha256-stream-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let big_path = dir.join("multi-buffer.bin");
        let big_bytes = vec![b'a'; 150_000];
        fs::write(&big_path, &big_bytes).unwrap();
        let mut file = File::open(&big_path).unwrap();
        assert_eq!(sha256_file(&mut file).unwrap(), digest(&big_bytes));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_gemma_directory_allows_external_ssd_while_blocking_world_writable_or_symlink_files()
     {
        let root = std::env::temp_dir().join(format!("lumen-gemma-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ssd = root.join("external-ssd/Gemma2");
        let runtime = ssd.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::set_permissions(&ssd, fs::Permissions::from_mode(0o775)).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o775)).unwrap();
        fs::write(ssd.join(MODEL_FILE), b"abc").unwrap();
        let linked_home = root.join("Library/Gemma2");
        fs::create_dir_all(linked_home.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&ssd, &linked_home).unwrap();

        let expected = Asset {
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let manifest = Manifest {
            model: expected,
            image_projector: Asset {
                size: 3,
                sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            },
            runtime: BTreeMap::new(),
            macos_x86_64: Some(ArchRuntime {
                runtime: BTreeMap::new(),
            }),
        };
        let model = GemmaModel::installed(Some(&linked_home)).unwrap();
        assert_eq!(model.check_assets(&manifest, true, None).unwrap(), 1);
        assert_eq!(model.check_assets(&manifest, true, None).unwrap(), 0);

        // World-writable directory is still rejected.
        fs::set_permissions(&ssd, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(
            model
                .check_assets(&manifest, false, None)
                .unwrap_err()
                .to_string()
                .contains("world-writable")
        );
        fs::set_permissions(&ssd, fs::Permissions::from_mode(0o755)).unwrap();

        // Group-writable files under standard Linux/WSL umask 0002 are accepted, while
        // world-writable files remain rejected.
        fs::set_permissions(ssd.join(MODEL_FILE), fs::Permissions::from_mode(0o664)).unwrap();
        assert_eq!(model.check_assets(&manifest, false, None).unwrap(), 0);
        fs::set_permissions(ssd.join(MODEL_FILE), fs::Permissions::from_mode(0o666)).unwrap();
        assert!(model.check_assets(&manifest, false, None).is_err());
        fs::set_permissions(ssd.join(MODEL_FILE), fs::Permissions::from_mode(0o644)).unwrap();

        // Individual model files must still be non-symlink regular files (O_NOFOLLOW).
        let target_model = root.join("elsewhere.gguf");
        fs::rename(ssd.join(MODEL_FILE), &target_model).unwrap();
        std::os::unix::fs::symlink(&target_model, ssd.join(MODEL_FILE)).unwrap();
        assert!(model.check_assets(&manifest, true, None).is_err());

        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    type Reply = fn(&[String]) -> (u16, String);

    struct CapturedRequest {
        request_line: String,
        authorization: Option<String>,
        inputs: Vec<serde_json::Value>,
    }

    fn read_http_request<S: Read>(stream: &mut S) -> CapturedRequest {
        let mut request = Vec::new();
        let mut buffer = [0; 8192];
        let (headers, body) = loop {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0, "unexpected EOF before complete HTTP request");
            request.extend_from_slice(&buffer[..count]);
            let Some(end) = request.windows(4).position(|b| b == b"\r\n\r\n") else {
                continue;
            };
            let headers = std::str::from_utf8(&request[..end]).unwrap().to_owned();
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("Content-Length")
                        .then_some(value.trim())
                })
                .unwrap()
                .parse()
                .unwrap();
            if request.len() >= end + 4 + length {
                break (headers, request[end + 4..end + 4 + length].to_vec());
            }
        };
        let mut lines = headers.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_owned();
        let authorization = lines.find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("Authorization")
                .then(|| value.trim().to_owned())
        });
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let inputs = serde_json::from_value(json["input"].clone()).unwrap();
        CapturedRequest {
            request_line,
            authorization,
            inputs,
        }
    }

    fn write_http_reply<S: Write>(stream: &mut S, status: u16, reply: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        );
    }

    // Serves llama.cpp-shaped `/v1/embeddings` replies on a private Unix socket
    // and records the number of inputs in every request.
    #[cfg(unix)]
    fn stub_worker(name: &str, reply: Reply) -> (GemmaWorker, std::sync::mpsc::Receiver<usize>) {
        use std::os::unix::net::UnixListener;
        let private = worker_directory(&format!("stub-{}-{name}", std::process::id())).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (sizes, received) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let captured = read_http_request(&mut stream);
                let inputs: Vec<String> = captured
                    .inputs
                    .into_iter()
                    .map(|value| serde_json::from_value(value).unwrap())
                    .collect();
                let _ = sizes.send(inputs.len());
                let (status, reply) = reply(&inputs);
                write_http_reply(&mut stream, status, &reply);
            }
        });
        let worker = GemmaWorker {
            owner: None,
            private: Some(private),
            transport: WorkerTransport::Unix {
                socket,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::Metal,
            key: "test".into(),
        };
        (worker, received)
    }

    #[cfg(unix)]
    fn stub_image_server<F>(name: &str, reply: F) -> GemmaWorker
    where
        F: Fn(&[serde_json::Value]) -> (u16, String) + Send + Sync + 'static,
    {
        use std::os::unix::net::UnixListener;
        let private = worker_directory(&format!("stub-{}-{name}", std::process::id())).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let reply = std::sync::Arc::new(reply);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let reply = reply.clone();
                thread::spawn(move || {
                    let captured = read_http_request(&mut stream);
                    let (status, body) = reply(&captured.inputs);
                    write_http_reply(&mut stream, status, &body);
                });
            }
        });
        GemmaWorker {
            owner: None,
            private: Some(private),
            transport: WorkerTransport::Unix {
                socket,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::Metal,
            key: "test".into(),
        }
    }

    fn stub_tcp_worker<F>(key: &str, reply: F) -> GemmaWorker
    where
        F: Fn(&CapturedRequest) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let reply = std::sync::Arc::new(reply);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let reply = reply.clone();
                thread::spawn(move || {
                    let captured = read_http_request(&mut stream);
                    let (status, body) = reply(&captured);
                    write_http_reply(&mut stream, status, &body);
                });
            }
        });
        GemmaWorker {
            #[cfg(unix)]
            owner: None,
            #[cfg(unix)]
            private: None,
            #[cfg(windows)]
            child: None,
            #[cfg(windows)]
            job: None,
            transport: WorkerTransport::Tcp {
                addr,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::CpuAvx2,
            key: key.into(),
        }
    }

    // Input `t<k> ...` embeds as the unit vector on axis k.
    fn one_hot(input: &str) -> Vec<f32> {
        let text = input.strip_prefix("title: none | text: t").unwrap();
        let axis: usize = text.split(' ').next().unwrap().parse().unwrap();
        let mut vector = vec![0.0; DIMENSIONS];
        vector[axis] = 1.0;
        vector
    }

    fn rows(inputs: &[String], index: impl Fn(usize) -> usize) -> String {
        let data: Vec<_> = inputs
            .iter()
            .enumerate()
            .rev()
            .map(|(i, input)| serde_json::json!({"index": index(i), "embedding": one_hot(input)}))
            .collect();
        serde_json::json!({ "data": data }).to_string()
    }

    #[cfg(unix)]
    #[test]
    fn batched_passages_map_reply_indices_and_bisect_around_unencodable_inputs() {
        let (mut worker, sizes) = stub_worker("batch", |inputs| {
            if inputs.iter().any(|input| input.ends_with("BAD")) {
                return (
                    400,
                    r#"{"error":{"message":"input exceeds the context size"}}"#.into(),
                );
            }
            (200, rows(inputs, |i| i))
        });
        let long = "x".repeat(MAX_PASSAGE_BYTES + 1);
        let texts: Vec<String> = (0..20)
            .map(|k| match k {
                3 => "  ".into(),
                5 => long.clone(),
                7 => "t7 BAD".into(),
                _ => format!("t{k}"),
            })
            .collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let vectors = worker.encode_passages(&refs).unwrap();
        assert_eq!(vectors.len(), 20);
        for (k, vector) in vectors.iter().enumerate() {
            if [3, 5, 7].contains(&k) {
                assert!(vector.is_none(), "item {k} must be skipped");
            } else {
                let vector = vector.as_ref().unwrap();
                assert_eq!(vector[k], 1.0, "item {k} must keep its own vector");
            }
        }
        // 18 locally valid passages: the 16-item sub-batch bisects down to the
        // one rejected passage while the 2 remaining passages run concurrently
        // on the second slot.
        let sent: Vec<usize> = sizes.try_iter().collect();
        let mut has_expected_bisect = false;
        for (idx, &size) in sent.iter().enumerate() {
            if size == 2 {
                let mut rest = sent.clone();
                rest.remove(idx);
                if rest == [16, 8, 4, 4, 2, 1, 1, 2, 8] {
                    has_expected_bisect = true;
                    break;
                }
            }
        }
        assert!(
            has_expected_bisect,
            "expected [16, 8, 4, 4, 2, 1, 1, 2, 8] plus concurrent [2], got {sent:?}"
        );

        // Requests stay below the UTF-8 byte budget (24_000 bytes).
        let padded: Vec<String> = (0..4)
            .map(|k| format!("t{k} {}", "y".repeat(8050)))
            .collect();
        let refs: Vec<&str> = padded.iter().map(String::as_str).collect();
        let vectors = worker.encode_passages(&refs).unwrap();
        assert!((0..4).all(|k| vectors[k].as_ref().unwrap()[k] == 1.0));
        assert_eq!(sizes.try_iter().collect::<Vec<_>>(), [2, 2]);

        // Single-item callers keep the prior contract.
        assert_eq!(worker.encode(Role::Passage, "t9").unwrap()[9], 1.0);
        assert!(
            worker
                .encode(Role::Passage, "t1 BAD")
                .unwrap_err()
                .is::<Unencodable>()
        );
    }

    #[cfg(unix)]
    #[test]
    fn batched_passages_reject_duplicate_indices_and_server_failures() {
        let (mut worker, _) = stub_worker("index", |inputs| (200, rows(inputs, |_| 0)));
        let error = worker.encode_passages(&["t1", "t2"]).unwrap_err();
        assert!(!error.is::<Unencodable>());
        assert!(error.to_string().contains("index"), "{error}");

        let (mut worker, _) = stub_worker("failure", |_| (500, "{}".into()));
        let error = worker.encode_passages(&["t1", "t2"]).unwrap_err();
        assert!(!error.is::<Unencodable>());

        // Non-causal physical-batch overflow returns HTTP 500 "too large to process";
        // classify it as Unencodable so bisect skips only the oversized chunk.
        let (mut worker, _) = stub_worker("ubatch-overflow", |inputs| {
            if inputs.iter().any(|input| input.ends_with("HUGE")) {
                return (
                    500,
                    r#"{"error":{"message":"input (1882 tokens) is too large to process. increase the physical batch size (current batch size: 1024)"}}"#.into(),
                );
            }
            (200, rows(inputs, |i| i))
        });
        let vectors = worker.encode_passages(&["t1", "t2 HUGE", "t3"]).unwrap();
        assert_eq!(vectors.len(), 3);
        assert_eq!(vectors[0].as_ref().unwrap()[1], 1.0);
        assert!(vectors[1].is_none());
        assert_eq!(vectors[2].as_ref().unwrap()[3], 1.0);
        assert!(
            worker
                .encode(Role::Passage, "t2 HUGE")
                .unwrap_err()
                .is::<Unencodable>()
        );
    }

    fn axis_reply(axis: usize) -> String {
        let mut vector = vec![0.0_f32; DIMENSIONS];
        vector[axis] = 1.0;
        serde_json::json!({"data":[{"index":0,"embedding":vector}]}).to_string()
    }

    #[test]
    fn server_args_sets_lean_runtime_flags_and_clamps_threads() {
        let flag = |args: &[OsString], name: &str| -> String {
            let pos = args.iter().position(|a| a == name).unwrap();
            args[pos + 1].to_string_lossy().into_owned()
        };
        let text = server_args(
            Path::new("/tmp/model.gguf"),
            None,
            Path::new("/tmp/w.sock"),
            10,
            false,
        );
        assert!(!text.iter().any(|a| a == "--mmproj"));
        assert_eq!(flag(&text, "--model"), "/tmp/model.gguf");
        assert_eq!(flag(&text, "--host"), "/tmp/w.sock");
        assert!(text.iter().any(|a| a == "--offline"));
        assert!(text.iter().any(|a| a == "--embedding"));
        assert_eq!(flag(&text, "--embd-normalize"), "2");
        assert!(text.iter().any(|a| a == "--no-ui"));
        assert_eq!(flag(&text, "--cache-ram"), "0");
        assert_eq!(flag(&text, "--poll"), "0");
        assert_eq!(flag(&text, "--batch-size"), "4096");
        assert_eq!(flag(&text, "--ubatch-size"), "2048");
        assert!(
            flag(&text, "--ubatch-size").parse::<usize>().unwrap() >= SLOT_CONTEXT,
            "non-causal EmbeddingGemma requires --ubatch-size >= SLOT_CONTEXT"
        );
        assert_eq!(
            flag(&text, "--gpu-layers"),
            if cfg!(target_arch = "x86_64") {
                "0"
            } else {
                "99"
            }
        );
        assert_eq!(flag(&text, "--parallel"), "2");
        assert_eq!(flag(&text, "--ctx-size"), "4096");
        assert_eq!(flag(&text, "--threads"), "2");
        assert_eq!(flag(&text, "--threads-batch"), "5");

        let vision_high = server_args(
            Path::new("/tmp/model.gguf"),
            Some(Path::new("/tmp/mmproj.gguf")),
            Path::new("/tmp/w.sock"),
            24,
            false,
        );
        assert_eq!(flag(&vision_high, "--mmproj"), "/tmp/mmproj.gguf");
        assert_eq!(flag(&vision_high, "--threads"), "4");
        assert_eq!(flag(&vision_high, "--threads-batch"), "6");

        let low_cpu = server_args(
            Path::new("/tmp/model.gguf"),
            None,
            Path::new("/tmp/w.sock"),
            2,
            false,
        );
        assert_eq!(flag(&low_cpu, "--threads"), "2");
        assert_eq!(flag(&low_cpu, "--threads-batch"), "2");

        // Battery / Low Power Mode collapses llama-server to 1 slot, 2048 ctx, 2 threads.
        assert_eq!(server_concurrency(16, false), (PARALLEL_SLOTS, 4, 6));
        assert_eq!(server_concurrency(10, false), (PARALLEL_SLOTS, 2, 5));
        assert_eq!(server_concurrency(2, false), (PARALLEL_SLOTS, 2, 2));
        assert_eq!(server_concurrency(24, true), (1, 2, 2));
        assert_eq!(server_concurrency(2, true), (1, 2, 2));

        let battery_args = server_args(
            Path::new("/tmp/model.gguf"),
            Some(Path::new("/tmp/mmproj.gguf")),
            Path::new("/tmp/w.sock"),
            24,
            true,
        );
        assert_eq!(flag(&battery_args, "--parallel"), "1");
        assert_eq!(flag(&battery_args, "--ctx-size"), "2048");
        assert_eq!(flag(&battery_args, "--threads"), "2");
        assert_eq!(flag(&battery_args, "--threads-batch"), "2");
    }

    #[test]
    fn macos_arch_manifest_and_backend_select_metal_on_arm64_and_cpu_on_x86_64() {
        let flag = |args: &[OsString], name: &str| -> String {
            let pos = args.iter().position(|a| a == name).unwrap();
            args[pos + 1].to_string_lossy().into_owned()
        };
        assert_eq!(
            macos_backend_and_gpu_layers(false),
            (GemmaBackend::Metal, 99)
        );
        assert_eq!(
            macos_backend_and_gpu_layers(true),
            (GemmaBackend::CpuAvx2, 0)
        );
        let arm_args = server_args_with_gpu_layers(
            Path::new("/tmp/model.gguf"),
            None,
            Path::new("/tmp/w.sock"),
            macos_backend_and_gpu_layers(false).1,
            8,
            false,
        );
        let x64_args = server_args_with_gpu_layers(
            Path::new("/tmp/model.gguf"),
            None,
            Path::new("/tmp/w.sock"),
            macos_backend_and_gpu_layers(true).1,
            8,
            false,
        );
        assert_eq!(flag(&arm_args, "--gpu-layers"), "99");
        assert_eq!(flag(&x64_args, "--gpu-layers"), "0");

        #[cfg(unix)]
        {
            let manifest = embedded_manifest();
            let arm_rt = manifest.macos_runtime_for_arch(false).unwrap();
            let x64_rt = manifest.macos_runtime_for_arch(true).unwrap();
            assert_eq!(arm_rt.len(), 12);
            assert!(arm_rt.contains_key("libggml-metal.0.dylib"));
            assert_eq!(x64_rt.len(), 11);
            assert!(!x64_rt.contains_key("libggml-metal.0.dylib"));
            assert!(x64_rt.contains_key("llama-server"));
            assert!(x64_rt.contains_key("libggml-blas.0.dylib"));
            assert!(x64_rt.contains_key("libggml-cpu.0.dylib"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn encode_image_sniffs_jpeg_and_png_data_uris() {
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen_server = seen.clone();
        let mut worker = stub_image_server("img-sniff", move |inputs| {
            let url = inputs[0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap()
                .to_owned();
            seen_server.lock().unwrap().push(url);
            (200, axis_reply(3))
        });
        let jpeg = b"\xff\xd8\xff\xe0hello-jpeg";
        let png = b"\x89PNG\r\n\x1a\nhello-png";
        assert_eq!(worker.encode_image(jpeg).unwrap()[3], 1.0);
        assert_eq!(worker.encode_image(png).unwrap()[3], 1.0);
        let urls = seen.lock().unwrap();
        assert_eq!(
            urls[0],
            format!("data:image/jpeg;base64,{}", image_base64(jpeg))
        );
        assert_eq!(
            urls[1],
            format!("data:image/png;base64,{}", image_base64(png))
        );
    }

    #[cfg(unix)]
    #[test]
    fn encode_images_preserves_order_and_honors_mid_batch_stop_and_errors() {
        let payloads: Vec<Vec<u8>> = (0..5)
            .map(|i| {
                let mut bytes = if i % 2 == 0 {
                    b"\xff\xd8\xff\xe0".to_vec()
                } else {
                    b"\x89PNG\r\n\x1a\n".to_vec()
                };
                bytes.push(i as u8);
                bytes
            })
            .collect();
        let expected_urls: Vec<String> = payloads
            .iter()
            .map(|bytes| {
                let mime = if bytes.starts_with(b"\xff\xd8\xff") {
                    "image/jpeg"
                } else {
                    "image/png"
                };
                format!("data:{mime};base64,{}", image_base64(bytes))
            })
            .collect();
        let expected_map = expected_urls.clone();
        let worker = stub_image_server("img-order", move |inputs| {
            let url = inputs[0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap();
            let axis = expected_map.iter().position(|u| u == url).unwrap();
            if axis % 2 == 0 {
                // Force out-of-order completion between the two worker slots.
                thread::sleep(Duration::from_millis(15));
            }
            (200, axis_reply(axis))
        });
        assert!(worker.encode_images(&[], None).unwrap().is_empty());
        let refs: Vec<&[u8]> = payloads.iter().map(Vec::as_slice).collect();
        let vectors = worker.encode_images(&refs, None).unwrap();
        assert_eq!(vectors.len(), 5);
        for (i, vec_opt) in vectors.into_iter().enumerate() {
            assert_eq!(vec_opt.unwrap()[i], 1.0, "slot {i} must keep index order");
        }

        // Pre-set stop skips all work without hitting the socket.
        let already_stopped = AtomicBool::new(true);
        let skipped = worker
            .encode_images(&refs[..3], Some(&already_stopped))
            .unwrap();
        assert!(skipped.iter().all(Option::is_none));

        // Mid-batch stop leaves unstarted trailing slots None.
        let six: Vec<Vec<u8>> = (0..6).map(|i| vec![0xff, 0xd8, 0xff, i as u8]).collect();
        let six_urls: Vec<String> = six
            .iter()
            .map(|b| format!("data:image/jpeg;base64,{}", image_base64(b)))
            .collect();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_server = stop.clone();
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let calls_server = calls.clone();
        let stop_worker = stub_image_server("img-stop", move |inputs| {
            let url = inputs[0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap();
            let axis = six_urls.iter().position(|u| u == url).unwrap();
            if calls_server.fetch_add(1, Ordering::AcqRel) == 0 {
                stop_server.store(true, Ordering::Release);
            }
            thread::sleep(Duration::from_millis(10));
            (200, axis_reply(axis))
        });
        let six_refs: Vec<&[u8]> = six.iter().map(Vec::as_slice).collect();
        let stopped = stop_worker.encode_images(&six_refs, Some(&stop)).unwrap();
        let completed = stopped.iter().take_while(|v| v.is_some()).count();
        assert!((1..=IMAGE_CONCURRENCY).contains(&completed));
        for (i, slot) in stopped.iter().enumerate() {
            if i < completed {
                assert_eq!(slot.as_ref().unwrap()[i], 1.0);
            } else {
                assert!(slot.is_none(), "unstarted slot {i} must remain None");
            }
        }

        // Server error propagates cleanly out of worker threads.
        let fail_url = format!("data:image/jpeg;base64,{}", image_base64(&six[2]));
        let err_worker = stub_image_server("img-err", move |inputs| {
            let url = inputs[0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap();
            if url == fail_url {
                (500, "{}".into())
            } else {
                (200, axis_reply(0))
            }
        });
        assert!(err_worker.encode_images(&six_refs[..4], None).is_err());
    }

    #[test]
    fn platform_default_gemma_home_resolves_localappdata_and_home() {
        assert_eq!(
            windows_default_home_from(Some(OsStr::new("C:\\Users\\demo\\AppData\\Local")), None),
            Some(
                PathBuf::from("C:\\Users\\demo\\AppData\\Local")
                    .join("Lumen")
                    .join("Gemma2")
            )
        );
        assert_eq!(
            windows_default_home_from(None, Some(OsStr::new("C:\\Users\\demo"))),
            Some(
                PathBuf::from("C:\\Users\\demo")
                    .join("AppData")
                    .join("Local")
                    .join("Lumen")
                    .join("Gemma2")
            )
        );
        assert_eq!(windows_default_home_from(None, None), None);
        assert_eq!(
            macos_default_home_from(Some(OsStr::new("/Users/demo"))),
            Some(PathBuf::from(
                "/Users/demo/Library/Application Support/Lumen/Gemma2"
            ))
        );
        assert_eq!(macos_default_home_from(None), None);
    }

    fn try_read_http_input<S: Read>(stream: &mut S) -> Option<Vec<serde_json::Value>> {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(stream);
        let mut req_line = String::new();
        if reader.read_line(&mut req_line).ok()? == 0 {
            return None;
        }
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0_u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).ok()?;
        }
        let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
        serde_json::from_value(json["input"].clone()).ok()
    }

    #[cfg(unix)]
    #[test]
    fn keep_alive_pool_reuses_unix_socket_and_retries_stale_socket_once() {
        use std::os::unix::net::UnixListener;
        use std::sync::{Arc, mpsc};

        // 1. Keep-Alive reuse across multiple requests on one Unix socket.
        let private = worker_directory(&format!("ka-{}", std::process::id())).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let requests_srv = requests.clone();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            while let Some(values) = try_read_http_input(&mut stream) {
                requests_srv.fetch_add(1, Ordering::AcqRel);
                let inputs: Vec<String> = values
                    .into_iter()
                    .map(|v| serde_json::from_value(v).unwrap())
                    .collect();
                let reply = rows(&inputs, |i| i);
                write_http_reply(&mut stream, 200, &reply);
            }
        });

        let mut worker = GemmaWorker {
            owner: None,
            private: Some(private),
            transport: WorkerTransport::Unix {
                socket,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::Metal,
            key: "test".into(),
        };
        assert_eq!(worker.encode(Role::Passage, "t1").unwrap()[1], 1.0);
        assert_eq!(
            worker.encode_passages(&["t2", "t3"]).unwrap()[1]
                .as_ref()
                .unwrap()[3],
            1.0
        );
        assert_eq!(worker.encode(Role::Passage, "t4").unwrap()[4], 1.0);
        assert_eq!(accepts.load(Ordering::Acquire), 1);
        assert_eq!(requests.load(Ordering::Acquire), 3);
        assert_eq!(worker.pool_idle_len(), 1);
        drop(worker);
        server.join().unwrap();

        // 2. Stale pooled socket closed before request 2 retries once; Connection: close is not pooled.
        let private2 = worker_directory(&format!("stale-{}", std::process::id())).unwrap();
        let socket2 = private2.join("worker.sock");
        let listener2 = UnixListener::bind(&socket2).unwrap();
        let stale_accepts = Arc::new(AtomicUsize::new(0));
        let stale_accepts_srv = stale_accepts.clone();
        let (dropped_tx, dropped_rx) = mpsc::channel();

        let server2 = thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = listener2.accept().unwrap();
                stale_accepts_srv.fetch_add(1, Ordering::AcqRel);
                let values = try_read_http_input(&mut stream).unwrap();
                let inputs: Vec<String> = values
                    .into_iter()
                    .map(|v| serde_json::from_value(v).unwrap())
                    .collect();
                let body = rows(&inputs, |i| i);
                if idx == 1 {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                } else {
                    write_http_reply(&mut stream, 200, &body);
                }
                drop(stream);
                if idx == 0 {
                    let _ = dropped_tx.send(());
                }
            }
        });

        let mut worker2 = GemmaWorker {
            owner: None,
            private: Some(private2),
            transport: WorkerTransport::Unix {
                socket: socket2,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::Metal,
            key: "test".into(),
        };
        assert_eq!(worker2.encode(Role::Passage, "t1").unwrap()[1], 1.0);
        assert_eq!(worker2.pool_idle_len(), 1);
        dropped_rx.recv().unwrap();
        // Retries stale pooled stream once and respects Connection: close on reply 2.
        assert_eq!(worker2.encode(Role::Passage, "t2").unwrap()[2], 1.0);
        assert_eq!(worker2.pool_idle_len(), 0);
        assert_eq!(worker2.encode(Role::Passage, "t3").unwrap()[3], 1.0);
        assert_eq!(stale_accepts.load(Ordering::Acquire), 3);
        drop(worker2);
        server2.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dual_slot_concurrent_encode_passages_overlaps_and_preserves_order_and_bisect() {
        use std::os::unix::net::UnixListener;
        use std::sync::{Arc, Condvar};

        let private = worker_directory(&format!("dual-{}", std::process::id())).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let accepts = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let pair = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
        let accepts_srv = accepts.clone();
        let stop_srv = stop.clone();
        let pair_srv = pair.clone();

        let server = thread::spawn(move || {
            let mut handlers = Vec::new();
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        accepts_srv.fetch_add(1, Ordering::AcqRel);
                        let pair_conn = pair_srv.clone();
                        handlers.push(thread::spawn(move || {
                            while let Some(values) = try_read_http_input(&mut stream) {
                                let inputs: Vec<String> = values
                                    .into_iter()
                                    .map(|v| serde_json::from_value(v).unwrap())
                                    .collect();
                                if inputs.len() >= 15 {
                                    let (lock, cvar) = &*pair_conn;
                                    let mut state = lock.lock().unwrap();
                                    state.0 += 1;
                                    if state.0 >= 2 {
                                        state.1 = true;
                                        cvar.notify_all();
                                    } else {
                                        let (guard, _) = cvar
                                            .wait_timeout_while(
                                                state,
                                                Duration::from_secs(2),
                                                |s| !s.1,
                                            )
                                            .unwrap();
                                        drop(guard);
                                    }
                                }
                                let (status, body) = if inputs.iter().any(|s| s.ends_with("BAD")) {
                                    (
                                        400,
                                        r#"{"error":{"message":"input exceeds the context size"}}"#
                                            .to_owned(),
                                    )
                                } else if inputs.iter().any(|s| s.ends_with("HUGE")) {
                                    (
                                        500,
                                        r#"{"error":{"message":"input is too large to process"}}"#
                                            .to_owned(),
                                    )
                                } else {
                                    (200, rows(&inputs, |i| i))
                                };
                                write_http_reply(&mut stream, status, &body);
                            }
                        }));
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for h in handlers {
                let _ = h.join();
            }
        });

        let mut worker = GemmaWorker {
            owner: None,
            private: Some(private),
            transport: WorkerTransport::Unix {
                socket,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::Metal,
            key: "test".into(),
        };
        let texts: Vec<String> = (0..32)
            .map(|k| match k {
                4 => "   ".into(),
                9 => "t9 HUGE".into(),
                21 => "t21 BAD".into(),
                _ => format!("t{k}"),
            })
            .collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let vectors = worker.encode_passages(&refs).unwrap();

        assert!(
            pair.0.lock().unwrap().1,
            "expected dual-slot concurrent execution"
        );
        assert_eq!(accepts.load(Ordering::Acquire), 2);
        assert_eq!(worker.pool_idle_len(), 2);
        assert_eq!(vectors.len(), 32);
        for (k, vec_opt) in vectors.iter().enumerate() {
            if [4, 9, 21].contains(&k) {
                assert!(vec_opt.is_none(), "slot {k} must be skipped");
            } else {
                assert_eq!(vec_opt.as_ref().unwrap()[k], 1.0, "slot {k} out of order");
            }
        }

        drop(worker);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn tcp_worker_sends_bearer_auth_embeddings_and_bisects_unencodable_batches() {
        let seen = std::sync::Arc::new(Mutex::new(Vec::<(String, Option<String>, usize)>::new()));
        let seen_server = seen.clone();
        let mut worker = stub_tcp_worker("secret-win-key", move |req| {
            assert_eq!(req.request_line, "POST /v1/embeddings HTTP/1.1");
            assert_eq!(req.authorization.as_deref(), Some("Bearer secret-win-key"));
            let inputs: Vec<String> = req
                .inputs
                .iter()
                .map(|value| serde_json::from_value(value.clone()).unwrap())
                .collect();
            seen_server.lock().unwrap().push((
                req.request_line.clone(),
                req.authorization.clone(),
                inputs.len(),
            ));
            if inputs.iter().any(|input| input.ends_with("BAD")) {
                return (
                    400,
                    r#"{"error":{"message":"input exceeds the context size"}}"#.into(),
                );
            }
            (200, rows(&inputs, |i| i))
        });
        assert_eq!(worker.backend(), GemmaBackend::CpuAvx2);
        let vectors = worker.encode_passages(&["t0", "t1 BAD", "t2"]).unwrap();
        assert_eq!(vectors.len(), 3);
        assert_eq!(vectors[0].as_ref().unwrap()[0], 1.0);
        assert!(vectors[1].is_none());
        assert_eq!(vectors[2].as_ref().unwrap()[2], 1.0);
        let counts: Vec<usize> = seen.lock().unwrap().iter().map(|entry| entry.2).collect();
        assert_eq!(counts, [3, 1, 2, 1, 1]);
    }

    #[test]
    fn tcp_worker_encodes_image_base64_payloads() {
        let seen_urls = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen_server = seen_urls.clone();
        let mut worker = stub_tcp_worker("img-key", move |req| {
            assert_eq!(req.request_line, "POST /v1/embeddings HTTP/1.1");
            assert_eq!(req.authorization.as_deref(), Some("Bearer img-key"));
            let url = req.inputs[0]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap()
                .to_owned();
            seen_server.lock().unwrap().push(url);
            (200, axis_reply(4))
        });
        let jpeg = b"\xff\xd8\xff\xe0win-jpeg";
        let png = b"\x89PNG\r\n\x1a\nwin-png";
        assert_eq!(worker.encode_image(jpeg).unwrap()[4], 1.0);
        assert_eq!(worker.encode_image(png).unwrap()[4], 1.0);
        let urls = seen_urls.lock().unwrap();
        assert_eq!(
            urls[0],
            format!("data:image/jpeg;base64,{}", image_base64(jpeg))
        );
        assert_eq!(
            urls[1],
            format!("data:image/png;base64,{}", image_base64(png))
        );
    }

    #[test]
    fn windows_server_args_sets_loopback_tcp_and_gpu_layers_flags() {
        let flag = |args: &[OsString], name: &str| -> String {
            let pos = args.iter().position(|a| a == name).unwrap();
            args[pos + 1].to_string_lossy().into_owned()
        };
        let vulkan = windows_server_args(
            Path::new("C:\\Gemma\\model.gguf"),
            Some(Path::new("C:\\Gemma\\mmproj.gguf")),
            48123,
            99,
            16,
            false,
        );
        assert_eq!(flag(&vulkan, "--host"), "127.0.0.1");
        assert_eq!(flag(&vulkan, "--port"), "48123");
        assert_eq!(flag(&vulkan, "--gpu-layers"), "99");
        assert_eq!(flag(&vulkan, "--mmproj"), "C:\\Gemma\\mmproj.gguf");
        assert_eq!(flag(&vulkan, "--parallel"), "2");
        assert_eq!(flag(&vulkan, "--ctx-size"), "4096");
        assert_eq!(flag(&vulkan, "--threads"), "4");
        assert_eq!(flag(&vulkan, "--threads-batch"), "6");

        let cpu = windows_server_args(Path::new("C:\\Gemma\\model.gguf"), None, 50001, 0, 4, false);
        assert!(!cpu.iter().any(|a| a == "--mmproj"));
        assert_eq!(flag(&cpu, "--port"), "50001");
        assert_eq!(flag(&cpu, "--gpu-layers"), "0");

        let battery_win = windows_server_args(
            Path::new("C:\\Gemma\\model.gguf"),
            None,
            50002,
            99,
            16,
            true,
        );
        assert_eq!(flag(&battery_win, "--parallel"), "1");
        assert_eq!(flag(&battery_win, "--ctx-size"), "2048");
        assert_eq!(flag(&battery_win, "--threads"), "2");
        assert_eq!(flag(&battery_win, "--threads-batch"), "2");
    }

    #[test]
    fn install_status_reports_manifest_constants_and_file_presence() {
        let home = std::env::temp_dir().join(format!("lumen-gemma-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("runtime")).unwrap();
        let model = GemmaModel::installed(Some(&home)).unwrap();
        assert_eq!(model.home(), crate::absolute(&home).unwrap());
        let empty = model.install_status();
        assert!(!empty.has_model);
        assert!(!empty.has_projector);
        assert!(!empty.has_runtime);
        assert_eq!(empty.expected_model_bytes, 309_855_456);
        assert_eq!(
            empty.expected_model_sha256,
            "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135"
        );
        assert_eq!(empty.expected_projector_bytes, 554_821_056);
        assert_eq!(
            empty.expected_projector_sha256,
            "0531309472a6bc6f4b146c3736eee7795ec9db1903c25490d3c937490cef6dd8"
        );

        #[cfg(windows)]
        let runtime_bin = home.join("runtime").join("llama-server.exe");
        #[cfg(not(windows))]
        let runtime_bin = home.join("runtime").join("llama-server");
        fs::write(&runtime_bin, b"stub").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&runtime_bin, fs::Permissions::from_mode(0o755)).unwrap();
        let with_runtime = model.install_status();
        assert!(with_runtime.has_runtime);
        assert!(!with_runtime.has_model);
        fs::remove_dir_all(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_verification_cache_and_runtime_manifest_checks() {
        let home =
            std::env::temp_dir().join(format!("lumen-gemma-win-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let runtime = home.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let model_path = home.join(MODEL_FILE);
        let projector_path = home.join("projector.gguf");
        let exe_path = runtime.join("llama-server.exe");
        fs::write(&model_path, b"abc").unwrap();
        fs::write(&projector_path, b"abc").unwrap();
        fs::write(&exe_path, b"exe").unwrap();
        let sha_abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let manifest = Manifest {
            model: Asset {
                size: 3,
                sha256: sha_abc.into(),
            },
            image_projector: Asset {
                size: 3,
                sha256: sha_abc.into(),
            },
            runtime: BTreeMap::new(),
            macos_x86_64: None,
        };
        let model = GemmaModel::installed(Some(&home)).unwrap();
        assert_eq!(
            model.check_assets_windows(&manifest, false, None).unwrap(),
            0
        );
        assert_eq!(
            model.check_assets_windows(&manifest, true, None).unwrap(),
            1
        );
        assert_eq!(
            model.check_assets_windows(&manifest, true, None).unwrap(),
            0
        );
        assert_eq!(
            model
                .check_assets_windows(&manifest, true, Some(&projector_path))
                .unwrap(),
            1
        );
        assert_eq!(
            model
                .check_assets_windows(&manifest, true, Some(&projector_path))
                .unwrap(),
            0
        );

        let exe_sha = {
            let mut h = Sha256::new();
            h.update(b"exe");
            h.finalize_hex()
        };
        let rt_manifest = runtime.join("runtime-manifest.json");
        fs::write(
            &rt_manifest,
            serde_json::json!({
                "llama-server.exe": { "size": 3, "sha256": exe_sha }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            model.check_assets_windows(&manifest, true, None).unwrap(),
            1
        );
        assert_eq!(
            model.check_assets_windows(&manifest, true, None).unwrap(),
            0
        );

        fs::write(
            &rt_manifest,
            serde_json::json!({
                "../escape.dll": { "size": 3, "sha256": exe_sha }
            })
            .to_string(),
        )
        .unwrap();
        assert!(model.check_assets_windows(&manifest, true, None).is_err());

        fs::remove_file(&rt_manifest).unwrap();
        let symlink_target = home.join("symlink-target.gguf");
        fs::write(&symlink_target, b"abc").unwrap();
        let symlink_model = home.join("symlink-model.gguf");
        if std::os::windows::fs::symlink_file(&symlink_target, &symlink_model).is_ok() {
            let mut cache = WinVerifications::new();
            assert!(win_asset(&symlink_model, &manifest.model, true, &mut cache).is_err());
        }
        fs::write(&model_path, b"bad").unwrap();
        assert!(model.check_assets_windows(&manifest, true, None).is_err());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn tcp_worker_keep_alive_reuses_persistent_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = std::sync::Arc::new(AtomicUsize::new(0));
        let requests = std::sync::Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let requests_srv = requests.clone();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            while let Some(values) = try_read_http_input(&mut stream) {
                requests_srv.fetch_add(1, Ordering::AcqRel);
                let inputs: Vec<String> = values
                    .into_iter()
                    .map(|v| serde_json::from_value(v).unwrap())
                    .collect();
                let reply = rows(&inputs, |i| i);
                write_http_reply(&mut stream, 200, &reply);
            }
        });

        let mut worker = GemmaWorker {
            #[cfg(unix)]
            owner: None,
            #[cfg(unix)]
            private: None,
            #[cfg(windows)]
            child: None,
            #[cfg(windows)]
            job: None,
            transport: WorkerTransport::Tcp {
                addr,
                pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
            },
            backend: GemmaBackend::CpuAvx2,
            key: "tcp-ka-key".into(),
        };
        assert_eq!(worker.encode(Role::Passage, "t1").unwrap()[1], 1.0);
        assert_eq!(
            worker.encode_passages(&["t2", "t3"]).unwrap()[1]
                .as_ref()
                .unwrap()[3],
            1.0
        );
        assert_eq!(worker.encode(Role::Passage, "t4").unwrap()[4], 1.0);
        assert_eq!(accepts.load(Ordering::Acquire), 1);
        assert_eq!(requests.load(Ordering::Acquire), 3);
        assert_eq!(worker.pool_idle_len(), 1);
        drop(worker);
        server.join().unwrap();
    }

    #[test]
    fn stderr_tail_collector_bounds_output_and_redacts_startup_errors() {
        let mut big = "A".repeat(STDERR_TAIL_LIMIT * 2);
        big.push_str(
            "\ndyld: failed loading /Users/alice/Gemma2/libggml.dylib with Bearer tok_987654321\n",
        );
        let collector = StderrTailCollector::spawn(io::Cursor::new(big.into_bytes()));
        let raw = collector.snapshot(Duration::from_secs(1)).unwrap();
        assert!(raw.len() <= STDERR_TAIL_LIMIT);
        assert!(raw.contains("libggml.dylib"));

        let err = record_and_format_startup_failure("gemma startup failed", Some(raw));
        let msg = err.to_string();
        assert!(msg.contains("gemma startup failed"));
        assert!(msg.contains("libggml.dylib"));
        assert!(!msg.contains("alice"));
        assert!(!msg.contains("tok_987654321"));

        let stored = last_runtime_stderr_excerpt().unwrap();
        assert!(stored.contains("<HOME>/Gemma2/libggml.dylib"));
        assert!(stored.contains("Bearer <REDACTED>"));
        set_last_runtime_stderr_excerpt(None);
        assert!(last_runtime_stderr_excerpt().is_none());
    }
}
