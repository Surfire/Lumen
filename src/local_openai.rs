//! Local (strict loopback or opt-in private LAN) OpenAI-compatible text embedding client (pure std).
use crate::{model::Unencodable, semantic::http_pool};
use anyhow::{Context, Result, bail, ensure};
use lumen_net::{
    LocalHttpPolicy, is_local_or_private_lan_ip, parse_local_http_with_policy,
    validate_local_http_syntax,
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::{
    ffi::CString,
    fs,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Component, Path},
};
use std::{
    fmt,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    time::{Duration, Instant},
};

const API_KEY_ENV: &str = "LUMEN_EMBEDDING_API_KEY";
const RESPONSE_LIMITS: http_pool::ResponseLimits = http_pool::ResponseLimits {
    label: "local OpenAI",
    max_headers: 64 * 1024,
    max_body: 32 * 1024 * 1024,
    max_chunk_line: 4096,
    max_trailers: 16 * 1024,
    reject_redirects: true,
};
const MAX_PASSAGE_BYTES: usize = 8192;
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const BATCH_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_ATTEMPT_CAP: Duration = Duration::from_secs(5);
const MULTI_ADDR_CONNECT_CAP: Duration = Duration::from_millis(300);
pub(crate) const PASSAGE_BATCH: usize = 16;
const PASSAGE_BATCH_BYTES: usize = 24_000;
pub(crate) const PARALLEL_SLOTS: usize = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalOpenAiConfig {
    pub url: String,
    pub model: String,
    /// Opt-in flag allowing plaintext `http://` endpoints on private LANs and Tailscale
    /// (RFC 1918 IPv4, Tailscale CGNAT `100.64.0.0/10`, IPv6 ULA `fc00::/7` / `fd7a:115c:a1e0::/48`,
    /// `.local` mDNS, or `*.ts.net` Tailscale MagicDNS).
    #[serde(default)]
    pub allow_lan_http: bool,
}

impl LocalOpenAiConfig {
    pub fn new(url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            model: model.into(),
            allow_lan_http: false,
        }
    }

    pub fn with_allow_lan_http(mut self, allow: bool) -> Self {
        self.allow_lan_http = allow;
        self
    }

    pub const fn local_http_policy(&self) -> LocalHttpPolicy {
        LocalHttpPolicy::from_allow_lan(self.allow_lan_http)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidatedEndpoint {
    Http {
        host: String,
        addrs: Vec<SocketAddr>,
        base_path: String,
    },
    Unix {
        socket_path: PathBuf,
        base_path: String,
    },
}

impl ValidatedEndpoint {
    fn base_path(&self) -> &str {
        match self {
            Self::Http { base_path, .. } | Self::Unix { base_path, .. } => base_path,
        }
    }

    fn route(&self, leaf: &str) -> String {
        let base = self.base_path();
        if base == "/v1" || base.ends_with("/v1") {
            format!("{base}/{leaf}")
        } else {
            format!("{base}/v1/{leaf}")
        }
    }

    fn host_header(&self) -> String {
        match self {
            Self::Http { host, addrs, .. } => {
                let port = addrs.first().map_or(80, SocketAddr::port);
                if port == 80 {
                    host.clone()
                } else {
                    format!("{host}:{port}")
                }
            }
            Self::Unix { .. } => "localhost".into(),
        }
    }
}

/// Validates a local OpenAI endpoint URL (`http://` or `unix://`) syntactically against
/// `policy` without performing DNS/mDNS resolution (suitable for instant UI validation).
pub fn validate_local_http_url_syntax(raw: &str, policy: LocalHttpPolicy) -> Result<()> {
    let raw = raw.trim();
    ensure!(
        !raw.is_empty(),
        "local OpenAI endpoint URL must not be empty"
    );
    ensure!(
        !raw.bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "local OpenAI endpoint URL contains disallowed characters"
    );
    ensure!(
        !raw.contains('?') && !raw.contains('#'),
        "local OpenAI endpoint URL must not contain query or fragment components"
    );

    if let Some(scheme_end) = raw.find("://") {
        let scheme = &raw[..scheme_end];
        let rest = &raw[scheme_end + 3..];
        if scheme.eq_ignore_ascii_case("https") {
            bail!("https:// endpoints are rejected; only local http:// or unix:// is allowed");
        }
        if scheme.eq_ignore_ascii_case("unix") {
            let _ = validate_unix_endpoint(rest)?;
            return Ok(());
        }
        if scheme.eq_ignore_ascii_case("http") {
            return validate_local_http_syntax(raw, policy);
        }
        bail!(
            "unsupported endpoint scheme '{scheme}://'; only local http:// or unix:// is allowed"
        );
    }
    bail!("local OpenAI endpoint URL must start with http:// or unix://");
}

/// Validates a local OpenAI endpoint URL (`http://` or `unix://`) against `policy`,
/// resolving HTTP hostnames and enforcing each target's resolved-IP boundary
/// (`localhost` -> loopback, `.local` -> [`is_local_or_private_lan_ip`], `*.ts.net` -> Tailscale IPs).
pub fn validate_local_http_url(raw: &str, policy: LocalHttpPolicy) -> Result<ValidatedEndpoint> {
    let raw = raw.trim();
    ensure!(
        !raw.is_empty(),
        "local OpenAI endpoint URL must not be empty"
    );
    ensure!(
        !raw.bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "local OpenAI endpoint URL contains disallowed characters"
    );
    ensure!(
        !raw.contains('?') && !raw.contains('#'),
        "local OpenAI endpoint URL must not contain query or fragment components"
    );

    if let Some(scheme_end) = raw.find("://") {
        let scheme = &raw[..scheme_end];
        let rest = &raw[scheme_end + 3..];
        if scheme.eq_ignore_ascii_case("https") {
            bail!("https:// endpoints are rejected; only local http:// or unix:// is allowed");
        }
        if scheme.eq_ignore_ascii_case("unix") {
            return validate_unix_endpoint(rest);
        }
        if scheme.eq_ignore_ascii_case("http") {
            return validate_http_with_policy(raw, policy);
        }
        bail!(
            "unsupported endpoint scheme '{scheme}://'; only local http:// or unix:// is allowed"
        );
    }
    bail!("local OpenAI endpoint URL must start with http:// or unix://");
}

pub fn validate_loopback_url(raw: &str) -> Result<ValidatedEndpoint> {
    validate_local_http_url(raw, LocalHttpPolicy::LoopbackOnly)
}

#[cfg(unix)]
fn validate_unix_endpoint(rest: &str) -> Result<ValidatedEndpoint> {
    ensure!(
        rest.starts_with('/') && rest.len() > 1,
        "unix:// endpoint must specify an absolute socket path (unix:///abs/path.sock)"
    );
    let socket_path = PathBuf::from(rest);
    ensure!(
        !socket_path
            .components()
            .any(|component| component == Component::ParentDir),
        "unix:// socket path must not contain '..'"
    );
    Ok(ValidatedEndpoint::Unix {
        socket_path,
        base_path: String::new(),
    })
}

#[cfg(not(unix))]
fn validate_unix_endpoint(_rest: &str) -> Result<ValidatedEndpoint> {
    bail!("unix:// Unix domain socket endpoints are not supported on this platform");
}

#[cfg(unix)]
fn is_safe_socket_dir(meta: &fs::Metadata, euid: u32) -> bool {
    const STICKY_BIT: u32 = 0o1000;
    let owner_ok = meta.uid() == euid || meta.uid() == 0;
    let mode = meta.permissions().mode();
    let world_writable = mode & 0o002 != 0;
    let safe_sticky_system_dir = meta.uid() == 0 && (mode & STICKY_BIT) != 0;
    meta.is_dir() && owner_ok && (!world_writable || safe_sticky_system_dir)
}

#[cfg(unix)]
fn fstatat_nofollow(dir_fd: libc::c_int, leaf: &CString, socket_path: &Path) -> Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir_fd,
            leaf.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("inspect Unix socket {}", socket_path.display()));
    }
    Ok(unsafe { stat.assume_init() })
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
fn verify_unix_peer(stream: &UnixStream, euid: u32, socket_path: &Path) -> Result<()> {
    let mut peer_uid: libc::uid_t = 0;
    let mut peer_gid: libc::gid_t = 0;
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut peer_uid, &mut peer_gid) };
    if rc != 0 {
        return Err(io::Error::last_os_error()).with_context(|| {
            format!(
                "verify Unix socket peer credentials {}",
                socket_path.display()
            )
        });
    }
    ensure!(
        peer_uid == euid || peer_uid == 0,
        "unix:// socket peer owned by untrusted user ({peer_uid}): {}",
        socket_path.display()
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn verify_unix_peer(stream: &UnixStream, euid: u32, socket_path: &Path) -> Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error()).with_context(|| {
            format!(
                "verify Unix socket peer credentials {}",
                socket_path.display()
            )
        });
    }
    ensure!(
        cred.uid == euid || cred.uid == 0,
        "unix:// socket peer owned by untrusted user ({}): {}",
        cred.uid,
        socket_path.display()
    );
    Ok(())
}

#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    ))
))]
fn verify_unix_peer(_stream: &UnixStream, _euid: u32, _socket_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn verify_unix_socket_in_dir(
    socket_path: &Path,
    parent_fd: libc::c_int,
    leaf: &CString,
    euid: u32,
) -> Result<libc::stat> {
    let stat = fstatat_nofollow(parent_fd, leaf, socket_path)?;
    ensure!(
        (stat.st_mode & libc::S_IFMT) == libc::S_IFSOCK,
        "unix:// endpoint is not a Unix domain socket: {}",
        socket_path.display()
    );
    ensure!(
        stat.st_uid == euid || stat.st_uid == 0,
        "unix:// socket has untrusted owner ({}): {}",
        stat.st_uid,
        socket_path.display()
    );
    Ok(stat)
}

#[cfg(unix)]
fn connect_unix_socket(socket_path: &Path) -> Result<UnixStream> {
    ensure!(
        !socket_path.as_os_str().as_encoded_bytes().ends_with(b"/"),
        "unix:// socket path must not end with '/': {}",
        socket_path.display()
    );
    let file_name = socket_path
        .file_name()
        .context("unix:// socket path is missing a file name")?;
    let parent = socket_path
        .parent()
        .context("unix:// socket path is missing a parent directory")?;
    let leaf_cstr = CString::new(file_name.as_bytes())
        .context("unix:// socket name contains interior NUL byte")?;
    let euid = unsafe { libc::geteuid() };

    let mut ancestors: Vec<&Path> = parent.ancestors().collect();
    ancestors.reverse();
    for anc in ancestors {
        let meta = fs::symlink_metadata(anc)
            .with_context(|| format!("inspect Unix socket ancestor {}", anc.display()))?;
        if meta.file_type().is_symlink() {
            ensure!(
                meta.uid() == 0,
                "unix:// socket parent must not traverse non-system symlink: {}",
                anc.display()
            );
        } else {
            ensure!(
                is_safe_socket_dir(&meta, euid),
                "unix:// socket ancestor has unsafe ownership or permissions: {}",
                anc.display()
            );
        }
    }

    let canonical_parent = fs::canonicalize(parent)
        .with_context(|| format!("resolve Unix socket parent {}", parent.display()))?;
    let mut canon_ancestors: Vec<&Path> = canonical_parent.ancestors().collect();
    canon_ancestors.reverse();
    for anc in canon_ancestors {
        let meta = fs::symlink_metadata(anc)
            .with_context(|| format!("inspect canonical Unix socket ancestor {}", anc.display()))?;
        ensure!(
            !meta.file_type().is_symlink() && is_safe_socket_dir(&meta, euid),
            "unix:// socket canonical ancestor has unsafe ownership or permissions: {}",
            anc.display()
        );
    }

    #[cfg(target_os = "macos")]
    let dir_flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
    #[cfg(not(target_os = "macos"))]
    let dir_flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let parent_dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(dir_flags)
        .open(&canonical_parent)
        .with_context(|| format!("open Unix socket parent {}", canonical_parent.display()))?;
    let dir_meta = parent_dir
        .metadata()
        .with_context(|| format!("stat Unix socket parent {}", canonical_parent.display()))?;
    ensure!(
        is_safe_socket_dir(&dir_meta, euid),
        "unix:// socket parent directory has unsafe ownership or permissions: {}",
        canonical_parent.display()
    );

    let leaf_meta = fs::symlink_metadata(socket_path)
        .with_context(|| format!("inspect Unix socket {}", socket_path.display()))?;
    ensure!(
        leaf_meta.file_type().is_socket(),
        "unix:// endpoint is not a Unix domain socket: {}",
        socket_path.display()
    );
    let pre_stat =
        verify_unix_socket_in_dir(socket_path, parent_dir.as_raw_fd(), &leaf_cstr, euid)?;

    let canonical_socket = canonical_parent.join(file_name);
    let connect_target = if canonical_socket.as_os_str().as_encoded_bytes().len() <= 103 {
        canonical_socket.as_path()
    } else {
        socket_path
    };
    let stream = UnixStream::connect(connect_target)
        .with_context(|| format!("connect to Unix socket {}", socket_path.display()))?;

    let post_stat =
        verify_unix_socket_in_dir(socket_path, parent_dir.as_raw_fd(), &leaf_cstr, euid)?;
    ensure!(
        post_stat.st_dev == pre_stat.st_dev && post_stat.st_ino == pre_stat.st_ino,
        "unix:// socket changed during connect: {}",
        socket_path.display()
    );
    verify_unix_peer(&stream, euid, socket_path)?;
    Ok(stream)
}

fn validate_http_with_policy(raw: &str, policy: LocalHttpPolicy) -> Result<ValidatedEndpoint> {
    let parsed = parse_local_http_with_policy(raw, policy)?;
    let host = parsed.display_host().to_owned();
    let base_path = normalize_base_path(&parsed.path)?;
    Ok(ValidatedEndpoint::Http {
        host,
        addrs: parsed.addrs,
        base_path,
    })
}

fn normalize_base_path(raw: &str) -> Result<String> {
    if raw.is_empty() || raw == "/" {
        return Ok(String::new());
    }
    ensure!(
        raw.starts_with('/'),
        "endpoint base path must start with '/'"
    );
    ensure!(
        !raw.split('/').any(|segment| segment == ".."),
        "endpoint base path must not contain '..'"
    );
    let trimmed = raw.trim_end_matches('/');
    Ok(trimmed.to_owned())
}

const MAX_SANITIZED_MODEL_LEN: usize = 200;
const MODEL_HASH_HEX_LEN: usize = 12;
const MAX_HASHED_MODEL_PREFIX_LEN: usize = MAX_SANITIZED_MODEL_LEN - 1 - MODEL_HASH_HEX_LEN;

fn is_safe_model_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/' | ':' | '+')
}

fn sha256_hex_12(input: &[u8]) -> String {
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
        for (&word, &k) in w.iter().zip(&K) {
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

    let mut state = INIT;
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut rest = input;
    while rest.len() >= 64 {
        let (block, tail) = rest.split_at(64);
        compress(&mut state, block.try_into().expect("64-byte block"));
        rest = tail;
    }
    let mut block = [0_u8; 64];
    block[..rest.len()].copy_from_slice(rest);
    block[rest.len()] = 0x80;
    if rest.len() + 1 > 56 {
        compress(&mut state, &block);
        block.fill(0);
    }
    block[56..64].copy_from_slice(&bit_len.to_be_bytes());
    compress(&mut state, &block);

    let mut hex = String::with_capacity(MODEL_HASH_HEX_LEN);
    for byte in state
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .take(MODEL_HASH_HEX_LEN / 2)
    {
        use fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Sanitize a user-configured model identifier for the canonical signature
/// `openai-local:<sanitized>@<dims>`.
///
/// Preserves exact `<raw>` when trimmed `model` contains only safe ASCII chars
/// (`a-zA-Z0-9._-/:+`) and `len <= 200`; appends `~<12-hex-sha256>` of the raw
/// trimmed model whenever characters are sanitized or truncated so distinct raw
/// names never collide on the same partition key.
pub fn sanitize_model_name(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.len() <= MAX_SANITIZED_MODEL_LEN && trimmed.chars().all(is_safe_model_char) {
        return trimmed.to_owned();
    }
    let mut out = String::with_capacity(
        trimmed.len().min(MAX_HASHED_MODEL_PREFIX_LEN) + 1 + MODEL_HASH_HEX_LEN,
    );
    let mut prev_underscore = false;
    for ch in trimmed.chars() {
        if out.len() >= MAX_HASHED_MODEL_PREFIX_LEN {
            break;
        }
        if is_safe_model_char(ch) {
            out.push(ch);
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out.push('~');
    out.push_str(&sha256_hex_12(trimmed.as_bytes()));
    out
}

pub fn canonical_model_id(model: &str, dims: usize) -> String {
    format!("openai-local:{}@{dims}", sanitize_model_name(model))
}

pub(crate) fn canonical_model_prefix(model: &str) -> String {
    format!("openai-local:{}@", sanitize_model_name(model))
}

pub fn list_models_for_url(url: &str) -> Result<Vec<String>> {
    list_models_for_url_with_policy(url, LocalHttpPolicy::LoopbackOnly)
}

pub fn list_models_for_url_with_policy(url: &str, policy: LocalHttpPolicy) -> Result<Vec<String>> {
    let worker = LocalOpenAiWorker::from_url_with_policy(url, policy)?;
    worker.list_models()
}

pub struct LocalOpenAiWorker {
    endpoint: Box<ValidatedEndpoint>,
    policy: LocalHttpPolicy,
    model: String,
    api_key: Option<String>,
    pool: http_pool::HttpPool<EndpointStream>,
}

impl fmt::Debug for LocalOpenAiWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalOpenAiWorker")
            .field("endpoint", &self.endpoint)
            .field("policy", &self.policy)
            .field("model", &self.model)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

impl LocalOpenAiWorker {
    pub fn new(config: &LocalOpenAiConfig) -> Result<Self> {
        let policy = config.local_http_policy();
        let endpoint = validate_local_http_url(&config.url, policy)?;
        let api_key = read_api_key_from_env()?;
        Ok(Self {
            endpoint: Box::new(endpoint),
            policy,
            model: config.model.trim().to_owned(),
            api_key,
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        })
    }

    pub fn from_url(url: &str) -> Result<Self> {
        Self::from_url_with_policy(url, LocalHttpPolicy::LoopbackOnly)
    }

    pub fn from_url_with_policy(url: &str, policy: LocalHttpPolicy) -> Result<Self> {
        let endpoint = validate_local_http_url(url, policy)?;
        let api_key = read_api_key_from_env()?;
        Ok(Self {
            endpoint: Box::new(endpoint),
            policy,
            model: String::new(),
            api_key,
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        })
    }

    #[cfg(test)]
    fn with_api_key(mut self, key: Option<String>) -> Self {
        self.api_key = key;
        self
    }

    pub fn endpoint(&self) -> &ValidatedEndpoint {
        &self.endpoint
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    fn require_model(&self) -> Result<&str> {
        ensure!(
            !self.model.is_empty(),
            "local OpenAI embedding model must not be empty"
        );
        ensure!(
            !sanitize_model_name(&self.model).is_empty(),
            "local OpenAI embedding model name contains no valid identifier characters"
        );
        Ok(&self.model)
    }

    /// Lightweight availability probe used by `model-status` without `--verify`.
    pub fn check_reachable(&self) -> Result<()> {
        let _ = self.require_model()?;
        let route = self.endpoint.route("models");
        let (status, body) = self.request("GET", &route, None, Instant::now() + PROBE_TIMEOUT)?;
        if status == 401 || status == 403 {
            bail!(
                "local OpenAI endpoint rejected credentials (HTTP {status}): {}",
                error_preview(&body)
            );
        }
        ensure!(
            status == 200 || status == 404 || status == 405,
            "local OpenAI endpoint returned HTTP {status}: {}",
            error_preview(&body)
        );
        Ok(())
    }

    pub fn list_models(&self) -> Result<Vec<String>> {
        let route = self.endpoint.route("models");
        let (status, body) = self.request("GET", &route, None, Instant::now() + PROBE_TIMEOUT)?;
        ensure!(
            status == 200,
            "local OpenAI /models failed (HTTP {status}): {}",
            error_preview(&body)
        );
        #[derive(Deserialize)]
        struct ModelsReply {
            #[serde(default)]
            data: Vec<ModelEntry>,
        }
        #[derive(Deserialize)]
        struct ModelEntry {
            id: String,
        }
        let reply: ModelsReply =
            serde_json::from_slice(&body).context("invalid local OpenAI /models JSON reply")?;
        let mut models: Vec<String> = reply
            .data
            .into_iter()
            .map(|entry| entry.id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();
        models.sort();
        models.dedup();
        Ok(models)
    }

    pub fn probe(&self) -> Result<(String, usize)> {
        self.probe_with_timeout(PROBE_TIMEOUT)
    }

    pub fn probe_with_timeout(&self, timeout: Duration) -> Result<(String, usize)> {
        let model = self.require_model()?;
        let vectors = self.embed_batch(&["lumen"], timeout)?;
        ensure!(
            vectors.len() == 1,
            "local OpenAI probe returned {} vectors instead of 1",
            vectors.len()
        );
        let dims = vectors[0].len();
        ensure!(
            (8..=4096).contains(&dims),
            "local OpenAI embedding dimensions {dims} outside supported range 8..=4096"
        );
        Ok((canonical_model_id(model, dims), dims))
    }

    pub fn encode_query(&self, text: &str) -> Result<Vec<f32>> {
        let _ = self.require_model()?;
        if !encodable(text) {
            return Err(Unencodable.into());
        }
        let mut vectors = self.embed_batch(&[text], PROBE_TIMEOUT)?;
        ensure!(
            vectors.len() == 1,
            "local OpenAI query returned mismatched vector count"
        );
        Ok(vectors.swap_remove(0))
    }

    pub fn encode_passage(&self, text: &str) -> Result<Vec<f32>> {
        let _ = self.require_model()?;
        if !encodable(text) {
            return Err(Unencodable.into());
        }
        let mut vectors = self.embed_batch(&[text], BATCH_TIMEOUT)?;
        ensure!(
            vectors.len() == 1,
            "local OpenAI passage returned mismatched vector count"
        );
        Ok(vectors.swap_remove(0))
    }

    pub fn encode_passages(&self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
        let _ = self.require_model()?;
        http_pool::encode_passages_concurrent(
            texts,
            PASSAGE_BATCH,
            PASSAGE_BATCH_BYTES,
            PARALLEL_SLOTS,
            encodable,
            |slice| self.embed_batch(slice, BATCH_TIMEOUT),
        )
    }

    fn embed_batch(&self, texts: &[&str], timeout: Duration) -> Result<Vec<Vec<f32>>> {
        let model = self.require_model()?;
        let route = self.endpoint.route("embeddings");
        let payload = serde_json::to_vec(&serde_json::json!({
            "model": model,
            "input": texts,
        }))?;
        let (status, body) =
            self.request("POST", &route, Some(&payload), Instant::now() + timeout)?;
        if is_unencodable_http_error(status, &body) {
            return Err(Unencodable.into());
        }
        ensure!(
            status == 200,
            "local OpenAI embeddings failed (HTTP {status}): {}",
            error_preview(&body)
        );
        #[derive(Deserialize)]
        struct EmbeddingsReply {
            data: Vec<EmbeddingItem>,
        }
        #[derive(Deserialize)]
        struct EmbeddingItem {
            embedding: Vec<f32>,
            #[serde(default)]
            index: Option<usize>,
        }
        let EmbeddingsReply { data } =
            serde_json::from_slice(&body).context("invalid local OpenAI embeddings JSON reply")?;
        ensure!(
            data.len() == texts.len(),
            "local OpenAI returned {} embeddings for {} inputs",
            data.len(),
            texts.len()
        );
        let mut ordered: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
        let mut expected_dims: Option<usize> = None;
        for (pos, row) in data.into_iter().enumerate() {
            let idx = row.index.unwrap_or(pos);
            let slot = ordered
                .get_mut(idx)
                .filter(|slot| slot.is_none())
                .context("local OpenAI returned invalid or duplicate embedding index")?;
            let normalized = normalize_vector(row.embedding)?;
            match expected_dims {
                None => expected_dims = Some(normalized.len()),
                Some(dims) => ensure!(
                    normalized.len() == dims,
                    "local OpenAI returned inconsistent vector dimensions ({} vs {dims})",
                    normalized.len()
                ),
            }
            *slot = Some(normalized);
        }
        Ok(ordered.into_iter().flatten().collect())
    }

    fn request(
        &self,
        method: &str,
        route: &str,
        payload: Option<&[u8]>,
        deadline: Instant,
    ) -> Result<(u16, Vec<u8>)> {
        let mut request = Vec::with_capacity(256 + payload.map_or(0, <[u8]>::len));
        write!(
            request,
            "{method} {route} HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\nAccept: application/json\r\n",
            self.endpoint.host_header()
        )?;
        if let Some(key) = self.api_key.as_deref() {
            write!(request, "Authorization: Bearer {key}\r\n")?;
        }
        if let Some(body) = payload {
            write!(
                request,
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            )?;
        }
        request.extend_from_slice(b"\r\n");
        if let Some(body) = payload {
            request.extend_from_slice(body);
        }
        http_pool::send_request(
            &self.pool,
            |dl| EndpointStream::connect(&self.endpoint, self.policy, dl),
            &request,
            deadline,
            &RESPONSE_LIMITS,
        )
    }
}

fn read_api_key_from_env() -> Result<Option<String>> {
    let Some(raw) = std::env::var(API_KEY_ENV).ok() else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    ensure!(
        !trimmed.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0),
        "{API_KEY_ENV} must not contain control characters"
    );
    Ok(Some(trimmed.to_owned()))
}

fn normalize_vector(mut vector: Vec<f32>) -> Result<Vec<f32>> {
    ensure!(
        (8..=4096).contains(&vector.len()) && vector.iter().all(|x| x.is_finite()),
        "local OpenAI returned invalid embedding vector"
    );
    let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(length.is_finite(), "local OpenAI returned non-finite norm");
    if length <= f32::EPSILON {
        return Err(Unencodable.into());
    }
    for value in &mut vector {
        *value /= length;
    }
    Ok(vector)
}

fn encodable(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_PASSAGE_BYTES
}

fn is_unencodable_http_error(status: u16, body: &[u8]) -> bool {
    if status == 413 {
        return true;
    }
    if status != 400 && status != 500 {
        return false;
    }
    let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
    [
        "context",
        "too long",
        "too large",
        "length",
        "truncat",
        "token",
        "sequence",
        "max_position",
        "exceed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn error_preview(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(empty response body)".into();
    }
    let mut end = trimmed.len().min(240);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].replace(['\r', '\n'], " ")
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "local OpenAI request deadline elapsed",
        ))
    } else {
        Ok(left)
    }
}

fn connect_attempt_timeout(left: Duration, addrs_left: usize) -> Duration {
    if addrs_left > 1 {
        let share = (left / addrs_left as u32).max(Duration::from_millis(1));
        share.min(left).min(MULTI_ADDR_CONNECT_CAP)
    } else {
        left.min(CONNECT_ATTEMPT_CAP)
    }
}

enum EndpointStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl EndpointStream {
    fn connect(
        endpoint: &ValidatedEndpoint,
        policy: LocalHttpPolicy,
        deadline: Instant,
    ) -> Result<Self> {
        match endpoint {
            ValidatedEndpoint::Http { host, addrs, .. } => {
                let mut last_err = None;
                for (idx, addr) in addrs.iter().enumerate() {
                    ensure!(
                        is_local_or_private_lan_ip(addr.ip(), policy),
                        "refusing HTTP connection target {} outside permitted policy",
                        addr.ip()
                    );
                    let timeout = connect_attempt_timeout(remaining(deadline)?, addrs.len() - idx);
                    match TcpStream::connect_timeout(addr, timeout) {
                        Ok(stream) => return Ok(Self::Tcp(stream)),
                        Err(err) => last_err = Some(err),
                    }
                }
                Err(last_err.map_or_else(
                    || anyhow::anyhow!("no local/LAN addresses available for {host}"),
                    |err| {
                        anyhow::Error::new(err)
                            .context(format!("connect to local HTTP endpoint {host}"))
                    },
                ))
            }
            ValidatedEndpoint::Unix { socket_path, .. } => {
                #[cfg(unix)]
                {
                    Ok(Self::Unix(connect_unix_socket(socket_path)?))
                }
                #[cfg(not(unix))]
                {
                    let _ = socket_path;
                    bail!("unix:// Unix domain socket endpoints are not supported on this platform")
                }
            }
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_read_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_read_timeout(timeout),
        }
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_write_timeout(timeout),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_write_timeout(timeout),
        }
    }
}

impl http_pool::HttpStream for EndpointStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        EndpointStream::set_read_timeout(self, timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        EndpointStream::set_write_timeout(self, timeout)
    }

    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.read(buf),
        }
    }

    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buf),
            #[cfg(unix)]
            Self::Unix(stream) => stream.write(buf),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::net::UnixListener;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::Arc,
        thread,
    };

    fn read_test_request(stream: &mut impl Read) -> (String, Vec<String>, Vec<u8>) {
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).unwrap();
        let mut headers = Vec::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, val)) = trimmed.split_once(':')
                && name.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = val.trim().parse().unwrap();
            }
            headers.push(trimmed.to_owned());
        }
        let mut body = vec![0_u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        (request_line.trim().to_owned(), headers, body)
    }

    fn spawn_tcp_server(
        count: usize,
        handler: impl Fn(String, Vec<String>, Vec<u8>) -> Vec<u8> + Send + Sync + 'static,
    ) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let (req_line, headers, body) = read_test_request(&mut stream);
                let reply = handler(req_line, headers, body);
                stream.write_all(&reply).unwrap();
                let _ = stream.flush();
            }
        });
        (port, handle)
    }

    #[test]
    fn validate_loopback_url_enforces_strict_boundary() {
        assert!(matches!(
            validate_loopback_url("http://127.0.0.1:8000/v1").unwrap(),
            ValidatedEndpoint::Http { ref host, ref base_path, .. }
                if host == "127.0.0.1" && base_path == "/v1"
        ));
        assert!(matches!(
            validate_loopback_url("http://127.0.0.1:8000/v1/").unwrap(),
            ValidatedEndpoint::Http { ref base_path, .. } if base_path == "/v1"
        ));
        assert!(matches!(
            validate_loopback_url("http://[::1]:11434").unwrap(),
            ValidatedEndpoint::Http { ref host, ref base_path, .. }
                if host == "[::1]" && base_path.is_empty()
        ));
        assert!(matches!(
            validate_loopback_url("http://localhost:8080/api").unwrap(),
            ValidatedEndpoint::Http { ref host, ref base_path, .. }
                if host == "localhost" && base_path == "/api"
        ));

        for rejected in [
            "",
            "https://api.openai.com/v1",
            "https://127.0.0.1:8000/v1",
            "http://192.168.1.10:8000/v1",
            "http://10.0.0.1:8000/v1",
            "http://0.0.0.0:8000/v1",
            "http://127.0.0.2:8000/v1",
            "http://example.com/v1",
            "http://localhost.evil.com/v1",
            "http://user:pass@127.0.0.1:8000/v1",
            "http://127.0.0.1:8000/v1?foo=bar",
            "http://127.0.0.1:8000/v1#frag",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:8000/v1/../secret",
            "http://127.0.0.1:8000/v1\r\nX-Injected: 1",
            "ftp://127.0.0.1/v1",
            "unix://relative.sock",
            "unix:///",
            "unix:///tmp/../etc/passwd",
        ] {
            assert!(
                validate_loopback_url(rejected).is_err(),
                "expected URL to be rejected: {rejected:?}"
            );
        }

        // Syntactically valid missing Unix socket path is allowed at config/worker
        // construction (cold-start safe) and rejected lazily on transport connect.
        #[cfg(unix)]
        {
            let missing_unix = "unix:///nonexistent/lumen-no-such.sock";
            assert!(matches!(
                validate_loopback_url(missing_unix).unwrap(),
                ValidatedEndpoint::Unix { ref socket_path, .. }
                    if socket_path == Path::new("/nonexistent/lumen-no-such.sock")
            ));
            let missing_worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
                url: missing_unix.into(),
                model: "bge-m3".into(),
                allow_lan_http: false,
            })
            .unwrap()
            .with_api_key(None);
            assert!(missing_worker.check_reachable().is_err());
            assert!(missing_worker.list_models().is_err());
            assert!(missing_worker.probe().is_err());
            assert!(missing_worker.encode_query("hello").is_err());
            assert!(missing_worker.encode_passage("hello").is_err());
            assert!(missing_worker.encode_passages(&["hello"]).is_err());
        }
        #[cfg(not(unix))]
        {
            let missing_unix = "unix:///nonexistent/lumen-no-such.sock";
            let err = validate_loopback_url(missing_unix).unwrap_err();
            assert!(err.to_string().contains("Unix"), "{err:#}");
            assert!(
                LocalOpenAiWorker::new(&LocalOpenAiConfig {
                    url: missing_unix.into(),
                    model: "bge-m3".into(),
                    allow_lan_http: false,
                })
                .is_err()
            );
        }

        // Route joining handles /v1 suffix without duplicating /v1/v1.
        let ep_v1 = validate_loopback_url("http://127.0.0.1:8000/v1/").unwrap();
        assert_eq!(ep_v1.route("models"), "/v1/models");
        assert_eq!(ep_v1.route("embeddings"), "/v1/embeddings");
        let ep_root = validate_loopback_url("http://127.0.0.1:8000").unwrap();
        assert_eq!(ep_root.route("models"), "/v1/models");
        let ep_custom = validate_loopback_url("http://127.0.0.1:8000/openai/v1").unwrap();
        assert_eq!(ep_custom.route("embeddings"), "/openai/v1/embeddings");
    }

    #[test]
    fn tcp_list_models_probe_chunked_and_auth_header_roundtrip() {
        let (port, handle) = spawn_tcp_server(3, |req_line, headers, body| {
            let has_auth = headers
                .iter()
                .any(|h| h == "Authorization: Bearer secret-token");
            assert!(has_auth, "expected Authorization header, got {headers:?}");

            if req_line == "GET /v1/models HTTP/1.1" {
                let payload = r#"{"data":[{"id":"bge-m3"},{"id":"nomic-embed"},{"id":"bge-m3"},{"id":"  "}]}"#;
                // Chunked transfer encoding split across two chunks.
                let part1 = &payload[..24];
                let part2 = &payload[24..];
                return format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                    part1.len(),
                    part1,
                    part2.len(),
                    part2
                )
                .into_bytes();
            }
            if req_line == "POST /v1/embeddings HTTP/1.1" {
                let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(json["model"], "bge-m3");
                let inputs = json["input"].as_array().unwrap();
                let mut rows = Vec::new();
                for (i, _) in inputs.iter().enumerate() {
                    // Return unnormalized 16-d vector; client must L2-normalize it.
                    let mut v = vec![0.0_f32; 16];
                    v[0] = 3.0;
                    v[1] = 4.0;
                    rows.push(serde_json::json!({"index": i, "embedding": v}));
                }
                let payload = serde_json::to_string(&serde_json::json!({"data": rows})).unwrap();
                return format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    payload.len(),
                    payload
                )
                .into_bytes();
            }
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
        });

        let config = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "bge-m3".into(),
            allow_lan_http: false,
        };
        let worker = LocalOpenAiWorker::new(&config)
            .unwrap()
            .with_api_key(Some("secret-token".into()));
        assert_eq!(worker.list_models().unwrap(), ["bge-m3", "nomic-embed"]);
        assert_eq!(
            worker.probe().unwrap(),
            ("openai-local:bge-m3@16".into(), 16)
        );
        let q = worker.encode_query("hello world").unwrap();
        assert_eq!(q.len(), 16);
        assert!((q[0] - 0.6).abs() < 1e-5 && (q[1] - 0.8).abs() < 1e-5);
        handle.join().unwrap();
    }

    #[test]
    fn encode_passages_bisects_on_400_context_limit_and_preserves_neighbors() {
        let (port, handle) = spawn_tcp_server(5, |_req_line, _headers, body| {
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let inputs: Vec<&str> = json["input"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            if inputs.iter().any(|s| s.contains("OVERFLOW")) {
                let err = r#"{"error":{"message":"maximum context length exceeded"}}"#;
                return format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{}",
                    err.len(),
                    err
                )
                .into_bytes();
            }
            let data: Vec<_> = inputs
                .iter()
                .enumerate()
                .map(|(i, text)| {
                    let mut v = vec![0.0_f32; 8];
                    v[0] = 1.0;
                    v[1] = if text.contains("alpha") { 1.0 } else { 0.0 };
                    serde_json::json!({"index": i, "embedding": v})
                })
                .collect();
            let payload = serde_json::to_string(&serde_json::json!({"data": data})).unwrap();
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                payload.len(),
                payload
            )
            .into_bytes()
        });

        let config = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}"),
            model: "local-embed".into(),
            allow_lan_http: false,
        };
        let worker = LocalOpenAiWorker::new(&config).unwrap().with_api_key(None);
        let results = worker
            .encode_passages(&["alpha doc", "OVERFLOW chunk", "beta doc"])
            .unwrap();
        assert_eq!(results.len(), 3);
        assert!(results[0].is_some());
        assert!(results[1].is_none());
        assert!(results[2].is_some());
        handle.join().unwrap();
    }

    #[test]
    fn http_302_redirect_is_strictly_rejected() {
        let (port, handle) = spawn_tcp_server(1, |_req_line, _headers, _body| {
            b"HTTP/1.1 302 Found\r\nLocation: http://evil.example.com/v1/models\r\nContent-Length: 0\r\n\r\n".to_vec()
        });
        let config = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "test-model".into(),
            allow_lan_http: false,
        };
        let worker = LocalOpenAiWorker::new(&config).unwrap().with_api_key(None);
        let err = worker.list_models().unwrap_err();
        assert!(
            err.to_string().contains("302") && err.to_string().contains("redirect"),
            "unexpected error: {err:#}"
        );
        handle.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_endpoint_roundtrip_and_symlink_rejection() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-openai-unix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let sock_path = root.join("embed.sock");
        let missing_path = root.join("missing.sock");
        let link_path = root.join("link.sock");
        let regular_path = root.join("regular.txt");
        fs::write(&regular_path, "not a socket").unwrap();

        let listener = UnixListener::bind(&sock_path).unwrap();
        std::os::unix::fs::symlink(&sock_path, &link_path).unwrap();

        // Missing socket, regular file, and symlink-to-socket are accepted at
        // path-syntax validation time (cold-start safe) and MUST all be rejected
        // lazily on every transport operation right before UnixStream::connect.
        for bad_path in [&missing_path, &regular_path, &link_path] {
            let bad_url = format!("unix://{}", bad_path.display());
            assert!(validate_loopback_url(&bad_url).is_ok());
            let bad_worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
                url: bad_url,
                model: "unix-embed".into(),
                allow_lan_http: false,
            })
            .unwrap()
            .with_api_key(None);
            assert!(bad_worker.check_reachable().is_err());
            assert!(bad_worker.list_models().is_err());
            assert!(bad_worker.probe().is_err());
            assert!(bad_worker.encode_query("hello").is_err());
            assert!(bad_worker.encode_passage("hello").is_err());
        }

        let handle = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let (req_line, _headers, body) = read_test_request(&mut stream);
                let reply = if req_line == "GET /v1/models HTTP/1.1" {
                    let payload = r#"{"data":[{"id":"unix-embed"}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                } else {
                    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(json["model"], "unix-embed");
                    let v = [1.0_f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                    let payload = serde_json::to_string(
                        &serde_json::json!({"data":[{"index":0,"embedding":v}]}),
                    )
                    .unwrap();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                };
                stream.write_all(reply.as_bytes()).unwrap();
                let _ = stream.flush();
            }
        });

        let url = format!("unix://{}", sock_path.display());
        assert!(matches!(
            validate_loopback_url(&url).unwrap(),
            ValidatedEndpoint::Unix { ref socket_path, .. } if socket_path == &sock_path
        ));
        let config = LocalOpenAiConfig {
            url,
            model: "unix-embed".into(),
            allow_lan_http: false,
        };
        let worker = LocalOpenAiWorker::new(&config).unwrap().with_api_key(None);
        assert_eq!(worker.list_models().unwrap(), ["unix-embed"]);
        assert_eq!(
            worker.probe().unwrap(),
            ("openai-local:unix-embed@8".into(), 8)
        );
        handle.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canonical_model_id_preserves_safe_ascii_and_prevents_collisions() {
        // Verify pure-Rust SHA-256 prefix against standard NIST test vectors.
        assert_eq!(sha256_hex_12(b""), "e3b0c44298fc");
        assert_eq!(sha256_hex_12(b"abc"), "ba7816bf8f01");
        assert_eq!(
            sha256_hex_12(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d206"
        );

        // Safe ASCII names <= 200 bytes keep exact backward-compatible form.
        for safe in ["bge-m3", "BAAI/bge-m3:latest+fp16", "foo_bar_", "a.b-c"] {
            assert_eq!(sanitize_model_name(safe), safe);
            assert_eq!(
                canonical_model_id(safe, 768),
                format!("openai-local:{safe}@768")
            );
            assert!(!sanitize_model_name(safe).contains('~'));
        }
        let exact_200 = "a".repeat(200);
        assert_eq!(sanitize_model_name(&exact_200), exact_200);
        assert_eq!(
            canonical_model_id(&exact_200, 16),
            format!("openai-local:{exact_200}@16")
        );

        // Distinct raw names that sanitize to the same prefix MUST produce distinct IDs.
        let candidates = [
            "foo_bar", "foo bar", "foo  bar", "foo@bar", "foo~bar", "foo(bar)", "foo_bar!",
            "foo_bar?",
        ];
        let mut seen = std::collections::HashSet::new();
        for raw in candidates {
            let sanitized = sanitize_model_name(raw);
            assert!(
                sanitized.len() <= MAX_SANITIZED_MODEL_LEN,
                "sanitized name exceeded bound: {sanitized}"
            );
            let id = canonical_model_id(raw, 16);
            assert!(seen.insert(id.clone()), "collision for {raw:?} -> {id}");
        }
        // Safe name stays exact; sanitized ones carry ~<12-hex>.
        assert_eq!(canonical_model_id("foo_bar", 16), "openai-local:foo_bar@16");
        let space_id = canonical_model_id("foo bar", 16);
        assert!(
            space_id.starts_with("openai-local:foo_bar~") && space_id.ends_with("@16"),
            "unexpected hashed id: {space_id}"
        );

        // Names longer than 200 bytes sharing the same 200-char prefix MUST NOT collide
        // and stay bounded to 200 bytes before @<dims>.
        let long_a = format!("{}1", "m".repeat(200));
        let long_b = format!("{}2", "m".repeat(200));
        let san_a = sanitize_model_name(&long_a);
        let san_b = sanitize_model_name(&long_b);
        assert!(san_a.len() <= MAX_SANITIZED_MODEL_LEN);
        assert!(san_b.len() <= MAX_SANITIZED_MODEL_LEN);
        assert_ne!(san_a, san_b);
        assert_ne!(san_a, exact_200);

        // Non-ASCII-only distinct model names stay non-empty and collision-free.
        let zh = canonical_model_id("中文模型", 16);
        let ja = canonical_model_id("日本語モデル", 16);
        assert_ne!(zh, ja);
        assert!(zh.starts_with("openai-local:~") && zh.ends_with("@16"));
        assert!(ja.starts_with("openai-local:~") && ja.ends_with("@16"));

        // Empty / whitespace-only still sanitizes to empty.
        assert!(sanitize_model_name("   ").is_empty());
    }

    #[test]
    fn probe_with_timeout_caps_unresponsive_loopback_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                // Hold the connection open without writing a response until test ends.
                let _ = done_rx.recv_timeout(Duration::from_secs(5));
            }
        });
        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "slow-model".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);

        let started = Instant::now();
        let err = worker
            .probe_with_timeout(Duration::from_millis(200))
            .unwrap_err();
        let elapsed = started.elapsed();
        let _ = done_tx.send(());
        server.join().unwrap();

        assert!(
            elapsed < Duration::from_secs(2),
            "probe_with_timeout exceeded bound ({elapsed:?}): {err:#}"
        );
    }

    #[test]
    fn connect_splits_budget_and_falls_back_across_loopback_addrs() {
        assert_eq!(
            connect_attempt_timeout(Duration::from_millis(1500), 2),
            Duration::from_millis(300)
        );
        assert_eq!(
            connect_attempt_timeout(Duration::from_millis(200), 2),
            Duration::from_millis(100)
        );
        assert_eq!(
            connect_attempt_timeout(Duration::from_secs(30), 1),
            CONNECT_ATTEMPT_CAP
        );

        let live = TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live.local_addr().unwrap();
        let dead_port = {
            let dead = TcpListener::bind("127.0.0.1:0").unwrap();
            dead.local_addr().unwrap().port()
        };
        let dead_addr = SocketAddr::from(([127, 0, 0, 1], dead_port));
        let server = thread::spawn(move || {
            let (mut stream, _) = live.accept().unwrap();
            let (req_line, _headers, body) = read_test_request(&mut stream);
            assert_eq!(req_line, "POST /v1/embeddings HTTP/1.1");
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["model"], "multi-addr");
            let v = [0.25_f32, 0.5, 0.75, 0.0, 0.0, 0.0, 0.0, 0.0];
            let payload =
                serde_json::to_string(&serde_json::json!({"data":[{"index":0,"embedding":v}]}))
                    .unwrap();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                payload.len(),
                payload
            );
            stream.write_all(reply.as_bytes()).unwrap();
            let _ = stream.flush();
        });

        let worker = LocalOpenAiWorker {
            endpoint: Box::new(ValidatedEndpoint::Http {
                host: "localhost".into(),
                addrs: vec![dead_addr, live_addr],
                base_path: String::new(),
            }),
            policy: LocalHttpPolicy::LoopbackOnly,
            model: "multi-addr".into(),
            api_key: None,
            pool: http_pool::HttpPool::new(PARALLEL_SLOTS),
        };
        let (model_id, dims) = worker
            .probe_with_timeout(Duration::from_millis(1500))
            .unwrap();
        server.join().unwrap();
        assert_eq!(model_id, "openai-local:multi-addr@8");
        assert_eq!(dims, 8);
    }

    #[test]
    fn read_chunked_body_rejects_truncated_trailer_and_accepts_valid_trailers() {
        let payload = r#"{"data":[{"id":"bge-m3"}]}"#;
        let chunk_head = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n{:x}\r\n{}\r\n",
            payload.len(),
            payload
        );

        let (port, handle) = spawn_tcp_server(5, move |req_line, _headers, _body| {
            let suffix = match req_line.as_str() {
                "GET /trunc-empty/v1/models HTTP/1.1" => "0\r\n",
                "GET /trunc-half/v1/models HTTP/1.1" => "0\r\nX-Trailer: 1",
                "GET /trunc-header/v1/models HTTP/1.1" => "0\r\nX-Trailer: 1\r\n",
                "GET /valid-empty/v1/models HTTP/1.1" => "0\r\n\r\n",
                "GET /valid-trailer/v1/models HTTP/1.1" => "0\r\nX-Trailer: 1\r\n\r\n",
                _ => panic!("unexpected request: {req_line}"),
            };
            format!("{chunk_head}{suffix}").into_bytes()
        });

        for path in ["trunc-empty", "trunc-half", "trunc-header"] {
            let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
                url: format!("http://127.0.0.1:{port}/{path}/v1"),
                model: "bge-m3".into(),
                allow_lan_http: false,
            })
            .unwrap()
            .with_api_key(None);
            let err = worker.list_models().unwrap_err();
            assert!(
                err.to_string()
                    .contains("truncated chunked response trailer"),
                "expected truncated trailer error for {path}, got: {err:#}"
            );
        }

        for path in ["valid-empty", "valid-trailer"] {
            let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
                url: format!("http://127.0.0.1:{port}/{path}/v1"),
                model: "bge-m3".into(),
                allow_lan_http: false,
            })
            .unwrap()
            .with_api_key(None);
            assert_eq!(worker.list_models().unwrap(), ["bge-m3"]);
        }

        handle.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_connect_enforces_parent_safety_allows_tmp_symlink_and_detects_toctou() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        // 1. Socket accessed via macOS `/tmp -> /private/tmp` system symlink succeeds.
        let tmp_dir = PathBuf::from(format!("/tmp/lumen-unix-safe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::set_permissions(&tmp_dir, fs::Permissions::from_mode(0o755)).unwrap();
        let tmp_sock = tmp_dir.join("embed.sock");
        let tmp_listener = UnixListener::bind(&tmp_sock).unwrap();
        let tmp_server = thread::spawn(move || {
            let (mut stream, _) = tmp_listener.accept().unwrap();
            let (_req, _hdr, _body) = read_test_request(&mut stream);
            let payload = r#"{"data":[{"id":"tmp-embed"}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                payload.len(),
                payload
            );
            stream.write_all(reply.as_bytes()).unwrap();
            let _ = stream.flush();
        });
        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("unix://{}", tmp_sock.display()),
            model: "tmp-embed".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        assert_eq!(worker.list_models().unwrap(), ["tmp-embed"]);
        tmp_server.join().unwrap();

        // 2. World-writable non-sticky parent directory MUST be rejected.
        let unsafe_dir = tmp_dir.join("world-writable");
        fs::create_dir_all(&unsafe_dir).unwrap();
        fs::set_permissions(&unsafe_dir, fs::Permissions::from_mode(0o777)).unwrap();
        let unsafe_sock = unsafe_dir.join("embed.sock");
        let _unsafe_listener = UnixListener::bind(&unsafe_sock).unwrap();
        let unsafe_worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("unix://{}", unsafe_sock.display()),
            model: "unsafe".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        let err = unsafe_worker.list_models().unwrap_err();
        assert!(
            err.to_string().contains("unsafe ownership or permissions"),
            "unexpected error for world-writable dir: {err:#}"
        );

        // 3. Non-system (user-created) symlinked parent directory MUST be rejected.
        let safe_real = tmp_dir.join("real-dir");
        fs::create_dir_all(&safe_real).unwrap();
        let real_sock = safe_real.join("embed.sock");
        let _real_listener = UnixListener::bind(&real_sock).unwrap();
        let symlink_parent = tmp_dir.join("link-dir");
        std::os::unix::fs::symlink(&safe_real, &symlink_parent).unwrap();
        let via_link_sock = symlink_parent.join("embed.sock");
        let link_worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("unix://{}", via_link_sock.display()),
            model: "linked".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        let err = link_worker.list_models().unwrap_err();
        assert!(
            err.to_string().contains("non-system symlink"),
            "unexpected error for symlinked parent: {err:#}"
        );

        // 4. Direct socket replacement check catches symlink/inode swap between pre/post fstatat.
        let dir_fd = fs::File::open(&safe_real).unwrap();
        let leaf = CString::new("embed.sock").unwrap();
        let euid = unsafe { libc::geteuid() };
        let before =
            verify_unix_socket_in_dir(&real_sock, dir_fd.as_raw_fd(), &leaf, euid).unwrap();
        fs::remove_file(&real_sock).unwrap();
        let replacement_sock = safe_real.join("replacement.sock");
        let _replacement_listener = UnixListener::bind(&replacement_sock).unwrap();
        std::os::unix::fs::symlink(&replacement_sock, &real_sock).unwrap();
        let swapped_err =
            verify_unix_socket_in_dir(&real_sock, dir_fd.as_raw_fd(), &leaf, euid).unwrap_err();
        assert!(
            swapped_err.to_string().contains("not a Unix domain socket"),
            "expected symlink swap rejection, got: {swapped_err:#}"
        );
        fs::remove_file(&real_sock).unwrap();
        let _rebound_listener = UnixListener::bind(&real_sock).unwrap();
        let after = verify_unix_socket_in_dir(&real_sock, dir_fd.as_raw_fd(), &leaf, euid).unwrap();
        assert_ne!(
            (after.st_dev, after.st_ino),
            (before.st_dev, before.st_ino),
            "rebound socket must have a distinct inode caught by pre/post check"
        );

        fs::remove_dir_all(&tmp_dir).unwrap();
    }

    fn try_read_test_request(stream: &mut TcpStream) -> Option<(String, Vec<String>, Vec<u8>)> {
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).ok()? == 0 {
            return None;
        }
        let mut headers = Vec::new();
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
            if let Some((name, val)) = trimmed.split_once(':')
                && name.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = val.trim().parse().unwrap();
            }
            headers.push(trimmed.to_owned());
        }
        let mut body = vec![0_u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).ok()?;
        }
        Some((request_line.trim().to_owned(), headers, body))
    }

    #[test]
    fn http_keep_alive_reuses_pooled_sockets_and_caps_idle_pool() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let accepts_srv = accepts.clone();
        let requests_srv = requests.clone();
        let stop_srv = stop.clone();

        let server = thread::spawn(move || {
            let mut handlers = Vec::new();
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        accepts_srv.fetch_add(1, Ordering::AcqRel);
                        let req_count = requests_srv.clone();
                        handlers.push(thread::spawn(move || {
                            while let Some((req_line, headers, body)) =
                                try_read_test_request(&mut stream)
                            {
                                assert!(
                                    headers.iter().any(|h| h.eq_ignore_ascii_case("Connection: keep-alive")),
                                    "expected keep-alive request header, got {headers:?}"
                                );
                                req_count.fetch_add(1, Ordering::AcqRel);
                                let reply = if req_line.starts_with("GET ") {
                                    let payload = r#"{"data":[{"id":"ka-model"}]}"#;
                                    let half = payload.len() / 2;
                                    format!(
                                        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                                        half,
                                        &payload[..half],
                                        payload.len() - half,
                                        &payload[half..],
                                    )
                                } else {
                                    let json: serde_json::Value =
                                        serde_json::from_slice(&body).unwrap();
                                    let inputs = json["input"].as_array().unwrap();
                                    let data: Vec<_> = (0..inputs.len())
                                        .map(|i| {
                                            serde_json::json!({
                                                "index": i,
                                                "embedding": [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                                            })
                                        })
                                        .collect();
                                    let payload =
                                        serde_json::to_string(&serde_json::json!({ "data": data }))
                                            .unwrap();
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                                        payload.len(),
                                        payload
                                    )
                                };
                                if stream.write_all(reply.as_bytes()).is_err() {
                                    break;
                                }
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

        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "ka-model".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);

        assert_eq!(worker.list_models().unwrap(), ["ka-model"]);
        assert_eq!(
            worker.probe().unwrap(),
            ("openai-local:ka-model@8".into(), 8)
        );
        assert_eq!(worker.encode_query("hello").unwrap().len(), 8);
        assert_eq!(worker.encode_passage("world").unwrap().len(), 8);

        assert_eq!(accepts.load(Ordering::Acquire), 1);
        assert_eq!(requests.load(Ordering::Acquire), 4);
        assert_eq!(worker.pool.idle_len(), 1);

        // Pool caps idle streams at PARALLEL_SLOTS (2).
        let cap_pool = http_pool::HttpPool::new(PARALLEL_SLOTS);
        cap_pool.put(1_u8);
        cap_pool.put(2_u8);
        cap_pool.put(3_u8);
        assert_eq!(cap_pool.idle_len(), 2);

        drop(worker);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn http_connection_close_http10_and_eof_framing_never_return_socket_to_pool() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let payload = r#"{"data":[{"id":"close-model"}]}"#;
            for step in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                accepts_srv.fetch_add(1, Ordering::AcqRel);
                let (_req, _hdr, _body) = read_test_request(&mut stream);
                let reply = match step {
                    // 0: HTTP/1.1 with mixed-case Connection: Close + Content-Length;
                    // server intentionally holds socket briefly to verify client doesn't hang.
                    0 => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: Close\r\n\r\n{}",
                        payload.len(),
                        payload
                    ),
                    // 1: HTTP/1.1 with Connection: close and NO Content-Length (EOF-delimited).
                    1 => format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{payload}"),
                    // 2: HTTP/1.0 without Connection: keep-alive (must NOT be pooled).
                    2 => format!(
                        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    ),
                    // 3: HTTP/1.0 WITH Connection: Keep-Alive (MAY be pooled).
                    3 => format!(
                        "HTTP/1.0 200 OK\r\nConnection: Keep-Alive\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    ),
                    // 4: Chunked + Connection: close (must NOT be pooled).
                    _ => format!(
                        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                        payload.len(),
                        payload
                    ),
                };
                stream.write_all(reply.as_bytes()).unwrap();
                let _ = stream.flush();
                if step == 0 {
                    thread::sleep(Duration::from_millis(60));
                }
                if step == 3 {
                    // Handle one reused request on the HTTP/1.0 keep-alive socket.
                    if let Some((_req, _hdr, _body)) = try_read_test_request(&mut stream) {
                        let reused = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        stream.write_all(reused.as_bytes()).unwrap();
                        let _ = stream.flush();
                    }
                }
            }
        });

        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "close-model".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);

        // Step 0: Connection: Close
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 0);
        // Step 1: EOF-delimited body without Content-Length
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 0);
        // Step 2: HTTP/1.0 without keep-alive
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 0);
        // Step 3: HTTP/1.0 WITH Keep-Alive -> pooled -> next call reuses it!
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 1);
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 0);
        // Step 4: Chunked + Connection: close
        assert_eq!(worker.list_models().unwrap(), ["close-model"]);
        assert_eq!(worker.pool.idle_len(), 0);

        server.join().unwrap();
        assert_eq!(accepts.load(Ordering::Acquire), 5);
    }

    #[test]
    fn stale_pooled_socket_retries_once_before_status_and_never_masks_real_errors() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };

        // 1. Stale pooled socket closed by server before request 2 retries once and succeeds.
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            let _ = read_test_request(&mut s1);
            let p1 = r#"{"data":[{"id":"first"}]}"#;
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                p1.len(),
                p1
            );
            s1.write_all(r1.as_bytes()).unwrap();
            let _ = s1.flush();
            drop(s1);
            let _ = dropped_tx.send(());

            let (mut s2, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            let _ = read_test_request(&mut s2);
            let p2 = r#"{"data":[{"id":"reconnected"}]}"#;
            let r2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                p2.len(),
                p2
            );
            s2.write_all(r2.as_bytes()).unwrap();
            let _ = s2.flush();
        });

        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "retry".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        assert_eq!(worker.list_models().unwrap(), ["first"]);
        assert_eq!(worker.pool.idle_len(), 1);
        dropped_rx.recv().unwrap();
        assert_eq!(worker.list_models().unwrap(), ["reconnected"]);
        assert_eq!(accepts.load(Ordering::Acquire), 2);
        server.join().unwrap();

        // 2. Pooled socket dropping AFTER status line arrives must NOT retry.
        let post_status_accepts = Arc::new(AtomicUsize::new(0));
        let post_status_srv = post_status_accepts.clone();
        let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let port2 = listener2.local_addr().unwrap().port();
        let server2 = thread::spawn(move || {
            let (mut stream, _) = listener2.accept().unwrap();
            post_status_srv.fetch_add(1, Ordering::AcqRel);
            let _ = read_test_request(&mut stream);
            let ok = r#"{"data":[{"id":"ok"}]}"#;
            let reply1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                ok.len(),
                ok
            );
            stream.write_all(reply1.as_bytes()).unwrap();
            let _ = stream.flush();

            // Second request on same pooled socket gets partial status+body then drop.
            let _ = try_read_test_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial")
                .unwrap();
            let _ = stream.flush();
        });
        let worker2 = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port2}/v1"),
            model: "post-status".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        assert_eq!(worker2.list_models().unwrap(), ["ok"]);
        assert_eq!(worker2.pool.idle_len(), 1);
        assert!(worker2.list_models().is_err());
        assert_eq!(worker2.pool.idle_len(), 0);
        assert_eq!(post_status_accepts.load(Ordering::Acquire), 1);
        server2.join().unwrap();

        // 3. Fresh socket dropping before status line must NOT retry.
        let fresh_accepts = Arc::new(AtomicUsize::new(0));
        let fresh_srv = fresh_accepts.clone();
        let listener3 = TcpListener::bind("127.0.0.1:0").unwrap();
        let port3 = listener3.local_addr().unwrap().port();
        let server3 = thread::spawn(move || {
            let (stream, _) = listener3.accept().unwrap();
            fresh_srv.fetch_add(1, Ordering::AcqRel);
            drop(stream);
        });
        let worker3 = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port3}/v1"),
            model: "fresh-drop".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);
        assert!(worker3.list_models().is_err());
        assert_eq!(fresh_accepts.load(Ordering::Acquire), 1);
        server3.join().unwrap();
    }

    #[test]
    fn dual_slot_concurrent_encode_passages_preserves_order_and_bisects() {
        use std::sync::{
            Condvar, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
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
                            while let Some((_req, _hdr, body)) = try_read_test_request(&mut stream)
                            {
                                let json: serde_json::Value =
                                    serde_json::from_slice(&body).unwrap();
                                let inputs: Vec<String> = json["input"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|v| v.as_str().unwrap().to_owned())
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
                                let reply = if inputs.iter().any(|s| s.contains("OVERFLOW")) {
                                    let err =
                                        r#"{"error":{"message":"maximum context length exceeded"}}"#;
                                    format!(
                                        "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{}",
                                        err.len(),
                                        err
                                    )
                                } else {
                                    let data: Vec<_> = inputs
                                        .iter()
                                        .enumerate()
                                        .rev()
                                        .map(|(i, text)| {
                                            let axis: usize = text
                                                .strip_prefix("doc-")
                                                .unwrap()
                                                .split_whitespace()
                                                .next()
                                                .unwrap()
                                                .parse()
                                                .unwrap();
                                            let mut v = vec![0.0_f32; 32];
                                            v[axis] = 1.0;
                                            serde_json::json!({"index": i, "embedding": v})
                                        })
                                        .collect();
                                    let payload =
                                        serde_json::to_string(&serde_json::json!({ "data": data }))
                                            .unwrap();
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                                        payload.len(),
                                        payload
                                    )
                                };
                                if stream.write_all(reply.as_bytes()).is_err() {
                                    break;
                                }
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

        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "dual-slot".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);

        let texts: Vec<String> = (0..32)
            .map(|k| match k {
                5 => "   ".into(),
                19 => "doc-19 OVERFLOW".into(),
                _ => format!("doc-{k} sample"),
            })
            .collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let results = worker.encode_passages(&refs).unwrap();

        assert!(
            pair.0.lock().unwrap().1,
            "expected two sub-batch requests to execute concurrently"
        );
        assert_eq!(accepts.load(Ordering::Acquire), 2);
        assert_eq!(results.len(), 32);
        for (k, slot) in results.iter().enumerate() {
            if k == 5 || k == 19 {
                assert!(slot.is_none(), "slot {k} should be skipped");
            } else {
                let vec = slot.as_ref().unwrap();
                assert_eq!(vec.len(), 32);
                assert!((vec[k] - 1.0).abs() < 1e-5, "slot {k} out of order");
            }
        }
        assert_eq!(worker.pool.idle_len(), 2);

        // Second dual-slot call reuses the two pooled sockets without new accepts.
        let clean: Vec<String> = (0..32).map(|k| format!("doc-{k} clean")).collect();
        let clean_refs: Vec<&str> = clean.iter().map(String::as_str).collect();
        let second = worker.encode_passages(&clean_refs).unwrap();
        assert_eq!(accepts.load(Ordering::Acquire), 2);
        assert!((0..32).all(|k| (second[k].as_ref().unwrap()[k] - 1.0).abs() < 1e-5));

        drop(worker);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn http_pool_skips_interim_1xx_for_keep_alive_and_never_pools_101() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();

        let server = thread::spawn(move || {
            // Connection 1: two requests over one keep-alive socket; request 1 sends split 100 Continue -> 200 OK.
            let (mut s1, _) = listener.accept().unwrap();
            s1.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            assert!(try_read_test_request(&mut s1).is_some());
            s1.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
            s1.flush().unwrap();
            thread::sleep(Duration::from_millis(20));
            let body1 = r#"{"data":[{"index":0,"embedding":[1,0,0,0,0,0,0,0]}]}"#;
            write!(
                s1,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body1.len(),
                body1
            )
            .unwrap();
            s1.flush().unwrap();

            assert!(try_read_test_request(&mut s1).is_some());
            let body2 = r#"{"data":[{"index":0,"embedding":[0,1,0,0,0,0,0,0]}]}"#;
            write!(
                s1,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body2.len(),
                body2
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);

            // Connection 2: HTTP 101 Switching Protocols must never be pooled.
            let (mut s2, _) = listener.accept().unwrap();
            s2.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            accepts_srv.fetch_add(1, Ordering::AcqRel);
            assert!(try_read_test_request(&mut s2).is_some());
            s2.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                .unwrap();
            s2.flush().unwrap();
        });

        let worker = LocalOpenAiWorker::new(&LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "interim-1xx".into(),
            allow_lan_http: false,
        })
        .unwrap()
        .with_api_key(None);

        let first = worker.encode_passages(&["alpha"]).unwrap();
        assert!((first[0].as_ref().unwrap()[0] - 1.0).abs() < 1e-5);
        assert_eq!(worker.pool.idle_len(), 1);
        assert_eq!(accepts.load(Ordering::Acquire), 1);

        let second = worker.encode_passages(&["beta"]).unwrap();
        assert!((second[0].as_ref().unwrap()[1] - 1.0).abs() < 1e-5);
        assert_eq!(worker.pool.idle_len(), 1);
        assert_eq!(accepts.load(Ordering::Acquire), 1);

        // Clear the healthy keep-alive socket so request 3 hits connection 2 (HTTP 101).
        worker.pool.clear();
        let third_err = worker.encode_passages(&["gamma"]).unwrap_err();
        assert!(third_err.to_string().contains("101"));
        assert_eq!(
            worker.pool.idle_len(),
            0,
            "101 Switching Protocols socket must not be pooled"
        );
        assert_eq!(accepts.load(Ordering::Acquire), 2);

        drop(worker);
        server.join().unwrap();
    }

    #[test]
    fn validate_local_http_url_and_endpoint_connect_enforce_lan_policy() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        // Private LAN and Tailscale IPs accepted only under LoopbackAndPrivateLan.
        for lan in [
            "http://10.0.0.5:11434/v1",
            "http://100.64.0.0:11434/v1",
            "http://100.64.0.1:11434/v1",
            "http://100.127.255.254:8000/v1",
            "http://172.16.0.1:8000/v1",
            "http://192.168.1.100:11434/v1",
            "http://[fd12:3456::1]:11434/v1",
            "http://[fd7a:115c:a1e0::1]:11434/v1",
            "http://[::ffff:100.64.0.1]:8000/v1",
            "http://[fc00::1]:8000",
        ] {
            assert!(validate_local_http_url(lan, LocalHttpPolicy::LoopbackOnly).is_err());
            assert!(
                validate_local_http_url(lan, LocalHttpPolicy::LoopbackAndPrivateLan).is_ok(),
                "expected LAN/Tailscale URL accepted: {lan}"
            );
        }

        // mDNS `.local` and Tailscale `*.ts.net` syntax validation succeeds without DNS hang only under LoopbackAndPrivateLan.
        for host_url in [
            "http://ollama.local:11434/v1",
            "http://home.tailnet.ts.net:11434/v1",
            "http://box.ts.net:8000",
        ] {
            assert!(
                validate_local_http_url_syntax(host_url, LocalHttpPolicy::LoopbackOnly).is_err()
            );
            assert!(
                validate_local_http_url_syntax(host_url, LocalHttpPolicy::LoopbackAndPrivateLan)
                    .is_ok(),
                "expected hostname syntax accepted under LoopbackAndPrivateLan: {host_url}"
            );
        }
        for rejected_syntax in [
            "http://100.63.255.255:11434/v1",
            "http://100.128.0.0:11434/v1",
            "http://ts.net:11434/v1",
            "http://evil.ts.net.com:11434/v1",
        ] {
            assert!(
                validate_local_http_url_syntax(
                    rejected_syntax,
                    LocalHttpPolicy::LoopbackAndPrivateLan
                )
                .is_err(),
                "expected boundary URL rejected: {rejected_syntax}"
            );
        }

        // Defense-in-depth: EndpointStream::connect rejects forbidden targets even if forged.
        let deadline = Instant::now() + Duration::from_secs(2);
        for forged_private in [
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 100)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1)),
        ] {
            let forged_lan = ValidatedEndpoint::Http {
                host: forged_private.to_string(),
                addrs: vec![SocketAddr::new(forged_private, 11434)],
                base_path: "/v1".into(),
            };
            let err = EndpointStream::connect(&forged_lan, LocalHttpPolicy::LoopbackOnly, deadline)
                .err()
                .expect("LoopbackOnly must refuse LAN/Tailscale socket addr");
            assert!(err.to_string().contains("outside permitted policy"));
        }

        for forbidden_ip in [
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(100, 63, 255, 255)),
            IpAddr::V4(Ipv4Addr::new(100, 128, 0, 0)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
        ] {
            let forged_bad = ValidatedEndpoint::Http {
                host: forbidden_ip.to_string(),
                addrs: vec![SocketAddr::new(forbidden_ip, 80)],
                base_path: "/v1".into(),
            };
            let err = EndpointStream::connect(
                &forged_bad,
                LocalHttpPolicy::LoopbackAndPrivateLan,
                deadline,
            )
            .err()
            .expect("forbidden IP must be refused even under LoopbackAndPrivateLan");
            assert!(
                err.to_string().contains("outside permitted policy"),
                "unexpected error for {forbidden_ip}: {err:#}"
            );
        }
    }
}
