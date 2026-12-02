//! Owns a pinned llama.cpp child over a private Unix socket.
use crate::{
    model::{Role, Unencodable},
    semantic::http_pool,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
#[cfg(unix)]
use serde::Serialize;
#[cfg(unix)]
use std::{
    collections::BTreeMap,
    fs::{DirBuilder, OpenOptions},
    io::Write,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(any(unix, test))]
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
};

pub const DIMENSIONS: usize = 768;
pub const ID: &str = "gemma2/text/q8_0/b11457/retrieval-v1/768/l2/2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135";
#[cfg(unix)]
const MODEL_FILE: &str = "embeddinggemma-2-Q8_0.gguf";
const PROJECTOR_FILE: &str = "mmproj-embeddinggemma-2-Q8_0.gguf";
#[cfg(unix)]
const VERIFICATION_CACHE: &str = ".verified-assets-v1.json";
#[cfg(unix)]
const MAX_CACHE_BYTES: u64 = 64 * 1024;
// Sixteen 768-dimensional JSON vectors stay well below this reply limit.
#[cfg(unix)]
const MAX_FRAME: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const RESPONSE_LIMITS: http_pool::ResponseLimits = http_pool::ResponseLimits {
    label: "Gemma",
    max_headers: 64 * 1024,
    max_body: MAX_FRAME,
    max_chunk_line: 4096,
    max_trailers: 16 * 1024,
    reject_redirects: true,
};
#[cfg(unix)]
const START_TIMEOUT: Duration = Duration::from_secs(15);
const ENCODE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_PASSAGE_BYTES: usize = 8192;
/// Passages sent per `POST /v1/embeddings` request.
pub(crate) const PASSAGE_BATCH: usize = 16;
const PASSAGE_BATCH_BYTES: usize = 24_000;
pub(crate) const PARALLEL_SLOTS: usize = 2;
#[cfg(any(unix, test))]
const SLOT_CONTEXT: usize = 2048;
pub(crate) const IMAGE_MAX_BYTES: u64 = 2 * 1024 * 1024;
const IMAGE_TIMEOUT: Duration = Duration::from_secs(12);
const IMAGE_CONCURRENCY: usize = 2;

#[cfg(unix)]
#[derive(Deserialize)]
struct Asset {
    size: u64,
    sha256: String,
}

#[cfg(unix)]
#[derive(Deserialize)]
struct Manifest {
    model: Asset,
    image_projector: Asset,
    runtime: BTreeMap<String, Asset>,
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

    pub fn inspect(&self, verify: bool) -> Result<()> {
        if verify {
            let mut worker = self.start()?;
            return worker.probe();
        }
        self.assets(false, None)
    }

    fn assets(&self, verify: bool, projector: Option<&Path>) -> Result<()> {
        ensure!(
            cfg!(all(target_os = "macos", target_arch = "aarch64")),
            "Gemma requires Apple Silicon macOS"
        );
        #[cfg(unix)]
        {
            let manifest: Manifest =
                serde_json::from_str(include_str!("../scripts/gemma-assets.json"))?;
            self.check_assets(&manifest, verify, projector)?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = (verify, projector);
            unreachable!("Gemma requires Apple Silicon macOS")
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
        for (name, expected) in &manifest.runtime {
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
        fs::symlink_metadata(self.home.join(PROJECTOR_FILE)).is_ok_and(|meta| meta.is_file())
    }

    pub(crate) fn start(&self) -> Result<GemmaWorker> {
        self.start_profile(None)
    }

    pub(crate) fn start_images(&self, projector: &Path) -> Result<GemmaWorker> {
        self.start_profile(Some(crate::absolute(projector)?))
    }

    #[cfg(unix)]
    fn start_profile(&self, projector: Option<PathBuf>) -> Result<GemmaWorker> {
        self.assets(true, projector.as_deref())?;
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
        let private = PathBuf::from(format!("/private/tmp/lumen-gemma-{address}"));
        DirBuilder::new().mode(0o700).create(&private)?;
        let socket = private.join("worker.sock");
        let mut worker = GemmaWorker {
            owner: None,
            private,
            socket,
            key,
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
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
        let cpus = thread::available_parallelism().map_or(4, |n| n.get());
        let model = self.home.join(MODEL_FILE);
        let args = server_args(&model, projector.as_deref(), &worker.socket, cpus);
        let mut command = Command::new("/bin/sh");
        let child = command
            .arg("-c")
            .arg(supervise)
            .arg("lumen-gemma-owner")
            .arg(&worker.private)
            .arg(self.home.join("runtime/llama-server"))
            .args(args)
            // Give the supervisor and runtime a group entirely owned by this worker.
            .process_group(0)
            .current_dir(&worker.private)
            .env_clear()
            .env("LLAMA_API_KEY", &worker.key)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("launch verified Gemma runtime")?;
        worker.owner = Some(child);
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            let health_deadline = deadline.min(Instant::now() + Duration::from_millis(200));
            if let Ok((200, _)) = worker.request("GET /health", &[], health_deadline) {
                return Ok(worker);
            }
            thread::sleep(Duration::from_millis(20));
        }
        bail!("verified Gemma runtime did not become healthy before the startup deadline")
    }

    #[cfg(not(unix))]
    fn start_profile(&self, _projector: Option<PathBuf>) -> Result<GemmaWorker> {
        bail!("Gemma requires Apple Silicon macOS")
    }
}

#[cfg(any(unix, test))]
fn server_args(
    model: &Path,
    projector: Option<&Path>,
    socket: &Path,
    cpus: usize,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--model".into(), model.as_os_str().to_owned()];
    if let Some(projector) = projector {
        args.push("--mmproj".into());
        args.push(projector.as_os_str().to_owned());
    }
    args.extend([
        "--host".into(),
        socket.as_os_str().to_owned(),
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
        "99".into(),
        // llama-server splits the context across slots; 2 slots x 2048 keeps Metal scratch buffers lean.
        "--parallel".into(),
        PARALLEL_SLOTS.to_string().into(),
        "--ctx-size".into(),
        (PARALLEL_SLOTS * SLOT_CONTEXT).to_string().into(),
        "--threads".into(),
        (cpus / 4).clamp(2, 4).to_string().into(),
        "--threads-batch".into(),
        (cpus / 2).clamp(2, 6).to_string().into(),
    ]);
    args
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
        meta.is_file() && meta.len() == expected.size && meta.permissions().mode() & 0o022 == 0,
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

#[cfg(any(unix, test))]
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

#[cfg(any(unix, test))]
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    len_bytes: u64,
}

#[cfg(any(unix, test))]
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

pub(crate) struct GemmaWorker {
    #[cfg(unix)]
    owner: Option<Child>,
    #[cfg(unix)]
    private: PathBuf,
    #[cfg(unix)]
    socket: PathBuf,
    #[cfg(unix)]
    key: String,
    #[cfg(unix)]
    pool: http_pool::HttpPool<UnixStream>,
}

impl GemmaWorker {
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

    #[cfg(unix)]
    fn request(&self, route: &str, payload: &[u8], deadline: Instant) -> Result<(u16, Vec<u8>)> {
        let mut request = Vec::with_capacity(256 + payload.len());
        write!(
            request,
            "{route} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nConnection: keep-alive\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.key,
            payload.len()
        )?;
        request.extend_from_slice(payload);
        http_pool::send_request(
            &self.pool,
            |_dl| UnixStream::connect(&self.socket).map_err(Into::into),
            &request,
            deadline,
            &RESPONSE_LIMITS,
        )
    }

    #[cfg(not(unix))]
    fn request(&self, _route: &str, _payload: &[u8], _deadline: Instant) -> Result<(u16, Vec<u8>)> {
        bail!("Gemma requires Apple Silicon macOS")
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

#[cfg(unix)]
impl Drop for GemmaWorker {
    fn drop(&mut self) {
        self.pool.clear();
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
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_dir(&self.private);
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
        (&file).write_all(b"bad").unwrap();
        file.set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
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

        // Individual model files must still be non-symlink regular files (O_NOFOLLOW).
        let target_model = root.join("elsewhere.gguf");
        fs::rename(ssd.join(MODEL_FILE), &target_model).unwrap();
        std::os::unix::fs::symlink(&target_model, ssd.join(MODEL_FILE)).unwrap();
        assert!(model.check_assets(&manifest, true, None).is_err());

        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    type Reply = fn(&[String]) -> (u16, String);

    #[cfg(unix)]
    fn read_http_input(stream: &mut UnixStream) -> Vec<serde_json::Value> {
        let mut request = Vec::new();
        let mut buffer = [0; 8192];
        let body = loop {
            let count = stream.read(&mut buffer).unwrap();
            request.extend_from_slice(&buffer[..count]);
            let Some(end) = request.windows(4).position(|b| b == b"\r\n\r\n") else {
                continue;
            };
            let headers = std::str::from_utf8(&request[..end]).unwrap();
            let length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            if request.len() >= end + 4 + length {
                break request[end + 4..end + 4 + length].to_vec();
            }
        };
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        serde_json::from_value(json["input"].clone()).unwrap()
    }

    #[cfg(unix)]
    fn write_http_reply(stream: &mut UnixStream, status: u16, reply: &str) {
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
        let private = PathBuf::from(format!(
            "/private/tmp/lumen-gemma-stub-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&private);
        DirBuilder::new().mode(0o700).create(&private).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (sizes, received) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let values = read_http_input(&mut stream);
                let inputs: Vec<String> = values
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
            private,
            socket,
            key: "test".into(),
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        };
        (worker, received)
    }

    #[cfg(unix)]
    fn stub_image_server<F>(name: &str, reply: F) -> GemmaWorker
    where
        F: Fn(&[serde_json::Value]) -> (u16, String) + Send + Sync + 'static,
    {
        use std::os::unix::net::UnixListener;
        let private = PathBuf::from(format!(
            "/private/tmp/lumen-gemma-stub-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&private);
        DirBuilder::new().mode(0o700).create(&private).unwrap();
        let socket = private.join("worker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let reply = std::sync::Arc::new(reply);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let reply = reply.clone();
                thread::spawn(move || {
                    let inputs = read_http_input(&mut stream);
                    let (status, body) = reply(&inputs);
                    write_http_reply(&mut stream, status, &body);
                });
            }
        });
        GemmaWorker {
            owner: None,
            private,
            socket,
            key: "test".into(),
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        }
    }

    // Input `t<k> ...` embeds as the unit vector on axis k.
    #[cfg(unix)]
    fn one_hot(input: &str) -> Vec<f32> {
        let text = input.strip_prefix("title: none | text: t").unwrap();
        let axis: usize = text.split(' ').next().unwrap().parse().unwrap();
        let mut vector = vec![0.0; DIMENSIONS];
        vector[axis] = 1.0;
        vector
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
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
        assert_eq!(flag(&text, "--gpu-layers"), "99");
        assert_eq!(flag(&text, "--parallel"), "2");
        assert_eq!(flag(&text, "--ctx-size"), "4096");
        assert_eq!(flag(&text, "--threads"), "2");
        assert_eq!(flag(&text, "--threads-batch"), "5");

        let vision_high = server_args(
            Path::new("/tmp/model.gguf"),
            Some(Path::new("/tmp/mmproj.gguf")),
            Path::new("/tmp/w.sock"),
            24,
        );
        assert_eq!(flag(&vision_high, "--mmproj"), "/tmp/mmproj.gguf");
        assert_eq!(flag(&vision_high, "--threads"), "4");
        assert_eq!(flag(&vision_high, "--threads-batch"), "6");

        let low_cpu = server_args(
            Path::new("/tmp/model.gguf"),
            None,
            Path::new("/tmp/w.sock"),
            2,
        );
        assert_eq!(flag(&low_cpu, "--threads"), "2");
        assert_eq!(flag(&low_cpu, "--threads-batch"), "2");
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

    #[cfg(unix)]
    fn try_read_http_input(stream: &mut UnixStream) -> Option<Vec<serde_json::Value>> {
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
        let private = PathBuf::from(format!(
            "/private/tmp/lumen-gemma-ka-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&private);
        DirBuilder::new().mode(0o700).create(&private).unwrap();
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
            private: private.clone(),
            socket: socket.clone(),
            key: "test".into(),
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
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
        assert_eq!(worker.pool.idle_len(), 1);
        drop(worker);
        server.join().unwrap();

        // 2. Stale pooled socket closed before request 2 retries once; Connection: close is not pooled.
        let private2 = PathBuf::from(format!(
            "/private/tmp/lumen-gemma-stale-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&private2);
        DirBuilder::new().mode(0o700).create(&private2).unwrap();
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
            private: private2,
            socket: socket2,
            key: "test".into(),
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        };
        assert_eq!(worker2.encode(Role::Passage, "t1").unwrap()[1], 1.0);
        assert_eq!(worker2.pool.idle_len(), 1);
        dropped_rx.recv().unwrap();
        // Retries stale pooled stream once and respects Connection: close on reply 2.
        assert_eq!(worker2.encode(Role::Passage, "t2").unwrap()[2], 1.0);
        assert_eq!(worker2.pool.idle_len(), 0);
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

        let private = PathBuf::from(format!(
            "/private/tmp/lumen-gemma-dual-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&private);
        DirBuilder::new().mode(0o700).create(&private).unwrap();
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
            private,
            socket,
            key: "test".into(),
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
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
        assert_eq!(worker.pool.idle_len(), 2);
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
}
