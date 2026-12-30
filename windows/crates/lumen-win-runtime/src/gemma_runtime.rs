//! Windows EmbeddingGemma 2 hardware probing, pinned asset verification, and WinHTTP downloader.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Pinned GGUF model filename matching `scripts/gemma-assets.json`.
pub const GEMMA_MODEL_FILENAME: &str = "embeddinggemma-2-Q8_0.gguf";
/// Pinned HuggingFace commit revision for the GGUF model.
pub const GEMMA_MODEL_REVISION: &str = "6ea3e3a309d12a4779cfda98b8c19800d2d5da71";
/// Pinned byte size of `embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_MODEL_SIZE: u64 = 309_855_456;
/// Pinned SHA-256 hex digest of `embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_MODEL_SHA256: &str =
    "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135";

/// Pinned multimodal projector filename matching `scripts/gemma-assets.json`.
pub const GEMMA_PROJECTOR_FILENAME: &str = "mmproj-embeddinggemma-2-Q8_0.gguf";
/// Pinned HuggingFace commit revision for the multimodal projector.
pub const GEMMA_PROJECTOR_REVISION: &str = "6ea3e3a309d12a4779cfda98b8c19800d2d5da71";
/// Pinned byte size of `mmproj-embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_PROJECTOR_SIZE: u64 = 554_821_056;
/// Pinned SHA-256 hex digest of `mmproj-embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_PROJECTOR_SHA256: &str =
    "0531309472a6bc6f4b146c3736eee7795ec9db1903c25490d3c937490cef6dd8";

/// Official HuggingFace repository hosting EmbeddingGemma 2 GGUF assets.
pub const GEMMA_HF_REPO: &str = "ggml-org/embeddinggemma-2-GGUF";
/// Official HuggingFace direct download URL for `embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_HF_MODEL_URL: &str = "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/embeddinggemma-2-Q8_0.gguf";
/// Official HuggingFace direct download URL for `mmproj-embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_HF_PROJECTOR_URL: &str = "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/mmproj-embeddinggemma-2-Q8_0.gguf";
/// Official HF-Mirror direct download URL for `embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_HF_MIRROR_MODEL_URL: &str = "https://hf-mirror.com/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/embeddinggemma-2-Q8_0.gguf";
/// Official HF-Mirror direct download URL for `mmproj-embeddinggemma-2-Q8_0.gguf`.
pub const GEMMA_HF_MIRROR_PROJECTOR_URL: &str = "https://hf-mirror.com/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/mmproj-embeddinggemma-2-Q8_0.gguf";

/// Pinned `llama.cpp` Windows Vulkan runtime archive URL (`b11457`).
pub const LLAMA_VULKAN_RUNTIME_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download/b11457/llama-b11457-bin-win-vulkan-x64.zip";
/// Pinned byte size of `llama-b11457-bin-win-vulkan-x64.zip`.
pub const LLAMA_VULKAN_RUNTIME_SIZE: u64 = 33_377_746;
/// Pinned SHA-256 hex digest of `llama-b11457-bin-win-vulkan-x64.zip`.
pub const LLAMA_VULKAN_RUNTIME_SHA256: &str =
    "d01301582c711a69b9747b5984710d6ca99e57d95f680d3d33753cec570b4cb6";

/// Pinned `llama.cpp` Windows CPU AVX2 runtime archive URL (`b11457`).
pub const LLAMA_CPU_RUNTIME_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download/b11457/llama-b11457-bin-win-cpu-x64.zip";
/// Pinned byte size of `llama-b11457-bin-win-cpu-x64.zip`.
pub const LLAMA_CPU_RUNTIME_SIZE: u64 = 19_436_652;
/// Pinned SHA-256 hex digest of `llama-b11457-bin-win-cpu-x64.zip`.
pub const LLAMA_CPU_RUNTIME_SHA256: &str =
    "ed20ed40e10c04d0853d8acf8700f0e6c1bb8212f0cc70c3a0da13dcbbc1b802";

const MAX_RUNTIME_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RUNTIME_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Maximum override manifest JSON payload size (`256 KiB`).
pub const MAX_OVERRIDE_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_URL_BYTES: usize = 2048;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
#[cfg(windows)]
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
#[cfg(windows)]
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Detected GPU/AVX2 compute capabilities for Windows `llama-server.exe`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareCapability {
    pub vulkan_available: bool,
    pub gpu_name: Option<String>,
    pub vram_mb: u64,
    pub avx2_available: bool,
    pub recommended_backend: String,
}

/// Computes the recommended backend label (`"vulkan"` or `"cpu_avx2"`) from capability flags.
pub fn compute_recommended_backend(vulkan_available: bool, has_gpu: bool) -> String {
    if vulkan_available && has_gpu {
        "vulkan".to_string()
    } else {
        "cpu_avx2".to_string()
    }
}

/// Classifies whether local EmbeddingGemma 2 semantic & image search is recommended on this host:
/// - `"recommended"`: discrete Vulkan GPU (>= 3.5 GiB dedicated VRAM) and >= 12 GiB RAM.
/// - `"caution"`: Vulkan GPU with 1–3.5 GiB dedicated VRAM and >= 12 GiB RAM.
/// - `"not_recommended"`: CPU-only, low-VRAM integrated GPU (< 1 GiB dedicated), or <= 10 GiB RAM.
pub fn classify_hardware_advice(
    vulkan_available: bool,
    vram_mb: u64,
    total_ram_gb: u64,
) -> &'static str {
    if total_ram_gb < 12 || !vulkan_available {
        return "not_recommended";
    }
    if vram_mb >= 3_584 {
        "recommended"
    } else if vram_mb >= 1_024 {
        "caution"
    } else {
        "not_recommended"
    }
}

/// Probes local Windows GPU/Vulkan/AVX2 capabilities (returns deterministic stub on non-Windows).
pub fn detect_hardware_capability() -> HardwareCapability {
    #[cfg(windows)]
    {
        let vulkan_available = probe_vulkan_runtime();
        let (gpu_name, vram_mb) = probe_best_dxgi_adapter();
        let avx2_available = probe_avx2_support();
        let recommended_backend = compute_recommended_backend(vulkan_available, gpu_name.is_some());
        HardwareCapability {
            vulkan_available,
            gpu_name,
            vram_mb,
            avx2_available,
            recommended_backend,
        }
    }

    #[cfg(not(windows))]
    {
        HardwareCapability {
            vulkan_available: false,
            gpu_name: None,
            vram_mb: 0,
            avx2_available: false,
            recommended_backend: compute_recommended_backend(false, false),
        }
    }
}

/// Returns the pinned `(url, byte_size, sha256_hex)` for the Windows `llama.cpp` b11457 runtime archive.
pub fn runtime_archive_spec(cap: &HardwareCapability) -> (&'static str, u64, &'static str) {
    if cap.recommended_backend == "vulkan" {
        (
            LLAMA_VULKAN_RUNTIME_URL,
            LLAMA_VULKAN_RUNTIME_SIZE,
            LLAMA_VULKAN_RUNTIME_SHA256,
        )
    } else {
        (
            LLAMA_CPU_RUNTIME_URL,
            LLAMA_CPU_RUNTIME_SIZE,
            LLAMA_CPU_RUNTIME_SHA256,
        )
    }
}

/// Supported HuggingFace download mirrors for pinned EmbeddingGemma 2 weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GemmaMirror {
    HuggingFace,
    HfMirror,
}

/// Returns the pinned HTTPS model URL for `mirror`.
pub fn model_download_url(mirror: GemmaMirror) -> &'static str {
    match mirror {
        GemmaMirror::HuggingFace => GEMMA_HF_MODEL_URL,
        GemmaMirror::HfMirror => GEMMA_HF_MIRROR_MODEL_URL,
    }
}

/// Returns the pinned HTTPS multimodal projector URL for `mirror`.
pub fn projector_download_url(mirror: GemmaMirror) -> &'static str {
    match mirror {
        GemmaMirror::HuggingFace => GEMMA_HF_PROJECTOR_URL,
        GemmaMirror::HfMirror => GEMMA_HF_MIRROR_PROJECTOR_URL,
    }
}

/// One asset entry inside a configurable Gemma override manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GemmaOverrideAsset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Optional configurable override manifest for Gemma 2 weights and Windows `llama.cpp` runtime.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GemmaOverrideManifest {
    pub model: Option<GemmaOverrideAsset>,
    pub projector: Option<GemmaOverrideAsset>,
    pub runtime_archive: Option<GemmaOverrideAsset>,
}

/// Read-only inspection snapshot of a Gemma resource directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GemmaHomeStatus {
    pub home: PathBuf,
    pub has_model: bool,
    pub model_size_bytes: Option<u64>,
    pub has_projector: bool,
    pub projector_size_bytes: Option<u64>,
    pub has_runtime: bool,
    #[serde(default)]
    pub runtime_size_bytes: u64,
    pub expected_model_size: u64,
    pub expected_model_sha256: String,
    pub expected_projector_size: u64,
    pub expected_projector_sha256: String,
}

/// Target scope for uninstalling locally managed EmbeddingGemma 2 assets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GemmaUninstallTarget {
    Text,
    Image,
    All,
}

/// Summary returned after safely removing managed Gemma 2 assets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GemmaUninstallReport {
    pub removed_model: bool,
    pub removed_projector: bool,
    pub removed_runtime: bool,
    pub reclaimed_bytes: u64,
}

const VERIFICATION_CACHE_FILENAME: &str = ".verified-assets-v1.json";
const RUNTIME_ARCHIVE_FILENAME: &str = "runtime-archive.zip";
const DELETE_RETRY_DELAYS_MS: &[u64] = &[20, 40, 80, 120, 160, 200, 250, 300, 350, 400];

/// Returns the active Gemma 2 asset directory (portable `<exe_dir>/data/Gemma2` or per-user default).
pub fn default_gemma_home() -> PathBuf {
    lumen_win_foundation::paths::gemma_home()
}

/// Inspects `home` for present Gemma 2 assets and `runtime/llama-server.exe` without mutating disk.
pub fn inspect_gemma_home(home: &Path) -> GemmaHomeStatus {
    let model_path = home.join(GEMMA_MODEL_FILENAME);
    let projector_path = home.join(GEMMA_PROJECTOR_FILENAME);
    let runtime_dir = home.join("runtime");
    let runtime_exe = runtime_dir.join("llama-server.exe");

    let model_size_bytes = regular_resident_file_size(&model_path);
    let projector_size_bytes = regular_resident_file_size(&projector_path);
    let has_runtime = regular_resident_file_size(&runtime_exe).is_some_and(|sz| sz > 0);
    let runtime_size_bytes = resident_dir_files_size(&runtime_dir);

    GemmaHomeStatus {
        home: home.to_path_buf(),
        has_model: model_size_bytes == Some(GEMMA_MODEL_SIZE),
        model_size_bytes,
        has_projector: projector_size_bytes == Some(GEMMA_PROJECTOR_SIZE),
        projector_size_bytes,
        has_runtime,
        runtime_size_bytes,
        expected_model_size: GEMMA_MODEL_SIZE,
        expected_model_sha256: GEMMA_MODEL_SHA256.to_string(),
        expected_projector_size: GEMMA_PROJECTOR_SIZE,
        expected_projector_sha256: GEMMA_PROJECTOR_SHA256.to_string(),
    }
}

fn resident_dir_files_size(dir: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() || is_non_resident_or_reparse(&meta) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        if let Some(sz) = regular_resident_file_size(&entry.path()) {
            total = total.saturating_add(sz);
        }
    }
    total
}

fn path_entry_exists(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

fn validate_managed_file(path: &Path) -> Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink()
                    && meta.is_file()
                    && !is_non_resident_or_reparse(&meta),
                "refusing to remove symlink, reparse point, or non-regular file {}",
                path.display()
            );
            Ok(Some(meta.len()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

fn is_transient_delete_error(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        if matches!(err.raw_os_error(), Some(32 | 33 | 5 | 145)) {
            return true;
        }
    }
    err.kind() == io::ErrorKind::PermissionDenied
}

fn retry_fs_op<F>(delays_ms: &[u64], mut op: F) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) if is_transient_delete_error(&err) && attempt < delays_ms.len() => {
                std::thread::sleep(std::time::Duration::from_millis(delays_ms[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

fn remove_managed_file_with_retry(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
    retry_fs_op(DELETE_RETRY_DELAYS_MS, || fs::remove_file(path))
        .with_context(|| format!("failed to remove {}", path.display()))
}

/// Safely removes managed Gemma 2 assets strictly inside `home`, rejecting symlinks,
/// reparse points, and unexpected subdirectories before deleting any file.
///
/// Retries transient sharing/lock violations so Windows releases file handles from a
/// freshly terminated `llama-server.exe` cleanly.
pub fn uninstall_gemma_assets(
    home: &Path,
    target: GemmaUninstallTarget,
) -> Result<GemmaUninstallReport> {
    let home_meta = match fs::symlink_metadata(home) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(GemmaUninstallReport::default());
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to inspect {}", home.display()));
        }
    };
    ensure!(
        !home_meta.file_type().is_symlink()
            && home_meta.is_dir()
            && !is_non_resident_or_reparse(&home_meta),
        "refusing to uninstall from symlink, reparse point, or non-directory {}",
        home.display()
    );

    let model_path = home.join(GEMMA_MODEL_FILENAME);
    let model_part = home.join(format!("{GEMMA_MODEL_FILENAME}.part"));
    let projector_path = home.join(GEMMA_PROJECTOR_FILENAME);
    let projector_part = home.join(format!("{GEMMA_PROJECTOR_FILENAME}.part"));
    let runtime_dir = home.join("runtime");
    let runtime_archive = home.join(RUNTIME_ARCHIVE_FILENAME);
    let runtime_archive_part = home.join(format!("{RUNTIME_ARCHIVE_FILENAME}.part"));
    let cache_path = home.join(VERIFICATION_CACHE_FILENAME);

    let model_exists = path_entry_exists(&model_path);
    let projector_exists = path_entry_exists(&projector_path);
    let runtime_exists = path_entry_exists(&runtime_dir);

    let remove_model = matches!(
        target,
        GemmaUninstallTarget::Text | GemmaUninstallTarget::All
    );
    let remove_projector = matches!(
        target,
        GemmaUninstallTarget::Image | GemmaUninstallTarget::All
    ) || (matches!(target, GemmaUninstallTarget::Text) && projector_exists);
    let remove_runtime = remove_model || !model_exists;

    // Pre-validate every target before mutating disk so path-escape or symlink entries fail closed.
    let mut files_to_delete: Vec<(PathBuf, u64)> = Vec::new();
    let mut removed_model = false;
    let mut removed_projector = false;
    if remove_model {
        if let Some(sz) = validate_managed_file(&model_path)? {
            files_to_delete.push((model_path, sz));
            removed_model = true;
        }
        if let Some(sz) = validate_managed_file(&model_part)? {
            files_to_delete.push((model_part, sz));
        }
    }
    if remove_projector {
        if let Some(sz) = validate_managed_file(&projector_path)? {
            files_to_delete.push((projector_path, sz));
            removed_projector = true;
        }
        if let Some(sz) = validate_managed_file(&projector_part)? {
            files_to_delete.push((projector_part, sz));
        }
    }

    let mut runtime_files: Vec<(PathBuf, u64)> = Vec::new();
    let mut should_remove_runtime_dir = false;
    if remove_runtime {
        if runtime_exists {
            let rt_meta = fs::symlink_metadata(&runtime_dir)
                .with_context(|| format!("failed to inspect {}", runtime_dir.display()))?;
            ensure!(
                !rt_meta.file_type().is_symlink()
                    && rt_meta.is_dir()
                    && !is_non_resident_or_reparse(&rt_meta),
                "refusing to remove symlink, reparse point, or non-directory {}",
                runtime_dir.display()
            );
            for entry in fs::read_dir(&runtime_dir)
                .with_context(|| format!("failed to read {}", runtime_dir.display()))?
            {
                let entry = entry?;
                let child = entry.path();
                if let Some(sz) = validate_managed_file(&child)? {
                    runtime_files.push((child, sz));
                }
            }
            should_remove_runtime_dir = true;
        }
        if let Some(sz) = validate_managed_file(&runtime_archive)? {
            files_to_delete.push((runtime_archive, sz));
        }
        if let Some(sz) = validate_managed_file(&runtime_archive_part)? {
            files_to_delete.push((runtime_archive_part, sz));
        }
    }

    let mut cache_to_delete: Option<(PathBuf, u64)> = None;
    if (!files_to_delete.is_empty() || should_remove_runtime_dir)
        && let Some(sz) = validate_managed_file(&cache_path)?
    {
        cache_to_delete = Some((cache_path, sz));
    }

    let mut reclaimed_bytes = 0u64;
    for (path, sz) in files_to_delete {
        remove_managed_file_with_retry(&path)?;
        reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
    }

    let mut removed_runtime = false;
    if should_remove_runtime_dir {
        for (path, sz) in runtime_files {
            remove_managed_file_with_retry(&path)?;
            reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
        }
        retry_fs_op(DELETE_RETRY_DELAYS_MS, || fs::remove_dir(&runtime_dir))
            .with_context(|| format!("failed to remove {}", runtime_dir.display()))?;
        removed_runtime = true;
    }

    if let Some((path, sz)) = cache_to_delete {
        remove_managed_file_with_retry(&path)?;
        reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
    }

    // Only remove the managed root when empty so unrelated user files remain untouched.
    let _ = fs::remove_dir(home);

    Ok(GemmaUninstallReport {
        removed_model,
        removed_projector,
        removed_runtime,
        reclaimed_bytes,
    })
}

/// Parsed and security-validated download URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedDownloadUrl {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
    pub original: String,
}

/// Validates that `raw` is a safe `https://` URL (or loopback `http://127.0.0.1` / `http://[::1]`
/// strictly when `allow_loopback_http` is `true`).
pub fn validate_download_url(raw: &str, allow_loopback_http: bool) -> Result<ValidatedDownloadUrl> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "download URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_URL_BYTES,
        "download URL exceeds {MAX_URL_BYTES} bytes"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "download URL contains disallowed characters"
    );
    ensure!(
        !trimmed.contains('#'),
        "download URL must not contain fragment components"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("download URL must include an explicit scheme")?;
    let is_https = if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        ensure!(
            allow_loopback_http,
            "insecure http:// URLs are rejected; https:// is required"
        );
        false
    } else {
        bail!("unsupported URL scheme '{scheme}://'; https:// is required");
    };

    let (authority, raw_tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    ensure!(!authority.is_empty(), "download URL is missing a host");
    ensure!(
        !authority.contains('@'),
        "download URL must not contain userinfo"
    );
    ensure!(
        !raw_tail.is_empty() && raw_tail != "/",
        "download URL must include a non-root resource path"
    );

    let default_port = if is_https { 443 } else { 80 };
    let (host, port) = parse_authority(authority, default_port)?;
    if !is_https {
        ensure!(
            host == "127.0.0.1" || host == "[::1]",
            "loopback http:// override only allows 127.0.0.1 or [::1], got '{host}'"
        );
    }

    let (path_only, _query) = match raw_tail.find('?') {
        Some(q) => (&raw_tail[..q], Some(&raw_tail[q + 1..])),
        None => (raw_tail, None),
    };
    validate_url_path(path_only)?;

    Ok(ValidatedDownloadUrl {
        is_https,
        host,
        port,
        path_and_query: raw_tail.to_string(),
        original: trimmed.to_string(),
    })
}

fn parse_authority(authority: &str, default_port: u16) -> Result<(String, u16)> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .context("unterminated IPv6 bracket in download URL")?;
        let inner = &after_open[..close];
        ensure!(!inner.is_empty(), "empty IPv6 host in download URL");
        let tail = &after_open[close + 1..];
        let port = parse_port_tail(tail, default_port)?;
        Ok((format!("[{inner}]"), port))
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in download URL host"
        );
        let (host, tail) = match authority.find(':') {
            Some(colon) => (&authority[..colon], &authority[colon..]),
            None => (authority, ""),
        };
        ensure!(!host.is_empty(), "empty host in download URL");
        let port = parse_port_tail(tail, default_port)?;
        Ok((host.to_ascii_lowercase(), port))
    }
}

fn parse_port_tail(tail: &str, default_port: u16) -> Result<u16> {
    if tail.is_empty() {
        return Ok(default_port);
    }
    let port_str = tail
        .strip_prefix(':')
        .context("unexpected trailing characters in download URL authority")?;
    ensure!(
        !port_str.is_empty() && port_str.bytes().all(|b| b.is_ascii_digit()),
        "invalid port '{port_str}' in download URL"
    );
    let port: u16 = port_str.parse().context("download URL port out of range")?;
    ensure!(port != 0, "download URL port must not be 0");
    Ok(port)
}

fn validate_url_path(path_only: &str) -> Result<()> {
    ensure!(
        path_only.starts_with('/') && path_only.len() > 1,
        "download URL path is invalid"
    );
    let lower = path_only.to_ascii_lowercase();
    for forbidden in ["%2e", "%2f", "%5c", "%00"] {
        ensure!(
            !lower.contains(forbidden),
            "download URL path contains unsafe percent-encoded sequence '{forbidden}'"
        );
    }
    for segment in path_only.split('/') {
        ensure!(
            segment != "." && segment != "..",
            "download URL path must not contain '.' or '..' traversal segments"
        );
    }
    Ok(())
}

/// Parses and validates an override manifest JSON payload.
pub fn parse_override_manifest(
    bytes: &[u8],
    allow_loopback_http: bool,
) -> Result<GemmaOverrideManifest> {
    ensure!(
        bytes.len() <= MAX_OVERRIDE_MANIFEST_BYTES,
        "Gemma override manifest exceeded {MAX_OVERRIDE_MANIFEST_BYTES} bytes"
    );
    let mut manifest: GemmaOverrideManifest =
        serde_json::from_slice(bytes).context("invalid Gemma override manifest JSON")?;
    for (label, slot) in [
        ("model", &mut manifest.model),
        ("projector", &mut manifest.projector),
        ("runtime_archive", &mut manifest.runtime_archive),
    ] {
        if let Some(asset) = slot {
            validate_download_url(&asset.url, allow_loopback_http)
                .with_context(|| format!("invalid URL for override asset '{label}'"))?;
            asset.sha256 = normalize_sha256_hex(&asset.sha256)
                .with_context(|| format!("invalid sha256 for override asset '{label}'"))?;
            ensure!(
                asset.size > 0,
                "override asset '{label}' size must be greater than zero"
            );
        }
    }
    Ok(manifest)
}

/// Fetches and validates a configurable Gemma override manifest over HTTPS (or loopback in tests).
pub fn fetch_override_manifest(
    manifest_url: &str,
    allow_loopback_http: bool,
) -> Result<GemmaOverrideManifest> {
    let parsed = validate_download_url(manifest_url, allow_loopback_http)?;
    let cancel = AtomicBool::new(false);
    let bytes = winhttp_download_bytes(
        &parsed,
        MAX_OVERRIDE_MANIFEST_BYTES,
        &cancel,
        allow_loopback_http,
    )?;
    parse_override_manifest(&bytes, allow_loopback_http)
}

/// Pure-Rust streaming SHA-256 implementation.
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    len_bytes: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5,
        0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3,
        0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc,
        0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13,
        0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3,
        0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5,
        0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
        0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];

    /// Initializes a fresh SHA-256 streaming hasher.
    pub fn new() -> Self {
        Self {
            state: Self::INIT,
            buffer: [0; 64],
            buffered: 0,
            len_bytes: 0,
        }
    }

    /// Feeds `input` bytes into the streaming digest.
    pub fn update(&mut self, mut input: &[u8]) {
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
        let (blocks, rest) = input.as_chunks::<64>();
        for block in blocks {
            Self::compress(&mut self.state, block);
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffered = rest.len();
        }
    }

    /// Finalizes and returns the 32-byte SHA-256 digest.
    pub fn finalize_bytes(mut self) -> [u8; 32] {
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

        let mut out = [0u8; 32];
        for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *slot = word.to_be_bytes();
        }
        out
    }

    /// Finalizes and returns the lowercase 64-character hexadecimal SHA-256 digest.
    pub fn finalize_hex(self) -> String {
        let bytes = self.finalize_bytes();
        let mut hex = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for (word, chunk) in w[..16].iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*chunk);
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

pub(crate) fn normalize_sha256_hex(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()),
        "SHA-256 digest must be 64 hexadecimal characters"
    );
    Ok(trimmed.to_ascii_lowercase())
}

/// Streams `path` once (refusing symlinks and cloud placeholders) and returns `(byte_len, sha256_hex)`.
pub(crate) fn sha256_file_stream(path: &Path) -> Result<(u64, String)> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect file {}", path.display()))?;
    ensure!(
        !meta.file_type().is_symlink() && meta.is_file(),
        "refusing non-regular or symlinked file {}",
        path.display()
    );
    ensure!(
        !is_non_resident_or_reparse(&meta),
        "refusing cloud placeholder or reparse point {}",
        path.display()
    );

    let mut file = open_regular_no_follow(path)?;
    let opened_meta = file
        .metadata()
        .with_context(|| format!("failed to stat opened file {}", path.display()))?;
    ensure!(
        opened_meta.is_file() && !is_non_resident_or_reparse(&opened_meta),
        "refusing non-resident or non-regular file {}",
        path.display()
    );

    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("failed reading {}", path.display()));
            }
        }
    }
    Ok((total, hasher.finalize_hex()))
}

/// Verifies `path` is a resident regular file whose exact byte size and SHA-256 match expectations.
pub fn verify_file_size_and_sha256(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<()> {
    let expected_hex = normalize_sha256_hex(expected_sha256)?;
    let meta =
        fs::symlink_metadata(path).with_context(|| format!("missing file {}", path.display()))?;
    ensure!(
        !meta.file_type().is_symlink() && meta.is_file(),
        "expected regular file at {}",
        path.display()
    );
    ensure!(
        !is_non_resident_or_reparse(&meta),
        "refusing cloud placeholder or reparse point at {}",
        path.display()
    );
    ensure!(
        meta.len() == expected_size,
        "file size mismatch for {}: expected {expected_size} bytes, found {} bytes",
        path.display(),
        meta.len()
    );

    let (read_bytes, digest) = sha256_file_stream(path)?;
    ensure!(
        read_bytes == expected_size,
        "file size changed during SHA-256 verification for {}",
        path.display()
    );
    ensure!(
        digest == expected_hex,
        "SHA-256 mismatch for {}: expected {expected_hex}, got {digest}",
        path.display()
    );
    Ok(())
}

/// Downloads `url` to `<dest>.part` via WinHTTP (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`), verifying
/// exact size and SHA-256 before applying a current-user-only DACL and atomically renaming to `dest`.
pub fn download_verified_file<F>(
    url: &str,
    dest: &Path,
    expected_size: u64,
    expected_sha256: &str,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    let parsed = validate_download_url(url, allow_loopback_http)?;
    let expected_hex = normalize_sha256_hex(expected_sha256)?;
    ensure!(expected_size > 0, "expected asset size must be non-zero");
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "asset download cancelled before start"
    );

    let spec = StreamWriteSpec {
        dest,
        expected_size: Some(expected_size),
        max_bytes: expected_size,
        expected_sha256: &expected_hex,
        total_hint: Some(expected_size),
    };
    winhttp_stream_download(&parsed, spec, cancel, allow_loopback_http, &mut on_progress)
}

pub(crate) struct StreamWriteSpec<'a> {
    pub dest: &'a Path,
    pub expected_size: Option<u64>,
    pub max_bytes: u64,
    pub expected_sha256: &'a str,
    pub total_hint: Option<u64>,
}

struct PartFileGuard {
    path: Option<PathBuf>,
}

impl PartFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn validate_dest_path(dest: &Path) -> Result<(PathBuf, OsString)> {
    ensure!(!dest.as_os_str().is_empty(), "destination path is empty");
    ensure!(
        !dest
            .components()
            .any(|component| component == Component::ParentDir),
        "destination path must not contain '..'"
    );
    let file_name = dest
        .file_name()
        .filter(|name| !name.is_empty())
        .context("destination path must have a file name")?
        .to_os_string();
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    if let Ok(meta) = fs::symlink_metadata(dest) {
        ensure!(
            !meta.is_dir() && !meta.file_type().is_symlink(),
            "destination path {} is a directory or symlink",
            dest.display()
        );
    }

    Ok((parent, file_name))
}

pub(crate) fn stream_verified_to_file(
    spec: StreamWriteSpec<'_>,
    cancel: &AtomicBool,
    read_chunk: &mut dyn FnMut(&mut [u8]) -> Result<usize>,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    use lumen_win_foundation::security::ensure_private_dir;
    use std::io::{BufWriter, Write};

    let expected_hex = normalize_sha256_hex(spec.expected_sha256)?;
    let (parent, file_name) = validate_dest_path(spec.dest)?;
    ensure_private_dir(&parent)?;

    let mut part_name = file_name;
    part_name.push(".part");
    let part_path = parent.join(&part_name);
    if part_path.exists() {
        let _ = fs::remove_file(&part_path);
    }

    let part_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .with_context(|| format!("failed to create staging file {}", part_path.display()))?;
    let mut part_guard = PartFileGuard::new(part_path.clone());
    let mut writer = BufWriter::with_capacity(64 * 1024, part_file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let total_hint = spec.total_hint.or(spec.expected_size).unwrap_or(0);
    let mut buf = [0_u8; 64 * 1024];

    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("download cancelled");
        }
        let read = read_chunk(&mut buf)?;
        if read == 0 {
            break;
        }
        let next_total = downloaded
            .checked_add(read as u64)
            .context("download size overflow")?;
        ensure!(
            next_total <= spec.max_bytes,
            "download exceeded maximum allowed size ({} bytes)",
            spec.max_bytes
        );
        if let Some(expected_size) = spec.expected_size {
            ensure!(
                next_total <= expected_size,
                "downloaded payload exceeded expected size ({expected_size} bytes)"
            );
        }
        writer
            .write_all(&buf[..read])
            .with_context(|| format!("failed writing {}", part_path.display()))?;
        hasher.update(&buf[..read]);
        downloaded = next_total;
        on_progress(downloaded, total_hint.max(downloaded));
    }

    if cancel.load(Ordering::Relaxed) {
        bail!("download cancelled");
    }

    if let Some(expected_size) = spec.expected_size {
        ensure!(
            downloaded == expected_size,
            "downloaded size mismatch: expected {expected_size} bytes, got {downloaded} bytes"
        );
    } else {
        ensure!(downloaded > 0, "downloaded file is empty");
    }

    let inner_file = writer
        .into_inner()
        .map_err(|e| anyhow::anyhow!("failed flushing {}: {}", part_path.display(), e.error()))?;
    inner_file
        .sync_all()
        .with_context(|| format!("failed syncing {}", part_path.display()))?;
    let staged_len = inner_file
        .metadata()
        .with_context(|| format!("failed stating {}", part_path.display()))?
        .len();
    drop(inner_file);

    ensure!(
        staged_len == downloaded,
        "staged file length mismatch on disk: expected {downloaded}, found {staged_len}"
    );

    let actual_hex = hasher.finalize_hex();
    ensure!(
        actual_hex == expected_hex,
        "SHA-256 verification failed: expected {expected_hex}, got {actual_hex}"
    );

    apply_private_permissions_and_rename(&part_path, spec.dest)?;
    part_guard.disarm();
    Ok(())
}

fn apply_private_permissions_and_rename(part_path: &Path, dest: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(part_path, fs::Permissions::from_mode(0o600)).with_context(|| {
            format!(
                "failed setting private 0600 permissions on {}",
                part_path.display()
            )
        })?;
        fs::rename(part_path, dest).with_context(|| {
            format!(
                "failed to atomically replace {} with {}",
                dest.display(),
                part_path.display()
            )
        })?;
        Ok(())
    }

    #[cfg(windows)]
    {
        apply_current_user_only_file_dacl(part_path)?;
        replace_file_windows(part_path, dest)?;
        Ok(())
    }
}

fn regular_resident_file_size(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || is_non_resident_or_reparse(&meta) {
        return None;
    }
    Some(meta.len())
}

#[cfg(windows)]
pub(crate) fn is_non_resident_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    let attrs = meta.file_attributes();
    (attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
        != 0
}

#[cfg(not(windows))]
pub(crate) fn is_non_resident_or_reparse(_meta: &fs::Metadata) -> bool {
    false
}

fn open_regular_no_follow(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW_NONBLOCK: i32 = 0x0100 | 0x0004;
        opts.custom_flags(O_NOFOLLOW_NONBLOCK);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW_NONBLOCK: i32 = 0o400_000 | 0o4_000;
        opts.custom_flags(O_NOFOLLOW_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL);
    }
    opts.open(path)
        .with_context(|| format!("failed to open file {}", path.display()))
}

#[cfg(windows)]
fn probe_vulkan_runtime() -> bool {
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows_core::w;

    struct ModuleGuard(HMODULE);
    impl Drop for ModuleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
            }
        }
    }

    match unsafe { LoadLibraryExW(w!("vulkan-1.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        Ok(module) => {
            let _guard = ModuleGuard(module);
            true
        }
        Err(_) => false,
    }
}

#[cfg(windows)]
fn probe_best_dxgi_adapter() -> (Option<String>, u64) {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return (None, 0);
    };

    let mut best: Option<(u64, String)> = None;
    let mut idx: u32 = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx = idx.saturating_add(1);
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
            continue;
        }
        let name_len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..name_len])
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let vram_bytes = u64::try_from(desc.DedicatedVideoMemory).unwrap_or(u64::MAX);
        if best
            .as_ref()
            .is_none_or(|(best_bytes, _)| vram_bytes > *best_bytes)
        {
            best = Some((vram_bytes, name));
        }
    }

    match best {
        Some((vram_bytes, name)) => (Some(name), vram_bytes / (1024 * 1024)),
        None => (None, 0),
    }
}

#[cfg(windows)]
fn probe_avx2_support() -> bool {
    use windows::Win32::System::Threading::{
        IsProcessorFeaturePresent, PF_AVX2_INSTRUCTIONS_AVAILABLE,
    };
    unsafe { IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE) }.as_bool()
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn apply_current_user_only_file_dacl(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_core::{BOOL, Error, HRESULT, PCWSTR, PWSTR};

    struct LocalAllocGuard(HLOCAL);
    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = windows::Win32::Foundation::LocalFree(Some(self.0));
                }
            }
        }
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(self.0);
                }
            }
        }
    }

    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .context("OpenProcessToken failed")?;
    let _token_guard = HandleGuard(token);

    let mut needed: u32 = 0;
    let first = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if let Err(err) = first
        && err.code() != HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0)
    {
        return Err(err).context("GetTokenInformation(TokenUser) size query failed");
    }
    ensure!(
        (needed as usize) >= std::mem::size_of::<TOKEN_USER>(),
        "unexpected TokenUser size: {needed}"
    );
    let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .context("GetTokenInformation(TokenUser) failed")?;

    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    ensure!(
        !token_user.User.Sid.is_invalid(),
        "current process token returned invalid user SID"
    );

    let mut sid_pwstr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }
        .context("ConvertSidToStringSidW failed")?;
    let _sid_guard = LocalAllocGuard(HLOCAL(sid_pwstr.0.cast()));
    let sid = unsafe { sid_pwstr.to_string() }
        .context("ConvertSidToStringSidW returned invalid UTF-16")?;

    let sddl = format!("D:P(A;;FA;;;{sid})");
    let sddl_w = to_wide_null(&sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR::from_raw(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .context("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;
    let _sd_guard = LocalAllocGuard(HLOCAL(sd.0));

    let mut dacl_present = BOOL(0);
    let mut dacl_defaulted = BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    unsafe { GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted) }
        .context("GetSecurityDescriptorDacl failed")?;
    ensure!(
        dacl_present.as_bool() && !dacl.is_null(),
        "security descriptor did not contain a valid DACL"
    );

    let path_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let status = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR::from_raw(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(Error::from_hresult(HRESULT::from_win32(status.0)))
            .with_context(|| format!("SetNamedSecurityInfoW failed for {}", path.display()));
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file_windows(tmp_path: &Path, dest_path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows_core::PCWSTR;

    let src_w: Vec<u16> = tmp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dest_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR::from_raw(src_w.as_ptr()),
            PCWSTR::from_raw(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .with_context(|| {
        format!(
            "failed to atomically replace {} with {}",
            dest_path.display(),
            tmp_path.display()
        )
    })
}

pub(crate) use crate::winhttp::WinHttpTimeouts;

pub(crate) fn winhttp_download_bytes(
    parsed: &ValidatedDownloadUrl,
    max_bytes: usize,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
) -> Result<Vec<u8>> {
    winhttp_download_bytes_with_timeouts(
        parsed,
        max_bytes,
        cancel,
        allow_loopback_http,
        WinHttpTimeouts::DEFAULT,
    )
}

pub(crate) fn winhttp_download_bytes_with_timeouts(
    parsed: &ValidatedDownloadUrl,
    max_bytes: usize,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    timeouts: WinHttpTimeouts,
) -> Result<Vec<u8>> {
    use crate::winhttp::{RedirectPolicy, WinHttpRequest, send_request_stream};

    timeouts.validate()?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "download cancelled before request"
    );
    let req = WinHttpRequest {
        method: "GET",
        host: &parsed.host,
        port: parsed.port,
        path: &parsed.path_and_query,
        is_https: parsed.is_https,
        user_agent: "Lumen/1.0",
        headers: &[],
        body: None,
        timeouts,
        streaming_receive_ms: None,
        redirect_policy: RedirectPolicy::HttpsOnlyNoDowngrade,
        allow_loopback_http,
    };
    let mut out = Vec::new();
    let meta = send_request_stream(
        &req,
        cancel,
        |meta| {
            ensure!(
                (200..300).contains(&meta.status),
                "download server returned HTTP {}",
                meta.status
            );
            if let Some(cl) = meta.content_length {
                ensure!(
                    cl <= max_bytes as u64,
                    "response Content-Length ({cl}) exceeds {max_bytes} bytes limit"
                );
            }
            Ok(())
        },
        |chunk| {
            ensure!(
                out.len() + chunk.len() <= max_bytes,
                "response exceeded {max_bytes} bytes limit"
            );
            out.extend_from_slice(chunk);
            Ok(true)
        },
    )?;
    ensure!(!meta.cancelled, "download cancelled");
    Ok(out)
}

pub(crate) fn winhttp_stream_download(
    parsed: &ValidatedDownloadUrl,
    spec: StreamWriteSpec<'_>,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    winhttp_stream_download_with_timeouts(
        parsed,
        spec,
        cancel,
        allow_loopback_http,
        WinHttpTimeouts::DEFAULT,
        on_progress,
    )
}

pub(crate) fn winhttp_stream_download_with_timeouts(
    parsed: &ValidatedDownloadUrl,
    spec: StreamWriteSpec<'_>,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    connect_timeouts: WinHttpTimeouts,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    use crate::winhttp::{RedirectPolicy, WinHttpRequest, send_request_stream};

    connect_timeouts.validate()?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "download cancelled before request"
    );
    let (parent, file_name) = validate_dest_path(spec.dest)?;
    let expected_sha = normalize_sha256_hex(spec.expected_sha256)?;
    ensure!(spec.max_bytes > 0, "max_bytes must be non-zero");
    if let Some(expected) = spec.expected_size {
        ensure!(expected <= spec.max_bytes, "expected size exceeds limit");
    }

    let req = WinHttpRequest {
        method: "GET",
        host: &parsed.host,
        port: parsed.port,
        path: &parsed.path_and_query,
        is_https: parsed.is_https,
        user_agent: "Lumen/1.0",
        headers: &[],
        body: None,
        timeouts: connect_timeouts,
        streaming_receive_ms: Some(WinHttpTimeouts::DEFAULT.receive_ms),
        redirect_policy: RedirectPolicy::HttpsOnlyNoDowngrade,
        allow_loopback_http,
    };

    let total_hint = std::cell::Cell::new(spec.total_hint);
    let mut part_guard: Option<PartFileGuard> = None;
    let mut part_path_final: Option<PathBuf> = None;
    let file: std::cell::RefCell<Option<std::fs::File>> = std::cell::RefCell::new(None);
    let mut hasher = Sha256::new();
    let mut written: u64 = 0;

    let meta = send_request_stream(
        &req,
        cancel,
        |meta| {
            ensure!(
                (200..300).contains(&meta.status),
                "download server returned HTTP {}",
                meta.status
            );
            if let Some(cl) = meta.content_length {
                ensure!(
                    cl <= spec.max_bytes,
                    "download Content-Length ({cl}) exceeds maximum allowed {} bytes",
                    spec.max_bytes
                );
                if let Some(expected_size) = spec.expected_size {
                    ensure!(
                        cl == expected_size,
                        "download Content-Length ({cl}) does not match expected size ({expected_size})"
                    );
                }
                if total_hint.get().is_none() {
                    total_hint.set(Some(cl));
                }
            }
            lumen_win_foundation::security::ensure_private_dir(&parent)?;
            let mut part_name = file_name.clone();
            part_name.push(".part");
            let part_path = parent.join(part_name);
            let created = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&part_path)
                .with_context(|| format!("failed to open temp download {}", part_path.display()))?;
            part_path_final = Some(part_path.clone());
            part_guard = Some(PartFileGuard::new(part_path));
            *file.borrow_mut() = Some(created);
            Ok(())
        },
        |chunk| {
            use std::io::Write;
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let next_written = written
                .checked_add(chunk.len() as u64)
                .context("download size overflow")?;
            ensure!(
                next_written <= spec.max_bytes,
                "download exceeded maximum allowed {} bytes",
                spec.max_bytes
            );
            if let Some(expected_size) = spec.expected_size {
                ensure!(
                    next_written <= expected_size,
                    "download exceeded expected size ({expected_size} bytes)"
                );
            }
            if let Some(f) = file.borrow_mut().as_mut() {
                f.write_all(chunk)
                    .context("failed to write download chunk")?;
            }
            hasher.update(chunk);
            written = next_written;
            on_progress(written, total_hint.get().unwrap_or(written));
            Ok(true)
        },
    )?;

    ensure!(
        !meta.cancelled && !cancel.load(Ordering::Relaxed),
        "download cancelled"
    );

    if let Some(mut f) = file.into_inner() {
        use std::io::Write;
        f.flush()?;
        f.sync_all()?;
    }
    if let Some(expected_size) = spec.expected_size {
        ensure!(
            written == expected_size,
            "download truncated: expected {expected_size} bytes, got {written}"
        );
    }
    let actual_sha = hasher.finalize_hex();
    ensure!(
        actual_sha == expected_sha,
        "SHA-256 mismatch for {}: expected {expected_sha}, got {actual_sha}",
        spec.dest.display()
    );
    if let (Some(mut guard), Some(part_path)) = (part_guard.take(), part_path_final.take()) {
        apply_private_permissions_and_rename(&part_path, spec.dest)?;
        guard.disarm();
    }
    Ok(())
}

#[derive(Serialize)]
struct RuntimeManifestFile {
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
struct RuntimeManifest {
    files: std::collections::BTreeMap<String, RuntimeManifestFile>,
}

struct StageDirGuard {
    path: Option<PathBuf>,
}

impl StageDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for StageDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn is_allowed_runtime_payload(name: &str) -> bool {
    name.eq_ignore_ascii_case("llama-server.exe")
        || Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        || name == "LICENSE"
        || name.starts_with("LICENSE-")
}

fn set_private_runtime_file_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("failed setting private permissions on {}", path.display()))?;
        Ok(())
    }

    #[cfg(windows)]
    {
        apply_current_user_only_file_dacl(path)
    }
}

/// Verifies and extracts a downloaded `llama.cpp` Windows runtime ZIP into `runtime_dir`,
/// writing `runtime-manifest.json` (`{"files": {...}}`) and atomically swapping the directory.
pub fn install_verified_runtime_archive(archive_path: &Path, runtime_dir: &Path) -> Result<()> {
    use lumen_win_foundation::security::ensure_private_dir;
    use std::collections::{BTreeMap, HashSet};
    use std::io::{BufReader, BufWriter, Write};
    use std::time::{SystemTime, UNIX_EPOCH};

    ensure!(
        !runtime_dir.as_os_str().is_empty(),
        "runtime directory path is empty"
    );
    ensure!(
        !runtime_dir.components().any(|c| c == Component::ParentDir),
        "runtime directory path must not contain '..'"
    );
    let dir_name = runtime_dir
        .file_name()
        .filter(|n| !n.is_empty())
        .context("runtime directory must have a directory name")?;
    let parent = runtime_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_private_dir(parent)?;

    if let Ok(meta) = fs::symlink_metadata(runtime_dir) {
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink() && !is_non_resident_or_reparse(&meta),
            "existing runtime target {} is not a local directory",
            runtime_dir.display()
        );
    }

    let archive_meta = fs::symlink_metadata(archive_path)
        .with_context(|| format!("missing runtime archive {}", archive_path.display()))?;
    ensure!(
        archive_meta.is_file()
            && !archive_meta.file_type().is_symlink()
            && !is_non_resident_or_reparse(&archive_meta),
        "runtime archive {} must be a local regular file",
        archive_path.display()
    );
    let archive_file = open_regular_no_follow(archive_path)?;
    let mut archive = zip::ZipArchive::new(BufReader::new(archive_file))
        .with_context(|| format!("open runtime archive {}", archive_path.display()))?;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage_dir = parent.join(format!(
        ".{}.staging-{}-{nonce}",
        dir_name.to_string_lossy(),
        std::process::id()
    ));
    ensure_private_dir(&stage_dir)?;
    let mut stage_guard = StageDirGuard::new(stage_dir.clone());

    let mut manifest_files: BTreeMap<String, RuntimeManifestFile> = BTreeMap::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let mut total_written: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        let raw_name = entry
            .name()
            .context("invalid UTF-8 filename in runtime archive")?
            .into_owned();
        ensure!(
            !entry.is_symlink() && entry.unix_mode().is_none_or(|m| (m & 0o170000) != 0o120000),
            "symlink entry is not allowed in runtime archive: {raw_name}"
        );
        ensure!(
            !entry.is_dir() && !raw_name.ends_with('/') && !raw_name.ends_with('\\'),
            "unexpected directory entry in runtime archive: {raw_name}"
        );
        ensure!(
            !raw_name.is_empty()
                && !raw_name.contains('\0')
                && !raw_name.contains('/')
                && !raw_name.contains('\\')
                && !raw_name.contains(':'),
            "unsafe or nested entry in runtime archive: {raw_name}"
        );
        let enclosed = entry
            .enclosed_name()
            .with_context(|| format!("unsafe runtime archive entry path: {raw_name}"))?;
        ensure!(
            matches!(
                enclosed.components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            ) && raw_name != "."
                && raw_name != "..",
            "runtime archive entry must be a flat filename: {raw_name}"
        );

        if !is_allowed_runtime_payload(&raw_name) {
            continue;
        }
        ensure!(
            seen_lower.insert(raw_name.to_ascii_lowercase()),
            "duplicate runtime archive entry: {raw_name}"
        );

        let dest_path = stage_dir.join(&raw_name);
        let out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest_path)
            .with_context(|| format!("create staged runtime file {}", dest_path.display()))?;
        let mut writer = BufWriter::new(out);
        let mut hasher = Sha256::new();
        let mut file_size: u64 = 0;

        loop {
            let n = entry
                .read(&mut buf)
                .with_context(|| format!("read runtime archive entry {raw_name}"))?;
            if n == 0 {
                break;
            }
            file_size = file_size
                .checked_add(n as u64)
                .context("runtime file size overflow")?;
            ensure!(
                file_size <= MAX_RUNTIME_FILE_BYTES,
                "runtime archive entry {raw_name} exceeds maximum file size"
            );
            total_written = total_written
                .checked_add(n as u64)
                .context("runtime archive total size overflow")?;
            ensure!(
                total_written <= MAX_RUNTIME_TOTAL_BYTES,
                "runtime archive extracted size exceeds limit"
            );
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        set_private_runtime_file_permissions(&dest_path)?;

        manifest_files.insert(
            raw_name,
            RuntimeManifestFile {
                size: file_size,
                sha256: hasher.finalize_hex(),
            },
        );
    }

    let has_server = manifest_files
        .iter()
        .any(|(name, entry)| name.eq_ignore_ascii_case("llama-server.exe") && entry.size > 0);
    ensure!(
        has_server,
        "runtime archive does not contain a non-empty llama-server.exe"
    );

    let manifest_path = stage_dir.join("runtime-manifest.json");
    let manifest_bytes = serde_json::to_vec_pretty(&RuntimeManifest {
        files: manifest_files,
    })?;
    let mut manifest_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&manifest_path)?;
    manifest_file.write_all(&manifest_bytes)?;
    manifest_file.sync_all()?;
    drop(manifest_file);
    set_private_runtime_file_permissions(&manifest_path)?;

    if fs::symlink_metadata(runtime_dir).is_ok() {
        let backup_dir = parent.join(format!(
            ".{}.old-{}-{nonce}",
            dir_name.to_string_lossy(),
            std::process::id()
        ));
        fs::rename(runtime_dir, &backup_dir).with_context(|| {
            format!(
                "move existing runtime directory {} aside",
                runtime_dir.display()
            )
        })?;
        if let Err(err) = fs::rename(&stage_dir, runtime_dir) {
            let _ = fs::rename(&backup_dir, runtime_dir);
            return Err(err).with_context(|| {
                format!("install staged runtime directory {}", runtime_dir.display())
            });
        }
        stage_guard.disarm();
        let _ = fs::remove_dir_all(&backup_dir);
    } else {
        fs::rename(&stage_dir, runtime_dir).with_context(|| {
            format!("install staged runtime directory {}", runtime_dir.display())
        })?;
        stage_guard.disarm();
    }

    Ok(())
}

/// Asset kind recognized and verified during offline Gemma 2 import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfflineGemmaImportKind {
    Model,
    Projector,
    RuntimeArchive,
}

fn copy_verified_file_atomic(
    src_path: &Path,
    dest: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<()> {
    let mut src_file = open_regular_no_follow(src_path)?;
    let opened_meta = src_file
        .metadata()
        .with_context(|| format!("failed to stat opened file {}", src_path.display()))?;
    ensure!(
        opened_meta.is_file() && !is_non_resident_or_reparse(&opened_meta),
        "refusing non-resident or non-regular file {}",
        src_path.display()
    );
    let cancel = AtomicBool::new(false);
    let spec = StreamWriteSpec {
        dest,
        expected_size: Some(expected_size),
        max_bytes: expected_size,
        expected_sha256,
        total_hint: Some(expected_size),
    };
    let mut read_chunk = |buf: &mut [u8]| -> Result<usize> {
        loop {
            match src_file.read(buf) {
                Ok(n) => return Ok(n),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("failed reading {}", src_path.display()));
                }
            }
        }
    };
    let mut on_progress = |_done: u64, _total: u64| {};
    stream_verified_to_file(spec, &cancel, &mut read_chunk, &mut on_progress)
}

fn import_offline_gemma_asset_with_specs(
    src_path: &Path,
    home: &Path,
    model_spec: (u64, &str),
    projector_spec: (u64, &str),
    cpu_runtime_spec: (u64, &str),
    vulkan_runtime_spec: (u64, &str),
) -> Result<OfflineGemmaImportKind> {
    ensure!(!home.as_os_str().is_empty(), "Gemma home path is empty");
    ensure!(
        !home.components().any(|c| c == Component::ParentDir),
        "Gemma home path must not contain '..'"
    );
    if let Ok(meta) = fs::symlink_metadata(home) {
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink() && !is_non_resident_or_reparse(&meta),
            "Gemma home {} is not a local directory",
            home.display()
        );
    }

    let (byte_size, sha256_hex) = sha256_file_stream(src_path)?;
    let model_sha = normalize_sha256_hex(model_spec.1)?;
    let projector_sha = normalize_sha256_hex(projector_spec.1)?;
    let cpu_sha = normalize_sha256_hex(cpu_runtime_spec.1)?;
    let vulkan_sha = normalize_sha256_hex(vulkan_runtime_spec.1)?;

    if byte_size == model_spec.0 && sha256_hex == model_sha {
        copy_verified_file_atomic(
            src_path,
            &home.join(GEMMA_MODEL_FILENAME),
            model_spec.0,
            &model_sha,
        )?;
        return Ok(OfflineGemmaImportKind::Model);
    }
    if byte_size == projector_spec.0 && sha256_hex == projector_sha {
        copy_verified_file_atomic(
            src_path,
            &home.join(GEMMA_PROJECTOR_FILENAME),
            projector_spec.0,
            &projector_sha,
        )?;
        return Ok(OfflineGemmaImportKind::Projector);
    }
    if (byte_size == cpu_runtime_spec.0 && sha256_hex == cpu_sha)
        || (byte_size == vulkan_runtime_spec.0 && sha256_hex == vulkan_sha)
    {
        install_verified_runtime_archive(src_path, &home.join("runtime"))?;
        return Ok(OfflineGemmaImportKind::RuntimeArchive);
    }

    bail!(
        "offline asset {} failed verification (size={byte_size} bytes, sha256={sha256_hex}); expected pinned model, projector, or Windows llama.cpp runtime archive",
        src_path.display()
    );
}

/// Verifies a locally staged offline Gemma 2 asset (model, projector, or Windows runtime archive)
/// by streaming its byte size and SHA-256 once before atomically installing it into `home`.
pub fn import_offline_gemma_asset(src_path: &Path, home: &Path) -> Result<OfflineGemmaImportKind> {
    let (_, cpu_size, cpu_sha) = runtime_archive_spec(&HardwareCapability {
        vulkan_available: false,
        gpu_name: None,
        vram_mb: 0,
        avx2_available: false,
        recommended_backend: compute_recommended_backend(false, false),
    });
    let (_, vulkan_size, vulkan_sha) = runtime_archive_spec(&HardwareCapability {
        vulkan_available: true,
        gpu_name: Some("Vulkan".to_string()),
        vram_mb: 0,
        avx2_available: false,
        recommended_backend: compute_recommended_backend(true, true),
    });
    import_offline_gemma_asset_with_specs(
        src_path,
        home,
        (GEMMA_MODEL_SIZE, GEMMA_MODEL_SHA256),
        (GEMMA_PROJECTOR_SIZE, GEMMA_PROJECTOR_SHA256),
        (cpu_size, cpu_sha),
        (vulkan_size, vulkan_sha),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-gemma-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        h.finalize_hex()
    }

    #[test]
    fn pinned_constants_match_gemma_assets_json_and_mirror_urls() {
        let raw = include_str!("../../../../scripts/gemma-assets.json");
        let parsed: serde_json::Value = serde_json::from_str(raw).expect("valid gemma-assets.json");
        assert_eq!(parsed["model"]["name"], GEMMA_MODEL_FILENAME);
        assert_eq!(parsed["model"]["revision"], GEMMA_MODEL_REVISION);
        assert_eq!(parsed["model"]["size"], GEMMA_MODEL_SIZE);
        assert_eq!(parsed["model"]["sha256"], GEMMA_MODEL_SHA256);

        assert_eq!(parsed["image_projector"]["name"], GEMMA_PROJECTOR_FILENAME);
        assert_eq!(
            parsed["image_projector"]["revision"],
            GEMMA_PROJECTOR_REVISION
        );
        assert_eq!(parsed["image_projector"]["size"], GEMMA_PROJECTOR_SIZE);
        assert_eq!(parsed["image_projector"]["sha256"], GEMMA_PROJECTOR_SHA256);

        assert!(
            model_download_url(GemmaMirror::HuggingFace)
                .starts_with("https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/")
        );
        assert!(
            model_download_url(GemmaMirror::HfMirror)
                .starts_with("https://hf-mirror.com/ggml-org/embeddinggemma-2-GGUF/")
        );
        assert!(
            projector_download_url(GemmaMirror::HuggingFace).ends_with(GEMMA_PROJECTOR_FILENAME)
        );
        assert!(projector_download_url(GemmaMirror::HfMirror).ends_with(GEMMA_PROJECTOR_FILENAME));
    }

    #[test]
    fn hardware_capability_struct_and_backend_selection_invariants() {
        assert_eq!(compute_recommended_backend(true, true), "vulkan");
        assert_eq!(compute_recommended_backend(true, false), "cpu_avx2");
        assert_eq!(compute_recommended_backend(false, true), "cpu_avx2");
        assert_eq!(compute_recommended_backend(false, false), "cpu_avx2");

        let cap = detect_hardware_capability();
        assert!(
            cap.recommended_backend == "vulkan" || cap.recommended_backend == "cpu_avx2",
            "unexpected backend: {}",
            cap.recommended_backend
        );
        if cap.recommended_backend == "vulkan" {
            assert!(cap.vulkan_available && cap.gpu_name.is_some());
        }
    }

    #[test]
    fn pure_rust_sha256_matches_nist_vectors_and_streaming() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );

        let big = vec![0x5A_u8; 200_000];
        let mut h = Sha256::new();
        for chunk in big.chunks(777) {
            h.update(chunk);
        }
        assert_eq!(h.finalize_hex(), sha256_hex(&big));
    }

    #[test]
    fn verify_file_size_and_sha256_accepts_valid_and_rejects_tampered() {
        let dir = unique_temp_dir("verify");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("asset.gguf");
        let bytes = b"lumen-gemma-test-payload-0123456789";
        fs::write(&file, bytes).unwrap();
        let expected_sha = sha256_hex(bytes);

        verify_file_size_and_sha256(&file, bytes.len() as u64, &expected_sha)
            .expect("exact match passes");
        verify_file_size_and_sha256(
            &file,
            bytes.len() as u64,
            &expected_sha.to_ascii_uppercase(),
        )
        .expect("uppercase SHA-256 passes");

        // Wrong size fails before/during verification.
        assert!(verify_file_size_and_sha256(&file, bytes.len() as u64 + 1, &expected_sha).is_err());

        // Tampered content with same size fails SHA-256 check.
        let mut tampered = bytes.to_vec();
        tampered[0] ^= 0xFF;
        fs::write(&file, &tampered).unwrap();
        let err = verify_file_size_and_sha256(&file, bytes.len() as u64, &expected_sha)
            .unwrap_err()
            .to_string();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_gemma_home_is_read_only_and_detects_present_assets() {
        let root = unique_temp_dir("inspect");
        let missing_home = root.join("never-created");
        let empty_status = inspect_gemma_home(&missing_home);
        assert!(!missing_home.exists(), "inspect must never create dirs");
        assert!(!empty_status.has_model);
        assert!(!empty_status.has_projector);
        assert!(!empty_status.has_runtime);
        assert_eq!(empty_status.expected_model_size, GEMMA_MODEL_SIZE);
        assert_eq!(empty_status.expected_projector_size, GEMMA_PROJECTOR_SIZE);

        fs::create_dir_all(missing_home.join("runtime")).unwrap();
        fs::write(missing_home.join("runtime").join("llama-server.exe"), b"MZ").unwrap();
        // Wrong size model should not mark has_model true, though model_size_bytes is reported.
        fs::write(missing_home.join(GEMMA_MODEL_FILENAME), b"partial").unwrap();

        let partial = inspect_gemma_home(&missing_home);
        assert!(!partial.has_model);
        assert_eq!(partial.model_size_bytes, Some(7));
        assert!(!partial.has_projector);
        assert!(partial.has_runtime);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn url_validation_enforces_https_and_loopback_override() {
        let valid = validate_download_url(GEMMA_HF_MODEL_URL, false).expect("HF https allowed");
        assert!(valid.is_https);
        assert_eq!(valid.host, "huggingface.co");
        assert_eq!(valid.port, 443);

        // Plain HTTP rejected by default, even on loopback.
        assert!(validate_download_url("http://127.0.0.1:8080/model.gguf", false).is_err());
        assert!(validate_download_url("http://[::1]:8080/model.gguf", false).is_err());
        assert!(validate_download_url("http://example.com/model.gguf", false).is_err());
        assert!(validate_download_url("http://example.com/model.gguf", true).is_err());
        assert!(validate_download_url("http://localhost:8080/model.gguf", true).is_err());
        assert!(validate_download_url("file:///C:/evil.gguf", true).is_err());

        // Loopback HTTP allowed ONLY when explicit flag is true.
        let lb4 = validate_download_url("http://127.0.0.1:8080/model.gguf", true).unwrap();
        assert!(!lb4.is_https);
        assert_eq!(lb4.host, "127.0.0.1");
        assert_eq!(lb4.port, 8080);

        let lb6 = validate_download_url("http://[::1]:9000/model.gguf", true).unwrap();
        assert!(!lb6.is_https);
        assert_eq!(lb6.host, "[::1]");
        assert_eq!(lb6.port, 9000);

        // Reject traversal, userinfo, whitespace, and backslashes.
        assert!(validate_download_url("https://huggingface.co/../evil.gguf", false).is_err());
        assert!(validate_download_url("https://huggingface.co/%2e%2e/evil.gguf", false).is_err());
        assert!(validate_download_url("https://user@huggingface.co/model.gguf", false).is_err());
        assert!(validate_download_url("https://huggingface.co/a\\b.gguf", false).is_err());
        assert!(validate_download_url("https://huggingface.co/model.gguf#frag", false).is_err());
    }

    #[test]
    fn override_manifest_validation_respects_https_and_size_rules() {
        let sha = "a".repeat(64);
        let good = format!(
            r#"{{
                "model": {{ "url": "https://mirror.example.com/model.gguf", "sha256": "{sha}", "size": 1234 }}
            }}"#
        );
        let parsed = parse_override_manifest(good.as_bytes(), false).expect("valid manifest");
        assert_eq!(parsed.model.unwrap().size, 1234);

        let bad_http = format!(
            r#"{{
                "model": {{ "url": "http://127.0.0.1:8080/model.gguf", "sha256": "{sha}", "size": 1234 }}
            }}"#
        );
        assert!(parse_override_manifest(bad_http.as_bytes(), false).is_err());
        assert!(parse_override_manifest(bad_http.as_bytes(), true).is_ok());

        let zero_size = format!(
            r#"{{
                "model": {{ "url": "https://mirror.example.com/model.gguf", "sha256": "{sha}", "size": 0 }}
            }}"#
        );
        assert!(parse_override_manifest(zero_size.as_bytes(), false).is_err());
    }

    #[test]
    fn streaming_download_verifies_hash_cancels_cleanly_and_never_leaves_part_files() {
        let dir = unique_temp_dir("stream");
        let dest = dir.join("Gemma2").join("test-model.gguf");
        let payload = vec![0x42_u8; 150_000];
        let expected_sha = sha256_hex(&payload);
        let cancel = AtomicBool::new(false);

        let mut cursor = Cursor::new(payload.clone());
        let mut progress_events = Vec::new();
        stream_verified_to_file(
            StreamWriteSpec {
                dest: &dest,
                expected_size: Some(payload.len() as u64),
                max_bytes: payload.len() as u64,
                expected_sha256: &expected_sha,
                total_hint: Some(payload.len() as u64),
            },
            &cancel,
            &mut |buf| {
                let take = buf.len().min(32_768);
                Ok(cursor.read(&mut buf[..take])?)
            },
            &mut |done, total| progress_events.push((done, total)),
        )
        .expect("verified stream succeeds");

        assert_eq!(fs::read(&dest).unwrap(), payload);
        assert!(!dest.with_file_name("test-model.gguf.part").exists());
        assert!(progress_events.last().is_some_and(
            |&(done, total)| done == payload.len() as u64 && total == payload.len() as u64
        ));

        // Tampered payload fails SHA-256 BEFORE replacing existing valid destination.
        let mut tampered = payload.clone();
        tampered[100] ^= 0x01;
        let mut bad_cursor = Cursor::new(tampered);
        let err = stream_verified_to_file(
            StreamWriteSpec {
                dest: &dest,
                expected_size: Some(payload.len() as u64),
                max_bytes: payload.len() as u64,
                expected_sha256: &expected_sha,
                total_hint: Some(payload.len() as u64),
            },
            &cancel,
            &mut |buf| Ok(bad_cursor.read(buf)?),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("SHA-256 verification failed"));
        assert_eq!(fs::read(&dest).unwrap(), payload);
        assert!(!dest.with_file_name("test-model.gguf.part").exists());

        // Mid-stream cancellation cleans up .part file and preserves dest.
        let cancel_mid = AtomicBool::new(false);
        let mut cancel_cursor = Cursor::new(payload.clone());
        let mut chunks_read = 0usize;
        let cancel_err = stream_verified_to_file(
            StreamWriteSpec {
                dest: &dest,
                expected_size: Some(payload.len() as u64),
                max_bytes: payload.len() as u64,
                expected_sha256: &expected_sha,
                total_hint: Some(payload.len() as u64),
            },
            &cancel_mid,
            &mut |buf| {
                chunks_read += 1;
                if chunks_read == 2 {
                    cancel_mid.store(true, Ordering::Relaxed);
                }
                let take = buf.len().min(32_768);
                Ok(cancel_cursor.read(&mut buf[..take])?)
            },
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(cancel_err.to_string().contains("cancelled"));
        assert!(!dest.with_file_name("test-model.gguf.part").exists());

        // Cancelled before start fails immediately even via download_verified_file.
        let pre_cancel = AtomicBool::new(true);
        let pre_err = download_verified_file(
            GEMMA_HF_MODEL_URL,
            &dest,
            GEMMA_MODEL_SIZE,
            GEMMA_MODEL_SHA256,
            &pre_cancel,
            false,
            |_, _| {},
        )
        .unwrap_err();
        assert!(pre_err.to_string().contains("cancelled"));

        // Plain HTTP URL is rejected before download starts.
        assert!(
            download_verified_file(
                "http://127.0.0.1:8080/model.gguf",
                &dest,
                16,
                &"a".repeat(64),
                &cancel,
                false,
                |_, _| {},
            )
            .is_err()
        );

        #[cfg(unix)]
        {
            let link = dir.join("symlink-asset.gguf");
            std::os::unix::fs::symlink(&dest, &link).unwrap();
            assert!(
                verify_file_size_and_sha256(&link, payload.len() as u64, &expected_sha).is_err()
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    enum SyntheticZipEntry<'a> {
        File(&'a str, &'a [u8]),
        Dir(&'a str),
        Symlink(&'a str, &'a str),
    }

    fn write_synthetic_zip(path: &Path, entries: &[SyntheticZipEntry<'_>]) {
        use std::io::Write;
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for entry in entries {
            match entry {
                SyntheticZipEntry::Dir(name) => {
                    zip.add_directory(*name, opts).unwrap();
                }
                SyntheticZipEntry::File(name, bytes) => {
                    zip.start_file(*name, opts).unwrap();
                    zip.write_all(bytes).unwrap();
                }
                SyntheticZipEntry::Symlink(name, target) => {
                    zip.add_symlink(*name, *target, opts).unwrap();
                }
            }
        }
        zip.finish().unwrap();
    }

    #[test]
    fn runtime_archive_spec_selects_pinned_vulkan_and_cpu_archives() {
        let vulkan = HardwareCapability {
            vulkan_available: true,
            gpu_name: Some("Adapter".to_string()),
            vram_mb: 8192,
            avx2_available: true,
            recommended_backend: "vulkan".to_string(),
        };
        assert_eq!(
            runtime_archive_spec(&vulkan),
            (
                "https://github.com/ggml-org/llama.cpp/releases/download/b11457/llama-b11457-bin-win-vulkan-x64.zip",
                33_377_746,
                "d01301582c711a69b9747b5984710d6ca99e57d95f680d3d33753cec570b4cb6",
            )
        );

        let cpu = HardwareCapability {
            vulkan_available: false,
            gpu_name: None,
            vram_mb: 0,
            avx2_available: true,
            recommended_backend: "cpu_avx2".to_string(),
        };
        assert_eq!(
            runtime_archive_spec(&cpu),
            (
                "https://github.com/ggml-org/llama.cpp/releases/download/b11457/llama-b11457-bin-win-cpu-x64.zip",
                19_436_652,
                "ed20ed40e10c04d0853d8acf8700f0e6c1bb8212f0cc70c3a0da13dcbbc1b802",
            )
        );
    }

    #[test]
    fn install_verified_runtime_archive_extracts_manifest_and_rejects_unsafe_archives() {
        let dir = unique_temp_dir("runtime-install");
        fs::create_dir_all(&dir).unwrap();
        let runtime_dir = dir.join("Gemma2").join("runtime");

        // 1. Valid synthetic zip extracts llama-server.exe, *.dll, and LICENSE; skips unrelated extra binaries;
        //    writes runtime-manifest.json matching src/gemma.rs::read_win_runtime_manifest.
        let valid_zip = dir.join("valid-runtime.zip");
        let exe_bytes = b"MZ-synthetic-llama-server";
        let dll_bytes = b"MZ-synthetic-ggml-dll";
        let license_bytes = b"MIT License";
        write_synthetic_zip(
            &valid_zip,
            &[
                SyntheticZipEntry::File("llama-server.exe", exe_bytes),
                SyntheticZipEntry::File("ggml.dll", dll_bytes),
                SyntheticZipEntry::File("LICENSE", license_bytes),
                SyntheticZipEntry::File("llama-cli.exe", b"ignored-extra-tool"),
            ],
        );

        install_verified_runtime_archive(&valid_zip, &runtime_dir)
            .expect("valid runtime zip installs cleanly");

        assert_eq!(
            fs::read(runtime_dir.join("llama-server.exe")).unwrap(),
            exe_bytes
        );
        assert_eq!(fs::read(runtime_dir.join("ggml.dll")).unwrap(), dll_bytes);
        assert_eq!(
            fs::read(runtime_dir.join("LICENSE")).unwrap(),
            license_bytes
        );
        assert!(!runtime_dir.join("llama-cli.exe").exists());

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(runtime_dir.join("runtime-manifest.json")).unwrap())
                .unwrap();
        let files = manifest["files"]
            .as_object()
            .expect("manifest.files object");
        assert_eq!(files.len(), 3);
        assert_eq!(files["llama-server.exe"]["size"], exe_bytes.len() as u64);
        assert_eq!(files["llama-server.exe"]["sha256"], sha256_hex(exe_bytes));
        assert_eq!(files["ggml.dll"]["size"], dll_bytes.len() as u64);
        assert_eq!(files["ggml.dll"]["sha256"], sha256_hex(dll_bytes));
        assert_eq!(files["LICENSE"]["size"], license_bytes.len() as u64);
        assert_eq!(files["LICENSE"]["sha256"], sha256_hex(license_bytes));

        // 2. Reject traversal (`..`), nested dirs, symlinks, and missing llama-server.exe
        //    without disturbing the previously installed valid runtime directory.
        let traversal_zip = dir.join("traversal.zip");
        write_synthetic_zip(
            &traversal_zip,
            &[
                SyntheticZipEntry::File("llama-server.exe", exe_bytes),
                SyntheticZipEntry::File("../escape.dll", b"bad"),
            ],
        );
        assert!(install_verified_runtime_archive(&traversal_zip, &runtime_dir).is_err());

        let nested_zip = dir.join("nested.zip");
        write_synthetic_zip(
            &nested_zip,
            &[
                SyntheticZipEntry::Dir("sub/"),
                SyntheticZipEntry::File("sub/llama-server.exe", exe_bytes),
            ],
        );
        assert!(install_verified_runtime_archive(&nested_zip, &runtime_dir).is_err());

        let symlink_zip = dir.join("symlink.zip");
        write_synthetic_zip(
            &symlink_zip,
            &[
                SyntheticZipEntry::File("llama-server.exe", exe_bytes),
                SyntheticZipEntry::Symlink("evil.dll", "/etc/passwd"),
            ],
        );
        assert!(install_verified_runtime_archive(&symlink_zip, &runtime_dir).is_err());

        let missing_exe_zip = dir.join("no-server.zip");
        write_synthetic_zip(
            &missing_exe_zip,
            &[SyntheticZipEntry::File("ggml.dll", dll_bytes)],
        );
        assert!(install_verified_runtime_archive(&missing_exe_zip, &runtime_dir).is_err());

        // Existing valid installation must still be intact.
        assert_eq!(
            fs::read(runtime_dir.join("llama-server.exe")).unwrap(),
            exe_bytes
        );
        assert!(runtime_dir.join("runtime-manifest.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_offline_gemma_asset_classifies_installs_and_rejects_unverified_files() {
        let dir = unique_temp_dir("offline-import");
        let staging = dir.join("staging");
        let home = dir.join("Gemma2");
        fs::create_dir_all(&staging).unwrap();

        // Unverified file is rejected with clear size/sha256 mismatch and leaves `home` untouched.
        let bogus_path = staging.join(GEMMA_MODEL_FILENAME);
        fs::write(&bogus_path, b"not-a-real-gemma-model").unwrap();
        let err = import_offline_gemma_asset(&bogus_path, &home).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("size=22"), "unexpected error: {msg}");
        assert!(msg.contains("sha256="), "unexpected error: {msg}");
        assert!(!home.exists());

        // Symlink source is rejected without copying.
        #[cfg(unix)]
        {
            let link_path = staging.join("symlink-model.gguf");
            std::os::unix::fs::symlink(&bogus_path, &link_path).unwrap();
            assert!(import_offline_gemma_asset(&link_path, &home).is_err());
            assert!(!home.exists());
        }

        // Verify Model, Projector, and RuntimeArchive classification regardless of source filename.
        let model_bytes = b"offline-model-payload";
        let projector_bytes = b"offline-projector-payload";
        let cpu_zip_path = staging.join("arbitrary-cpu.bin");
        write_synthetic_zip(
            &cpu_zip_path,
            &[SyntheticZipEntry::File("llama-server.exe", b"MZ-server")],
        );
        let cpu_zip_bytes = fs::read(&cpu_zip_path).unwrap();
        let vulkan_zip_bytes = b"unused-vulkan-zip-placeholder";

        let model_src = staging.join("download-1.tmp");
        let projector_src = staging.join("download-2.tmp");
        fs::write(&model_src, model_bytes).unwrap();
        fs::write(&projector_src, projector_bytes).unwrap();

        let model_spec = (model_bytes.len() as u64, sha256_hex(model_bytes));
        let projector_spec = (projector_bytes.len() as u64, sha256_hex(projector_bytes));
        let cpu_spec = (cpu_zip_bytes.len() as u64, sha256_hex(&cpu_zip_bytes));
        let vulkan_spec = (vulkan_zip_bytes.len() as u64, sha256_hex(vulkan_zip_bytes));

        assert_eq!(
            import_offline_gemma_asset_with_specs(
                &model_src,
                &home,
                (model_spec.0, &model_spec.1),
                (projector_spec.0, &projector_spec.1),
                (cpu_spec.0, &cpu_spec.1),
                (vulkan_spec.0, &vulkan_spec.1),
            )
            .unwrap(),
            OfflineGemmaImportKind::Model
        );
        assert_eq!(
            fs::read(home.join(GEMMA_MODEL_FILENAME)).unwrap(),
            model_bytes
        );

        assert_eq!(
            import_offline_gemma_asset_with_specs(
                &projector_src,
                &home,
                (model_spec.0, &model_spec.1),
                (projector_spec.0, &projector_spec.1),
                (cpu_spec.0, &cpu_spec.1),
                (vulkan_spec.0, &vulkan_spec.1),
            )
            .unwrap(),
            OfflineGemmaImportKind::Projector
        );
        assert_eq!(
            fs::read(home.join(GEMMA_PROJECTOR_FILENAME)).unwrap(),
            projector_bytes
        );

        assert_eq!(
            import_offline_gemma_asset_with_specs(
                &cpu_zip_path,
                &home,
                (model_spec.0, &model_spec.1),
                (projector_spec.0, &projector_spec.1),
                (cpu_spec.0, &cpu_spec.1),
                (vulkan_spec.0, &vulkan_spec.1),
            )
            .unwrap(),
            OfflineGemmaImportKind::RuntimeArchive
        );
        assert_eq!(
            fs::read(home.join("runtime").join("llama-server.exe")).unwrap(),
            b"MZ-server"
        );
        assert!(home.join("runtime").join("runtime-manifest.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_hardware_advice_tiers_discrete_igpu_and_low_ram() {
        // 16 GB discrete GPU + 64 GB RAM -> recommended
        assert_eq!(classify_hardware_advice(true, 16_384, 64), "recommended");
        // 4 GB discrete GPU (DXGI ~3960 MB) + 16 GB RAM -> recommended
        assert_eq!(classify_hardware_advice(true, 3_960, 16), "recommended");
        // 2 GB Vulkan GPU + 16 GB RAM -> caution
        assert_eq!(classify_hardware_advice(true, 2_048, 16), "caution");
        // Integrated GPU (128 MB dedicated VRAM) + 16 GB RAM -> not_recommended
        assert_eq!(classify_hardware_advice(true, 128, 16), "not_recommended");
        // 8 GB RAM host even with GPU -> not_recommended
        assert_eq!(classify_hardware_advice(true, 8_192, 8), "not_recommended");
        // CPU-only host -> not_recommended
        assert_eq!(classify_hardware_advice(false, 0, 32), "not_recommended");
    }

    fn seed_managed_gemma_home(
        home: &Path,
        with_model: bool,
        with_projector: bool,
        with_runtime: bool,
    ) {
        fs::create_dir_all(home).unwrap();
        if with_model {
            fs::write(home.join(GEMMA_MODEL_FILENAME), b"model-payload-bytes").unwrap();
        }
        if with_projector {
            fs::write(home.join(GEMMA_PROJECTOR_FILENAME), b"projector-payload").unwrap();
        }
        if with_runtime {
            let rt = home.join("runtime");
            fs::create_dir_all(&rt).unwrap();
            fs::write(rt.join("llama-server.exe"), b"MZ-server-bin").unwrap();
            fs::write(rt.join("ggml.dll"), b"MZ-dll").unwrap();
        }
        fs::write(home.join(VERIFICATION_CACHE_FILENAME), b"{}").unwrap();
    }

    #[test]
    fn uninstall_gemma_assets_handles_dependencies_orphan_runtime_and_preserves_user_files() {
        let root = unique_temp_dir("uninstall-matrix");
        fs::create_dir_all(&root).unwrap();

        // 1. Removing image model preserves text model and runtime.
        let home1 = root.join("img-only");
        seed_managed_gemma_home(&home1, true, true, true);
        let rt_size = inspect_gemma_home(&home1).runtime_size_bytes;
        assert_eq!(
            rt_size,
            b"MZ-server-bin".len() as u64 + b"MZ-dll".len() as u64
        );
        let rep1 = uninstall_gemma_assets(&home1, GemmaUninstallTarget::Image).unwrap();
        assert!(!rep1.removed_model);
        assert!(rep1.removed_projector);
        assert!(!rep1.removed_runtime);
        assert!(home1.join(GEMMA_MODEL_FILENAME).exists());
        assert!(!home1.join(GEMMA_PROJECTOR_FILENAME).exists());
        assert!(home1.join("runtime").join("llama-server.exe").exists());
        assert!(!home1.join(VERIFICATION_CACHE_FILENAME).exists());
        assert_eq!(
            rep1.reclaimed_bytes,
            b"projector-payload".len() as u64 + b"{}".len() as u64
        );

        // 2. Removing text model cascades image projector, runtime, cache, and empty home.
        let home2 = root.join("text-cascade");
        seed_managed_gemma_home(&home2, true, true, true);
        let rep2 = uninstall_gemma_assets(&home2, GemmaUninstallTarget::Text).unwrap();
        assert!(rep2.removed_model && rep2.removed_projector && rep2.removed_runtime);
        assert!(!home2.exists());

        // 3. Removing image model when text model is absent cleans up orphaned runtime.
        let home3 = root.join("img-orphan");
        seed_managed_gemma_home(&home3, false, true, true);
        let rep3 = uninstall_gemma_assets(&home3, GemmaUninstallTarget::Image).unwrap();
        assert!(!rep3.removed_model && rep3.removed_projector && rep3.removed_runtime);
        assert!(!home3.exists());

        // 4. Unrelated user file inside Gemma2/ is preserved and keeps home directory.
        let home4 = root.join("user-notes");
        seed_managed_gemma_home(&home4, true, true, true);
        fs::write(home4.join("my-notes.txt"), b"keep me").unwrap();
        let rep4 = uninstall_gemma_assets(&home4, GemmaUninstallTarget::All).unwrap();
        assert!(rep4.removed_model && rep4.removed_projector && rep4.removed_runtime);
        assert!(home4.join("my-notes.txt").exists());
        assert!(!home4.join("runtime").exists());

        // 5. Missing home is a safe no-op.
        let missing = root.join("does-not-exist");
        let rep5 = uninstall_gemma_assets(&missing, GemmaUninstallTarget::All).unwrap();
        assert_eq!(rep5, GemmaUninstallReport::default());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_gemma_assets_refuses_symlinks_and_junctions_without_deleting_targets() {
        let root = unique_temp_dir("uninstall-escape");
        let external = root.join("external");
        fs::create_dir_all(&external).unwrap();
        let victim_file = external.join("victim.bin");
        fs::write(&victim_file, b"do-not-delete").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlinked home directory.
            let linked_home = root.join("linked-home");
            symlink(&external, &linked_home).unwrap();
            assert!(uninstall_gemma_assets(&linked_home, GemmaUninstallTarget::All).is_err());
            assert!(victim_file.exists());

            // Symlinked model file inside real home.
            let home_model_link = root.join("home-model-link");
            seed_managed_gemma_home(&home_model_link, false, true, true);
            symlink(&victim_file, home_model_link.join(GEMMA_MODEL_FILENAME)).unwrap();
            assert!(uninstall_gemma_assets(&home_model_link, GemmaUninstallTarget::Text).is_err());
            assert!(victim_file.exists());
            assert!(home_model_link.join(GEMMA_PROJECTOR_FILENAME).exists());

            // Symlinked runtime directory inside real home.
            let home_rt_link = root.join("home-rt-link");
            seed_managed_gemma_home(&home_rt_link, true, false, false);
            symlink(&external, home_rt_link.join("runtime")).unwrap();
            assert!(uninstall_gemma_assets(&home_rt_link, GemmaUninstallTarget::Text).is_err());
            assert!(victim_file.exists());
            assert!(home_rt_link.join(GEMMA_MODEL_FILENAME).exists());

            // Symlinked file inside real runtime directory.
            let home_rt_child = root.join("home-rt-child");
            seed_managed_gemma_home(&home_rt_child, true, false, true);
            symlink(
                &victim_file,
                home_rt_child.join("runtime").join("escape.dll"),
            )
            .unwrap();
            assert!(uninstall_gemma_assets(&home_rt_child, GemmaUninstallTarget::Text).is_err());
            assert!(victim_file.exists());
            assert!(home_rt_child.join(GEMMA_MODEL_FILENAME).exists());
        }

        #[cfg(windows)]
        {
            // Directory junctions do not require admin/Developer Mode on Windows CI runners.
            let junction_home = root.join("junction-home");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction_home)
                .arg(&external)
                .status()
                .expect("spawn mklink /J");
            if status.success() {
                assert!(uninstall_gemma_assets(&junction_home, GemmaUninstallTarget::All).is_err());
                assert!(victim_file.exists());
            }

            let home_rt_junction = root.join("home-rt-junction");
            seed_managed_gemma_home(&home_rt_junction, true, false, false);
            let rt_junction = home_rt_junction.join("runtime");
            let status_rt = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&rt_junction)
                .arg(&external)
                .status()
                .expect("spawn mklink /J for runtime");
            if status_rt.success() {
                assert!(
                    uninstall_gemma_assets(&home_rt_junction, GemmaUninstallTarget::Text).is_err()
                );
                assert!(victim_file.exists());
                assert!(home_rt_junction.join(GEMMA_MODEL_FILENAME).exists());
            }
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn retry_fs_op_recovers_transient_sharing_error_and_propagates_persistent_error() {
        let mut attempts = 0usize;
        retry_fs_op(&[1, 1, 1], || {
            attempts += 1;
            if attempts < 3 {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"))
            } else {
                Ok(())
            }
        })
        .expect("expected transient error to recover on 3rd attempt");
        assert_eq!(attempts, 3);

        let mut fail_attempts = 0usize;
        let err = retry_fs_op(&[1, 1], || {
            fail_attempts += 1;
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "still locked",
            ))
        })
        .unwrap_err();
        assert_eq!(fail_attempts, 3);
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }
}
