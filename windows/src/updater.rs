//! Signed-URL HTTPS Windows release checking, SHA-256 installer download, and verified launch.

use crate::gemma_runtime::{
    StreamWriteSpec, WinHttpTimeouts, is_non_resident_or_reparse, normalize_sha256_hex,
    sha256_file_stream, verify_file_size_and_sha256, winhttp_download_bytes_with_timeouts,
    winhttp_stream_download_with_timeouts,
};
use crate::settings::UpdateChannel;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering as CmpOrdering;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub use crate::gemma_runtime::{ValidatedDownloadUrl, validate_download_url};
pub use lumen_domain::crypto::base64_decode_strict as decode_base64_strict;
pub use lumen_domain::update_envelope::{
    AntiRollbackState, DeltaPatchMetadata, PreIdentifier, SemVer, SignedUpdateEnvelope,
    UpdateDecision, UpdatePayload, compare_version_and_build, parse_build_number, parse_semver,
};

/// Default GitHub Releases manifest feed URL for Windows Lumen builds.
pub const DEFAULT_UPDATE_FEED_URL: &str =
    "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update-windows.json";
/// GitHub Releases API URL used to discover prerelease manifests when `UpdateChannel::Prerelease` is selected.
pub const DEFAULT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Surfire/Lumen/releases?per_page=10";
/// Required URL prefix for release binaries referenced by CDN/mirror fallback manifests.
pub const GITHUB_RELEASES_URL_PREFIX: &str = "https://github.com/Surfire/Lumen/releases/";
/// Maximum update manifest payload size (`256 KiB`).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum GitHub Releases API JSON payload size (`1 MiB`).
pub const MAX_RELEASES_API_BYTES: usize = 1024 * 1024;
/// Maximum `mirrors.json` payload size (`64 KiB`).
pub const MAX_MIRRORS_JSON_BYTES: usize = 64 * 1024;
/// Maximum detached `.sig` payload size (`1 KiB`).
pub const MAX_SIGNATURE_BYTES: usize = 1024;
/// Maximum number of mirror prefixes accepted from `mirrors.json`.
pub const MAX_MIRROR_COUNT: usize = 16;
/// Maximum verified Windows installer payload size (`256 MiB`).
pub const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const WINDOWS_MANIFEST_ASSET_NAME: &str = "lumen-update-windows.json";

/// Built-in HTTPS GitHub Releases mirror prefixes (trailing `/`) used when direct GitHub fails.
pub const DEFAULT_GITHUB_MIRROR_PREFIXES: &[&str] = &[
    "https://gh-proxy.org/",
    "https://ghfast.top/",
    "https://gh-proxy.com/",
    "https://hk.gh-proxy.com/",
];

/// CDN base URLs mirroring the signed `update-feed` branch.
pub const UPDATE_FEED_CDN_BASES: &[&str] = &[
    "https://fastly.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
    "https://gcore.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
    "https://cdn.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
];

/// Raw GitHub URL base for the signed `update-feed` branch (used behind GitHub mirror prefixes).
pub const UPDATE_FEED_RAW_GITHUB_BASE: &str =
    "https://raw.githubusercontent.com/Surfire/Lumen/update-feed/";

/// Embedded ECDSA P-256 public key (65-byte uncompressed X9.63: `0x04 || X(32) || Y(32)`).
pub const EMBEDDED_UPDATE_PUBKEY_X963: [u8; 65] = [
    0x04, 0x29, 0xf1, 0x7d, 0x5a, 0xb0, 0xa8, 0x30, 0x5a, 0x6d, 0x0f, 0x94, 0x90, 0x27, 0x7f, 0xb0,
    0x72, 0xd8, 0x1a, 0x49, 0x36, 0x34, 0x65, 0x41, 0x97, 0x20, 0x42, 0xcd, 0x9f, 0x14, 0x1a, 0xb6,
    0xc6, 0xca, 0x65, 0x28, 0x68, 0x20, 0xff, 0x64, 0x58, 0xdf, 0x89, 0xe4, 0x81, 0x79, 0x57, 0x7b,
    0x46, 0xdc, 0x61, 0xa9, 0x3f, 0xe4, 0xcf, 0x74, 0x31, 0x2d, 0x08, 0xc7, 0x00, 0x26, 0x5b, 0x56,
    0xea,
];

/// Optional portable ZIP artifact metadata embedded inside signed `lumen-update-windows.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableArtifactManifest {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Strongly typed Windows update artifact kind selected from `paths::is_portable()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateArtifactKind {
    Setup,
    PortableZip,
}

impl UpdateArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::PortableZip => "portable_zip",
        }
    }
}

/// Maximum expanded total bytes accepted when extracting a portable update ZIP (`512 MiB`).
pub const MAX_PORTABLE_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum file entries accepted inside a portable update ZIP.
pub const MAX_PORTABLE_ZIP_ENTRIES: usize = 256;

/// Outcome of checking Windows Authenticode signature trust on a release binary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthenticodeStatus {
    SignedValid { signer: Option<String> },
    DevUnsigned { reason: String },
    Invalid { status: String, reason: String },
}

/// Summary returned after staging and swapping a verified portable ZIP update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableUpdateReport {
    pub install_dir: PathBuf,
    pub updated_files: Vec<String>,
    pub preserved_marker: String,
}

/// Windows release manifest published alongside GitHub Release artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsReleaseManifest {
    pub version: String,
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable: Option<PortableArtifactManifest>,
}

/// Resolves the exact artifact `(kind, url, sha256, size)` for the active install mode.
/// Portable mode NEVER falls back to launching the Inno Setup installer.
pub fn resolve_update_artifact(
    manifest: &WindowsReleaseManifest,
    is_portable: bool,
) -> Result<(UpdateArtifactKind, String, String, u64)> {
    if !is_portable {
        return Ok((
            UpdateArtifactKind::Setup,
            manifest.url.clone(),
            manifest.sha256.clone(),
            manifest.size,
        ));
    }
    let Some(ref portable) = manifest.portable else {
        bail!("portable update package is not available in this release manifest");
    };
    let lower_url = portable.url.to_ascii_lowercase();
    ensure!(
        lower_url.ends_with(".zip"),
        "portable update URL must reference a .zip archive: {}",
        portable.url
    );
    Ok((
        UpdateArtifactKind::PortableZip,
        portable.url.clone(),
        portable.sha256.clone(),
        portable.size,
    ))
}

/// Builds a manifest scoped strictly to the selected artifact for reuse with the verified downloader.
pub fn manifest_for_artifact_mode(
    manifest: &WindowsReleaseManifest,
    is_portable: bool,
) -> Result<(UpdateArtifactKind, WindowsReleaseManifest)> {
    let (kind, url, sha256, size) = resolve_update_artifact(manifest, is_portable)?;
    let scoped = WindowsReleaseManifest {
        version: manifest.version.clone(),
        build: manifest.build.clone(),
        url,
        sha256,
        size,
        notes: manifest.notes.clone(),
        portable: manifest.portable.clone(),
    };
    Ok((kind, scoped))
}

/// Outcome of checking the Windows update feed against the running version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckOutcome {
    Available(WindowsReleaseManifest),
    UpToDate { current: String, latest: String },
    Error(String),
}

/// Returns a localized user-facing summary message for an [`UpdateCheckOutcome`].
pub fn localized_update_status_message(outcome: &UpdateCheckOutcome, is_zh: bool) -> String {
    match outcome {
        UpdateCheckOutcome::Available(manifest) => {
            if is_zh {
                format!("发现新版本 Lumen v{}", manifest.version)
            } else {
                format!("Lumen v{} is available", manifest.version)
            }
        }
        UpdateCheckOutcome::UpToDate { .. } => {
            if is_zh {
                "Lumen 已是最新版本".to_string()
            } else {
                "Lumen is up to date".to_string()
            }
        }
        UpdateCheckOutcome::Error(err) => {
            let localized = localize_updater_error(err, is_zh);
            if is_zh {
                format!("检查更新失败：{localized}")
            } else {
                format!("Update check failed: {localized}")
            }
        }
    }
}

/// Translates known updater validation/download error messages when `is_zh` is `true`.
pub fn localize_updater_error(err: &str, is_zh: bool) -> String {
    if !is_zh {
        return err.to_string();
    }
    let lower = err.to_ascii_lowercase();
    if lower.contains("invalid current version") {
        format!("当前版本号无效：{err}")
    } else if lower.contains("release manifest exceeded") {
        "更新清单体积超过安全上限".to_string()
    } else if lower.contains("invalid windows release manifest json") {
        "更新清单 JSON 格式无效".to_string()
    } else if lower.contains("invalid manifest version") {
        "更新清单中的版本号无效".to_string()
    } else if lower.contains("manifest sha256") {
        "更新清单缺少有效的 64 位 SHA-256 校验值".to_string()
    } else if lower.contains("security validation") || lower.contains("unsafe installer") {
        "更新下载链接未通过安全校验".to_string()
    } else if lower.contains("outside allowed bounds") {
        "安装包大小超出允许范围".to_string()
    } else if lower.contains("cancelled") {
        "已取消更新下载".to_string()
    } else if lower.contains("sha-256 mismatch") {
        "安装包 SHA-256 校验不匹配，已拒绝执行".to_string()
    } else if lower.contains("signature") {
        "更新签名校验失败，已拒绝使用".to_string()
    } else if lower.contains("anti-rollback") || lower.contains("rollback") {
        "检测到更新回滚或重放异常，已拒绝使用".to_string()
    } else if lower.contains("missing installer") {
        "找不到已下载的安装包".to_string()
    } else if lower.contains("portable update package is not available") {
        "此版本更新清单未包含便携 ZIP 包，请前往发布页手动下载".to_string()
    } else if lower.contains("refusing to launch setup installer in portable mode") {
        "便携模式下已阻止启动安装程序，请使用便携 ZIP 更新".to_string()
    } else if lower.contains("authenticode") {
        format!("Windows 数字签名校验未通过：{err}")
    } else if lower.contains("symlinked")
        || lower.contains("reparse")
        || lower.contains("cloud placeholder")
    {
        "已拒绝启动符号链接或云端占位安装包".to_string()
    } else if lower.contains("0x80072efd")
        || lower.contains("0x80072ee7")
        || lower.contains("0x80072ee2")
    {
        format!("网络连接失败（请检查系统代理或防火墙设置）：{err}")
    } else {
        err.to_string()
    }
}

/// Returns `true` when `candidate` is a valid SemVer strictly newer than `current`.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let Ok(cand) = parse_semver(candidate) else {
        return false;
    };
    let Ok(curr) = parse_semver(current) else {
        return false;
    };
    cand > curr
}

/// Returns `true` when `(candidate_version, candidate_build)` is strictly newer than
/// `(current_version, current_build)` using [`compare_version_and_build`].
pub fn is_newer_version_and_build(
    candidate_version: &str,
    candidate_build: &str,
    current_version: &str,
    current_build: &str,
) -> bool {
    let Ok(cand_ver) = parse_semver(candidate_version) else {
        return false;
    };
    let Ok(curr_ver) = parse_semver(current_version) else {
        return false;
    };
    let cand_b = parse_build_number(candidate_build).unwrap_or(0);
    let curr_b = parse_build_number(current_build).unwrap_or(0);
    compare_version_and_build(&cand_ver, cand_b, &curr_ver, curr_b) == CmpOrdering::Greater
}

/// Evaluates an atomic signed [`SignedUpdateEnvelope`] JSON blob via [`lumen_domain::update_envelope`]
/// using platform ECDSA P-256 verification (Windows CNG / OpenSSL).
pub fn evaluate_signed_envelope(
    envelope_json: &[u8],
    state: &AntiRollbackState,
    pubkey_x963: &[u8; 65],
) -> Result<UpdateDecision> {
    lumen_domain::update_envelope::verify_and_evaluate_envelope(
        envelope_json,
        state,
        |payload_bytes, sig_bytes| {
            ensure!(
                pubkey_x963[0] == 0x04,
                "ECDSA P-256 public key must be uncompressed X9.63 (leading 0x04)"
            );
            ensure!(
                sig_bytes.len() == 64,
                "ECDSA P-256 signature must be 64 raw bytes (r || s), got {} bytes",
                sig_bytes.len()
            );
            let mut sig_raw = [0u8; 64];
            sig_raw.copy_from_slice(sig_bytes);
            verify_p256_signature_platform(payload_bytes, &sig_raw, pubkey_x963)
        },
    )
}

/// Validates and extracts a safe leaf filename from a validated installer download URL.
pub fn extract_safe_installer_filename(parsed: &ValidatedDownloadUrl) -> Result<String> {
    let path_only = parsed
        .path_and_query
        .split('?')
        .next()
        .unwrap_or(&parsed.path_and_query);
    let leaf = path_only
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .context("installer URL must end with a file name")?;
    ensure!(
        leaf.len() <= 128 && leaf != "." && leaf != ".." && !leaf.contains(".."),
        "unsafe installer file name '{leaf}'"
    );
    ensure!(
        leaf.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
        "installer file name '{leaf}' contains disallowed characters"
    );
    Ok(leaf.to_string())
}

/// Returns `true` when `url` is a valid HTTPS URL pinned to [`GITHUB_RELEASES_URL_PREFIX`].
pub fn is_pinned_github_releases_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with(GITHUB_RELEASES_URL_PREFIX) {
        return false;
    }
    validate_download_url(trimmed, false)
        .is_ok_and(|parsed| parsed.is_https && parsed.host == "github.com" && parsed.port == 443)
}

/// Verifies a Base64-encoded 64-byte raw IEEE P1363 ECDSA-P256-SHA256 signature (`r(32) || s(32)`)
/// against `payload` and an uncompressed 65-byte X9.63 public key (`0x04 || X(32) || Y(32)`).
pub fn verify_p256_signature(
    payload: &[u8],
    sig_base64: &str,
    pubkey_x963: &[u8; 65],
) -> Result<()> {
    ensure!(
        pubkey_x963[0] == 0x04,
        "ECDSA P-256 public key must be uncompressed X9.63 (leading 0x04)"
    );
    let sig_bytes = decode_base64_strict(sig_base64)
        .context("failed to decode Base64 ECDSA P-256 signature")?;
    ensure!(
        sig_bytes.len() == 64,
        "ECDSA P-256 signature must be 64 raw bytes (r || s), got {} bytes",
        sig_bytes.len()
    );
    let mut sig_raw = [0u8; 64];
    sig_raw.copy_from_slice(&sig_bytes);
    ensure!(
        sig_raw[..32].iter().any(|&b| b != 0) && sig_raw[32..].iter().any(|&b| b != 0),
        "ECDSA P-256 signature components must be non-zero"
    );
    verify_p256_signature_platform(payload, &sig_raw, pubkey_x963)
}

/// Verifies a detached ECDSA P-256 signature using the embedded Lumen release public key.
pub fn verify_embedded_update_signature(payload: &[u8], sig_base64: &str) -> Result<()> {
    verify_p256_signature(payload, sig_base64, &EMBEDDED_UPDATE_PUBKEY_X963)
}

#[cfg(windows)]
fn verify_p256_signature_platform(
    payload: &[u8],
    sig_raw: &[u8; 64],
    pubkey_x963: &[u8; 65],
) -> Result<()> {
    use crate::gemma_runtime::Sha256;
    use windows::Win32::Foundation::STATUS_SUCCESS;
    use windows::Win32::Security::Cryptography::{
        BCRYPT_ALG_HANDLE, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM,
        BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE,
        BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCryptCloseAlgorithmProvider, BCryptDestroyKey,
        BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
    };
    use windows_core::PCWSTR;

    struct AlgHandleGuard(BCRYPT_ALG_HANDLE);
    impl Drop for AlgHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = BCryptCloseAlgorithmProvider(self.0, 0);
                }
            }
        }
    }

    struct KeyHandleGuard(BCRYPT_KEY_HANDLE);
    impl Drop for KeyHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = BCryptDestroyKey(self.0);
                }
            }
        }
    }

    let mut alg = BCRYPT_ALG_HANDLE::default();
    let open_status = unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_ECDSA_P256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    };
    ensure!(
        open_status == STATUS_SUCCESS && !alg.is_invalid(),
        "BCryptOpenAlgorithmProvider(ECDSA_P256) failed: NTSTATUS(0x{:08x})",
        open_status.0 as u32
    );
    let _alg_guard = AlgHandleGuard(alg);

    // 72-byte BCRYPT_ECCKEY_BLOB header (dwMagic = BCRYPT_ECDSA_PUBLIC_P256_MAGIC LE, cbKey = 32 LE) + X(32) + Y(32).
    let mut key_blob = [0u8; 72];
    key_blob[0..4].copy_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    key_blob[4..8].copy_from_slice(&32u32.to_le_bytes());
    key_blob[8..72].copy_from_slice(&pubkey_x963[1..65]);

    let mut key = BCRYPT_KEY_HANDLE::default();
    let import_status =
        unsafe { BCryptImportKeyPair(alg, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &key_blob, 0) };
    ensure!(
        import_status == STATUS_SUCCESS && !key.is_invalid(),
        "BCryptImportKeyPair(ECCPUBLICBLOB) failed: NTSTATUS(0x{:08x})",
        import_status.0 as u32
    );
    let _key_guard = KeyHandleGuard(key);

    let mut hasher = Sha256::new();
    hasher.update(payload);
    let digest = hasher.finalize_bytes();

    let verify_status =
        unsafe { BCryptVerifySignature(key, None, &digest, sig_raw, BCRYPT_FLAGS(0)) };
    ensure!(
        verify_status == STATUS_SUCCESS,
        "ECDSA P-256 signature verification failed: NTSTATUS(0x{:08x})",
        verify_status.0 as u32
    );
    Ok(())
}

#[cfg(not(windows))]
fn encode_asn1_unsigned_integer(bytes: &[u8]) -> Vec<u8> {
    let first_nz = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    let trimmed = &bytes[first_nz..];
    let needs_pad = (trimmed[0] & 0x80) != 0;
    let mut out = Vec::with_capacity(2 + usize::from(needs_pad) + trimmed.len());
    out.push(0x02);
    out.push((trimmed.len() + usize::from(needs_pad)) as u8);
    if needs_pad {
        out.push(0x00);
    }
    out.extend_from_slice(trimmed);
    out
}

#[cfg(not(windows))]
fn encode_p256_raw_sig_to_der(sig_raw: &[u8; 64]) -> Vec<u8> {
    let r_der = encode_asn1_unsigned_integer(&sig_raw[..32]);
    let s_der = encode_asn1_unsigned_integer(&sig_raw[32..]);
    let seq_len = r_der.len() + s_der.len();
    let mut out = Vec::with_capacity(2 + seq_len);
    out.push(0x30);
    out.push(seq_len as u8);
    out.extend_from_slice(&r_der);
    out.extend_from_slice(&s_der);
    out
}

#[cfg(not(windows))]
fn encode_p256_spki_pem(pubkey_x963: &[u8; 65]) -> String {
    const P256_SPKI_PREFIX: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    let mut spki_der = [0u8; 91];
    spki_der[..26].copy_from_slice(&P256_SPKI_PREFIX);
    spki_der[26..].copy_from_slice(pubkey_x963);
    let b64 = crate::apps::base64_encode(&spki_der);
    let mut pem = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        pem.push('\n');
    }
    pem.push_str("-----END PUBLIC KEY-----\n");
    pem
}

#[cfg(not(windows))]
fn verify_p256_signature_platform(
    payload: &[u8],
    sig_raw: &[u8; 64],
    pubkey_x963: &[u8; 65],
) -> Result<()> {
    use std::process::Command;
    use std::sync::atomic::AtomicU64;
    use std::time::{SystemTime, UNIX_EPOCH};

    static VERIFY_NONCE: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = VERIFY_NONCE.fetch_add(1, Ordering::Relaxed);
    let temp_dir = std::env::temp_dir().join(format!(
        "lumen-win-p256-{}-{nanos}-{seq}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir)
        .with_context(|| format!("failed to create temp dir {}", temp_dir.display()))?;
    let _guard = TempDirGuard(temp_dir.clone());

    let pub_path = temp_dir.join("pub.pem");
    let sig_path = temp_dir.join("sig.der");
    let payload_path = temp_dir.join("payload.bin");
    fs::write(&pub_path, encode_p256_spki_pem(pubkey_x963))?;
    fs::write(&sig_path, encode_p256_raw_sig_to_der(sig_raw))?;
    fs::write(&payload_path, payload)?;

    let output = Command::new("/usr/bin/openssl")
        .arg("dgst")
        .arg("-sha256")
        .arg("-verify")
        .arg(&pub_path)
        .arg("-signature")
        .arg(&sig_path)
        .arg(&payload_path)
        .output()
        .context("failed to execute /usr/bin/openssl for ECDSA P-256 verification")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    ensure!(
        output.status.success() && stdout.contains("Verified OK"),
        "ECDSA P-256 signature verification failed: stdout='{}' stderr='{}'",
        stdout.trim(),
        stderr.trim()
    );
    Ok(())
}

/// Signed `mirrors.json` schema hosted on the `update-feed` CDN branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorsConfig {
    pub version: u32,
    #[serde(default)]
    pub updated_at: String,
    pub github_mirrors: Vec<String>,
}

/// Validates and normalizes an HTTPS GitHub mirror prefix (rejecting HTTP, userinfo, queries,
/// fragments, and path traversal, and ensuring a single trailing `/`).
pub fn sanitize_mirror_prefix(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 256,
        "mirror prefix length is invalid"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "mirror prefix contains disallowed characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "mirror prefix must not contain query or fragment components"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("mirror prefix must include https:// scheme")?;
    ensure!(
        scheme.eq_ignore_ascii_case("https"),
        "mirror prefix must use https:// scheme"
    );

    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    ensure!(!authority.is_empty(), "mirror prefix is missing a host");
    ensure!(
        !authority.contains('@'),
        "mirror prefix must not contain userinfo"
    );
    ensure!(
        !authority.contains('[') && !authority.contains(']'),
        "mirror prefix authority must be a hostname"
    );

    let (raw_host, port_part) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host = raw_host.to_ascii_lowercase();
    ensure!(
        !host.is_empty()
            && !host.starts_with('.')
            && !host.ends_with('.')
            && !host.contains("..")
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-')),
        "mirror prefix contains invalid host '{raw_host}'"
    );
    let port_suffix = if let Some(p) = port_part {
        ensure!(
            !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()),
            "mirror prefix contains invalid port '{p}'"
        );
        let port: u16 = p.parse().context("mirror prefix port out of range")?;
        ensure!(port != 0, "mirror prefix port must not be 0");
        if port == 443 {
            String::new()
        } else {
            format!(":{port}")
        }
    } else {
        String::new()
    };

    let lower_path = raw_path.to_ascii_lowercase();
    for forbidden in ["%2e", "%2f", "%5c", "%00"] {
        ensure!(
            !lower_path.contains(forbidden),
            "mirror prefix path contains forbidden encoded sequence '{forbidden}'"
        );
    }

    let trimmed_path = raw_path.trim_end_matches('/');
    if !trimmed_path.is_empty() {
        ensure!(
            !trimmed_path.contains("//"),
            "mirror prefix path must not contain empty segments"
        );
        for seg in trimmed_path.trim_start_matches('/').split('/') {
            ensure!(
                !seg.is_empty() && seg != "." && seg != "..",
                "mirror prefix path contains unsafe segment '{seg}'"
            );
        }
    }

    let normalized = format!("https://{host}{port_suffix}{trimmed_path}/");
    // Cross-check that combining the normalized prefix with a GitHub Releases URL stays valid.
    validate_download_url(
        &format!("{normalized}{GITHUB_RELEASES_URL_PREFIX}download/v1.0.0/setup.exe"),
        false,
    )
    .context("mirror prefix failed composite URL validation")?;
    Ok(normalized)
}

/// Verifies the detached ECDSA P-256 signature on `mirrors.json`, parses its schema, rejects
/// unsafe mirror entries (HTTP/userinfo/query/fragment), and returns normalized HTTPS prefixes.
pub fn parse_and_verify_mirrors_json(
    json_bytes: &[u8],
    sig_base64: &str,
    pubkey_x963: &[u8; 65],
) -> Result<Vec<String>> {
    ensure!(
        json_bytes.len() <= MAX_MIRRORS_JSON_BYTES,
        "mirrors.json exceeded {MAX_MIRRORS_JSON_BYTES} bytes limit"
    );
    verify_p256_signature(json_bytes, sig_base64, pubkey_x963)
        .context("mirrors.json failed ECDSA P-256 signature verification")?;
    let cfg: MirrorsConfig =
        serde_json::from_slice(json_bytes).context("invalid mirrors.json payload")?;
    ensure!(
        cfg.version == 1,
        "unsupported mirrors.json schema version {}",
        cfg.version
    );

    let mut sanitized = Vec::new();
    for raw in &cfg.github_mirrors {
        if let Ok(prefix) = sanitize_mirror_prefix(raw)
            && !sanitized.contains(&prefix)
        {
            sanitized.push(prefix);
            if sanitized.len() >= MAX_MIRROR_COUNT {
                break;
            }
        }
    }
    ensure!(
        !sanitized.is_empty(),
        "mirrors.json contains no valid HTTPS mirror prefixes"
    );
    Ok(sanitized)
}

/// Builds ordered installer download candidates: `[manifest_url]` first, followed by
/// `<mirrorPrefix><manifest_url>` only when `manifest_url` starts with [`GITHUB_RELEASES_URL_PREFIX`].
pub fn build_download_candidates(manifest_url: &str, mirrors: &[String]) -> Vec<String> {
    let trimmed = manifest_url.trim();
    let mut candidates = vec![trimmed.to_string()];
    if is_pinned_github_releases_url(trimmed) {
        for mirror in mirrors {
            if let Ok(prefix) = sanitize_mirror_prefix(mirror) {
                let candidate = format!("{prefix}{trimmed}");
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    candidates
}

fn parse_release_manifest_with_policy(
    bytes: &[u8],
    allow_loopback_http: bool,
    require_pinned_release_url: bool,
) -> Result<WindowsReleaseManifest> {
    ensure!(
        bytes.len() <= MAX_MANIFEST_BYTES,
        "release manifest exceeded {MAX_MANIFEST_BYTES} bytes limit"
    );
    let mut manifest: WindowsReleaseManifest =
        serde_json::from_slice(bytes).context("invalid Windows release manifest JSON")?;
    parse_semver(&manifest.version)
        .with_context(|| format!("invalid manifest version '{}'", manifest.version))?;
    manifest.sha256 = normalize_sha256_hex(&manifest.sha256)
        .context("manifest sha256 must be 64 hexadecimal characters")?;
    ensure!(
        manifest.size > 0 && manifest.size <= MAX_INSTALLER_BYTES,
        "manifest installer size ({}) is outside allowed bounds (1..={MAX_INSTALLER_BYTES})",
        manifest.size
    );
    let parsed_url = validate_download_url(&manifest.url, allow_loopback_http)
        .context("manifest download URL failed security validation")?;
    if require_pinned_release_url && (!allow_loopback_http || parsed_url.is_https) {
        ensure!(
            is_pinned_github_releases_url(&parsed_url.original),
            "manifest download URL failed security validation: fallback manifest must pin to {GITHUB_RELEASES_URL_PREFIX}"
        );
    }
    extract_safe_installer_filename(&parsed_url)?;
    if let Some(ref mut portable) = manifest.portable {
        portable.sha256 = normalize_sha256_hex(&portable.sha256)
            .context("manifest portable.sha256 must be 64 hexadecimal characters")?;
        ensure!(
            portable.size > 0 && portable.size <= MAX_INSTALLER_BYTES,
            "manifest portable.size ({}) is outside allowed bounds (1..={MAX_INSTALLER_BYTES})",
            portable.size
        );
        let parsed_portable = validate_download_url(&portable.url, allow_loopback_http)
            .context("manifest portable download URL failed security validation")?;
        if require_pinned_release_url && (!allow_loopback_http || parsed_portable.is_https) {
            ensure!(
                is_pinned_github_releases_url(&parsed_portable.original),
                "manifest portable download URL failed security validation: fallback manifest must pin to {GITHUB_RELEASES_URL_PREFIX}"
            );
        }
        let portable_name = extract_safe_installer_filename(&parsed_portable)?;
        ensure!(
            portable_name.to_ascii_lowercase().ends_with(".zip"),
            "manifest portable download URL must end with .zip: {portable_name}"
        );
    }
    Ok(manifest)
}

/// Parses and validates a Windows release manifest JSON payload.
pub fn parse_release_manifest(
    bytes: &[u8],
    allow_loopback_http: bool,
) -> Result<WindowsReleaseManifest> {
    parse_release_manifest_with_policy(bytes, allow_loopback_http, false)
}

#[derive(Deserialize)]
struct GitHubReleaseAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GitHubReleaseEntry {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

/// Selects the download URL for `asset_name` from the highest eligible SemVer release in GitHub Releases JSON.
pub fn select_manifest_url_from_releases_json(
    bytes: &[u8],
    channel: UpdateChannel,
    asset_name: &str,
    allow_loopback_http: bool,
) -> Result<Option<String>> {
    ensure!(
        bytes.len() <= MAX_RELEASES_API_BYTES,
        "releases API payload exceeded {MAX_RELEASES_API_BYTES} bytes limit"
    );
    let releases: Vec<GitHubReleaseEntry> =
        serde_json::from_slice(bytes).context("invalid GitHub releases JSON")?;

    let mut best: Option<(SemVer, String)> = None;
    for release in releases {
        if release.draft || (channel == UpdateChannel::Stable && release.prerelease) {
            continue;
        }
        let Ok(ver) = parse_semver(&release.tag_name) else {
            continue;
        };
        if channel == UpdateChannel::Stable && !ver.pre.is_empty() {
            continue;
        }
        let Some(asset) = release.assets.into_iter().find(|a| {
            a.name == asset_name
                && validate_download_url(&a.browser_download_url, allow_loopback_http).is_ok()
        }) else {
            continue;
        };
        if best.as_ref().is_none_or(|(best_ver, _)| ver > *best_ver) {
            best = Some((ver, asset.browser_download_url));
        }
    }

    Ok(best.map(|(_, url)| url))
}

fn evaluate_parsed_manifest_for_channel(
    manifest: WindowsReleaseManifest,
    current_version: &str,
    channel: UpdateChannel,
) -> UpdateCheckOutcome {
    if channel == UpdateChannel::Stable
        && let Ok(manifest_ver) = parse_semver(&manifest.version)
        && !manifest_ver.pre.is_empty()
    {
        return UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
            latest: current_version.to_string(),
        };
    }
    if is_newer_version(&manifest.version, current_version) {
        UpdateCheckOutcome::Available(manifest)
    } else {
        UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
            latest: manifest.version,
        }
    }
}

/// Evaluates manifest JSON bytes against `current_version` using the specified [`UpdateChannel`].
pub fn evaluate_manifest_bytes_for_channel(
    bytes: &[u8],
    current_version: &str,
    channel: UpdateChannel,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    if let Err(err) = parse_semver(current_version) {
        return UpdateCheckOutcome::Error(format!("invalid current version: {err}"));
    }
    let manifest = match parse_release_manifest(bytes, allow_loopback_http) {
        Ok(m) => m,
        Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
    };
    evaluate_parsed_manifest_for_channel(manifest, current_version, channel)
}

/// Evaluates manifest JSON bytes against `current_version` on the stable channel.
pub fn evaluate_manifest_bytes(
    bytes: &[u8],
    current_version: &str,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    evaluate_manifest_bytes_for_channel(
        bytes,
        current_version,
        UpdateChannel::Stable,
        allow_loopback_http,
    )
}

/// Streams `path` once and verifies its SHA-256 digest matches `expected_sha256`.
pub fn verify_file_sha256(path: &Path, expected_sha256: &str) -> Result<()> {
    let expected_hex = normalize_sha256_hex(expected_sha256)?;
    let (_, actual_hex) = sha256_file_stream(path)?;
    ensure!(
        actual_hex == expected_hex,
        "SHA-256 mismatch for {}: expected {expected_hex}, got {actual_hex}",
        path.display()
    );
    Ok(())
}

/// Validates a downloaded installer file against `manifest` size limits, exact size, and SHA-256.
pub fn validate_downloaded_installer(path: &Path, manifest: &WindowsReleaseManifest) -> Result<()> {
    ensure!(
        manifest.size > 0 && manifest.size <= MAX_INSTALLER_BYTES,
        "manifest installer size ({}) is outside allowed bounds (1..={MAX_INSTALLER_BYTES})",
        manifest.size
    );
    verify_file_size_and_sha256(path, manifest.size, &manifest.sha256)
}

/// Persisted updater anti-rollback state (`highest_seen_seq`) stored in the private Lumen data directory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct UpdaterAntiRollbackStore {
    #[serde(default)]
    highest_seen_seq: u64,
}

/// Returns the default path for persisted Windows updater anti-rollback state.
pub fn default_updater_state_path() -> PathBuf {
    crate::paths::lumen_data_dir().join("updater-state.json")
}

/// Loads the highest verified signed update envelope `seq` persisted at `path` (or `0` if absent).
pub fn load_highest_seen_seq(path: &Path) -> u64 {
    let Ok(raw) = fs::read_to_string(path) else {
        return 0;
    };
    serde_json::from_str::<UpdaterAntiRollbackStore>(&raw)
        .map(|store| store.highest_seen_seq)
        .unwrap_or(0)
}

/// Monotonically persists `highest_seen_seq = max(existing, seq)` to `path` atomically.
pub fn save_highest_seen_seq(path: &Path, seq: u64) -> Result<u64> {
    let existing = load_highest_seen_seq(path);
    let next = existing.max(seq);
    if next > existing || !path.exists() {
        let store = UpdaterAntiRollbackStore {
            highest_seen_seq: next,
        };
        let mut payload = serde_json::to_vec_pretty(&store)?;
        payload.push(b'\n');
        crate::security::write_private_atomic(path, &payload)?;
    }
    Ok(next)
}

/// Configuration for [`fetch_manifest_with_fallback`].
#[derive(Clone, Debug)]
pub struct ManifestFallbackConfig<'a> {
    pub channel: UpdateChannel,
    pub allow_loopback_http: bool,
    pub direct_stable_url: &'a str,
    pub direct_releases_api_url: &'a str,
    pub cdn_bases: &'a [&'a str],
    pub mirror_prefixes: &'a [&'a str],
    pub pubkey_x963: &'a [u8; 65],
    pub current_version: &'a str,
    pub current_build: &'a str,
    pub highest_seen_seq: u64,
}

impl ManifestFallbackConfig<'static> {
    /// Returns the production fallback configuration for `channel`.
    pub fn default_for_channel(channel: UpdateChannel, allow_loopback_http: bool) -> Self {
        Self {
            channel,
            allow_loopback_http,
            direct_stable_url: DEFAULT_UPDATE_FEED_URL,
            direct_releases_api_url: DEFAULT_RELEASES_API_URL,
            cdn_bases: UPDATE_FEED_CDN_BASES,
            mirror_prefixes: DEFAULT_GITHUB_MIRROR_PREFIXES,
            pubkey_x963: &EMBEDDED_UPDATE_PUBKEY_X963,
            current_version: env!("CARGO_PKG_VERSION"),
            current_build: "0",
            highest_seen_seq: 0,
        }
    }
}

fn to_domain_channel(channel: UpdateChannel) -> lumen_domain::update_envelope::UpdateChannel {
    match channel {
        UpdateChannel::Stable => lumen_domain::update_envelope::UpdateChannel::Stable,
        UpdateChannel::Prerelease => lumen_domain::update_envelope::UpdateChannel::Prerelease,
    }
}

fn validate_outer_envelope_metadata_binding(
    obj: &serde_json::Map<String, serde_json::Value>,
    payload: &UpdatePayload,
) -> Result<()> {
    let payload_channel_str = match payload.channel {
        lumen_domain::update_envelope::UpdateChannel::Stable => "stable",
        lumen_domain::update_envelope::UpdateChannel::Prerelease => "prerelease",
    };
    for key in ["target_os", "platform"] {
        if let Some(val) = obj.get(key) {
            let s = val
                .as_str()
                .with_context(|| format!("envelope outer '{key}' must be a string"))?;
            ensure!(
                s.eq_ignore_ascii_case(&payload.platform) && s.eq_ignore_ascii_case("windows"),
                "envelope outer '{key}' ('{s}') does not match signed payload platform ('{}')",
                payload.platform
            );
        }
    }
    if let Some(val) = obj.get("channel") {
        let s = val
            .as_str()
            .context("envelope outer 'channel' must be a string")?;
        ensure!(
            s.eq_ignore_ascii_case(payload_channel_str),
            "envelope outer 'channel' ('{s}') does not match signed payload channel ('{payload_channel_str}')"
        );
    }
    if let Some(val) = obj.get("seq") {
        let outer_seq = val
            .as_u64()
            .context("envelope outer 'seq' must be an unsigned integer")?;
        ensure!(
            outer_seq == payload.seq,
            "envelope outer 'seq' ({outer_seq}) does not match signed payload seq ({})",
            payload.seq
        );
    }
    if let Some(val) = obj.get("version") {
        let s = val
            .as_str()
            .context("envelope outer 'version' must be a string")?;
        ensure!(
            s == payload.version,
            "envelope outer 'version' ('{s}') does not match signed payload version ('{}')",
            payload.version
        );
    }
    if let Some(val) = obj.get("build") {
        let s = val
            .as_str()
            .context("envelope outer 'build' must be a string")?;
        ensure!(
            s == payload.build,
            "envelope outer 'build' ('{s}') does not match signed payload build ('{}')",
            payload.build
        );
    }
    Ok(())
}

fn try_decode_signed_envelope_manifest(
    bytes: &[u8],
    config: &ManifestFallbackConfig<'_>,
    require_pinned_release_url: bool,
) -> Option<Result<(WindowsReleaseManifest, u64)>> {
    let raw_obj = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.as_object().cloned())?;
    if !raw_obj.contains_key("payload_b64") && !raw_obj.contains_key("sig_p256_b64") {
        return None;
    }

    let result = (|| -> Result<(WindowsReleaseManifest, u64)> {
        let domain_channel = to_domain_channel(config.channel);
        let state = AntiRollbackState {
            current_version: config.current_version.to_string(),
            current_build: config.current_build.to_string(),
            installed_sha256: None,
            last_accepted_seq: config.highest_seen_seq,
            channel: domain_channel,
            expected_platform: "windows".to_string(),
            allow_loopback_urls: config.allow_loopback_http,
        };

        // Full cryptographic ECDSA P-256 verification + domain anti-rollback/platform/semver checks.
        let decision = evaluate_signed_envelope(bytes, &state, config.pubkey_x963)?;

        let envelope: SignedUpdateEnvelope =
            serde_json::from_slice(bytes).context("invalid signed update envelope JSON")?;
        let payload_bytes =
            decode_base64_strict(&envelope.payload_b64).context("failed to decode payload_b64")?;
        let payload: UpdatePayload =
            serde_json::from_slice(&payload_bytes).context("invalid update payload JSON")?;

        // Bind any outer envelope metadata strictly to the cryptographically verified inner payload.
        validate_outer_envelope_metadata_binding(&raw_obj, &payload)?;

        // Enforce strict target_os and channel policy.
        ensure!(
            payload.platform.eq_ignore_ascii_case("windows"),
            "update payload platform '{}' is not windows",
            payload.platform
        );
        if config.channel == UpdateChannel::Stable {
            ensure!(
                payload.channel == lumen_domain::update_envelope::UpdateChannel::Stable,
                "update payload channel mismatch: prerelease payload rejected on stable channel"
            );
            let parsed_ver = parse_semver(&payload.version)?;
            ensure!(
                !parsed_ver.is_prerelease(),
                "prerelease version '{}' rejected on stable channel",
                payload.version
            );
        }

        // Enforce monotonic anti-rollback seq >= highest_seen_seq (aligned with lumen-domain & macOS:
        // rejects seq < highest_seen_seq and version downgrades, while allowing idempotent re-checks
        // of the current latest release with equal seq).
        let decision_seq = match &decision {
            UpdateDecision::Available { payload: p, .. } => p.seq,
            UpdateDecision::UpToDate { seq, .. } => *seq,
        };
        ensure!(
            decision_seq == payload.seq && payload.seq >= config.highest_seen_seq,
            "anti-rollback violation: envelope seq {} < highest_seen_seq {}",
            payload.seq,
            config.highest_seen_seq
        );

        let parsed_url = validate_download_url(&payload.url, config.allow_loopback_http)
            .context("manifest download URL failed security validation")?;
        if require_pinned_release_url && (!config.allow_loopback_http || parsed_url.is_https) {
            ensure!(
                is_pinned_github_releases_url(&parsed_url.original),
                "manifest download URL failed security validation: fallback manifest must pin to {GITHUB_RELEASES_URL_PREFIX}"
            );
        }
        extract_safe_installer_filename(&parsed_url)?;

        let manifest = WindowsReleaseManifest {
            version: payload.version,
            build: payload.build,
            url: payload.url,
            sha256: normalize_sha256_hex(&payload.sha256)
                .context("manifest sha256 must be 64 hexadecimal characters")?,
            size: payload.size,
            notes: payload.notes,
            portable: None,
        };
        Ok((manifest, payload.seq))
    })();
    Some(result)
}

fn try_fetch_signed_manifest<F>(
    manifest_url: &str,
    sig_url: &str,
    config: &ManifestFallbackConfig<'_>,
    require_pinned_release_url: bool,
    fetch_bytes: &mut F,
) -> Result<(WindowsReleaseManifest, Option<u64>)>
where
    F: FnMut(&str, usize, bool) -> Result<Vec<u8>>,
{
    let manifest_bytes = fetch_bytes(manifest_url, MAX_MANIFEST_BYTES, true)
        .with_context(|| format!("fetch signed manifest {manifest_url}"))?;
    if let Some(envelope_res) =
        try_decode_signed_envelope_manifest(&manifest_bytes, config, require_pinned_release_url)
    {
        return envelope_res
            .map(|(manifest, seq)| (manifest, Some(seq)))
            .with_context(|| format!("invalid signed envelope from {manifest_url}"));
    }
    let sig_bytes = fetch_bytes(sig_url, MAX_SIGNATURE_BYTES, true)
        .with_context(|| format!("fetch signature {sig_url}"))?;
    let sig_str =
        std::str::from_utf8(&sig_bytes).context("detached signature is not valid UTF-8")?;
    verify_p256_signature(&manifest_bytes, sig_str, config.pubkey_x963)
        .with_context(|| format!("signature verification failed for {manifest_url}"))?;
    let manifest = parse_release_manifest_with_policy(
        &manifest_bytes,
        config.allow_loopback_http,
        require_pinned_release_url,
    )
    .with_context(|| format!("invalid signed manifest from {manifest_url}"))?;
    Ok((manifest, None))
}

/// Fetches a Windows release manifest using direct GitHub first (enforcing ECDSA P-256 `.sig`
/// or atomic [`SignedUpdateEnvelope`] verification with anti-rollback `seq` validation), then
/// signed `update-feed` CDN bases, and on the stable channel also signed GitHub mirrors resolved
/// from signed `mirrors.json` before falling back to `config.mirror_prefixes`.
///
/// Returns `Ok(None)` only when the direct GitHub Releases API for prereleases succeeded with no
/// eligible Windows manifest asset. When an atomic signed envelope is verified, also returns its
/// verified monotonic `seq` so the caller can persist `highest_seen_seq`.
pub fn fetch_manifest_with_fallback_and_seq<F>(
    config: &ManifestFallbackConfig<'_>,
    mut fetch_bytes: F,
) -> Result<Option<(WindowsReleaseManifest, Option<u64>)>>
where
    F: FnMut(&str, usize, bool) -> Result<Vec<u8>>,
{
    let mut errors = Vec::new();

    if config.channel == UpdateChannel::Stable {
        let direct_sig_url = format!("{}.sig", config.direct_stable_url);
        match try_fetch_signed_manifest(
            config.direct_stable_url,
            &direct_sig_url,
            config,
            false,
            &mut fetch_bytes,
        ) {
            Ok(verified) => return Ok(Some(verified)),
            Err(err) => errors.push(format!("direct: {err:#}")),
        }

        for base in config.cdn_bases {
            let trimmed_base = base.trim();
            let normalized_base = if trimmed_base.ends_with('/') {
                trimmed_base.to_string()
            } else {
                format!("{trimmed_base}/")
            };
            let manifest_url = format!("{normalized_base}windows-stable.json");
            let sig_url = format!("{normalized_base}windows-stable.json.sig");
            match try_fetch_signed_manifest(&manifest_url, &sig_url, config, true, &mut fetch_bytes)
            {
                Ok(verified) => return Ok(Some(verified)),
                Err(err) => errors.push(format!("cdn({trimmed_base}): {err:#}")),
            }
        }

        // Resolve signed mirrors.json from CDN before falling back to built-in mirror prefixes.
        let never_cancel = AtomicBool::new(false);
        let dynamic_mirrors = fetch_verified_mirrors_with_fetcher(
            config.cdn_bases,
            config.pubkey_x963,
            &never_cancel,
            &mut fetch_bytes,
        );
        let fallback_mirrors: Vec<String> = config
            .mirror_prefixes
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let active_mirrors = dynamic_mirrors.unwrap_or(fallback_mirrors);

        for mirror in &active_mirrors {
            let Ok(prefix) = sanitize_mirror_prefix(mirror) else {
                continue;
            };
            let manifest_url = format!("{prefix}{}", config.direct_stable_url);
            let sig_url = format!("{prefix}{}.sig", config.direct_stable_url);
            match try_fetch_signed_manifest(&manifest_url, &sig_url, config, true, &mut fetch_bytes)
            {
                Ok(verified) => return Ok(Some(verified)),
                Err(err) => errors.push(format!("mirror({prefix}): {err:#}")),
            }
        }

        bail!("all update sources failed: {}", errors.join("; "));
    }

    // Prerelease channel: try direct GitHub Releases API first (short timeout + P-256 sig), then signed CDN.
    match fetch_bytes(config.direct_releases_api_url, MAX_RELEASES_API_BYTES, true).and_then(
        |releases_bytes| {
            select_manifest_url_from_releases_json(
                &releases_bytes,
                config.channel,
                WINDOWS_MANIFEST_ASSET_NAME,
                config.allow_loopback_http,
            )
        },
    ) {
        Ok(Some(manifest_url)) => {
            let sig_url = format!("{manifest_url}.sig");
            match try_fetch_signed_manifest(
                &manifest_url,
                &sig_url,
                config,
                false,
                &mut fetch_bytes,
            ) {
                Ok(verified) => return Ok(Some(verified)),
                Err(err) => errors.push(format!("direct-manifest: {err:#}")),
            }
        }
        Ok(None) => return Ok(None),
        Err(err) => errors.push(format!("direct-api: {err}")),
    }

    for base in config.cdn_bases {
        let trimmed_base = base.trim();
        let normalized_base = if trimmed_base.ends_with('/') {
            trimmed_base.to_string()
        } else {
            format!("{trimmed_base}/")
        };
        let manifest_url = format!("{normalized_base}windows-prerelease.json");
        let sig_url = format!("{normalized_base}windows-prerelease.json.sig");
        match try_fetch_signed_manifest(&manifest_url, &sig_url, config, true, &mut fetch_bytes) {
            Ok(verified) => return Ok(Some(verified)),
            Err(err) => errors.push(format!("cdn({trimmed_base}): {err:#}")),
        }
    }

    // Fall back through verified GitHub mirrors against the signed `update-feed` prerelease feed
    // (mirroring Stable's resilience while strictly enforcing ECDSA P-256 + pinned release URL).
    let never_cancel = AtomicBool::new(false);
    let dynamic_mirrors = fetch_verified_mirrors_with_fetcher(
        config.cdn_bases,
        config.pubkey_x963,
        &never_cancel,
        &mut fetch_bytes,
    );
    let fallback_mirrors: Vec<String> = config
        .mirror_prefixes
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let active_mirrors = dynamic_mirrors.unwrap_or(fallback_mirrors);
    let raw_prerelease_url = format!("{UPDATE_FEED_RAW_GITHUB_BASE}windows-prerelease.json");
    let raw_prerelease_sig_url = format!("{raw_prerelease_url}.sig");

    for mirror in &active_mirrors {
        let Ok(prefix) = sanitize_mirror_prefix(mirror) else {
            continue;
        };
        let manifest_url = format!("{prefix}{raw_prerelease_url}");
        let sig_url = format!("{prefix}{raw_prerelease_sig_url}");
        match try_fetch_signed_manifest(&manifest_url, &sig_url, config, true, &mut fetch_bytes) {
            Ok(verified) => return Ok(Some(verified)),
            Err(err) => errors.push(format!("mirror({prefix}): {err:#}")),
        }
    }

    bail!(
        "all prerelease update sources failed: {}",
        errors.join("; ")
    )
}

/// Fetches a Windows release manifest using direct GitHub first (enforcing ECDSA P-256 `.sig`
/// or atomic [`SignedUpdateEnvelope`] verification), then signed `update-feed` CDN bases,
/// and on the stable channel also signed GitHub mirrors resolved from signed `mirrors.json`
/// before falling back to `config.mirror_prefixes`.
pub fn fetch_manifest_with_fallback<F>(
    config: &ManifestFallbackConfig<'_>,
    fetch_bytes: F,
) -> Result<Option<WindowsReleaseManifest>>
where
    F: FnMut(&str, usize, bool) -> Result<Vec<u8>>,
{
    Ok(fetch_manifest_with_fallback_and_seq(config, fetch_bytes)?.map(|(m, _)| m))
}

fn fetch_bytes_via_winhttp(
    url: &str,
    max_bytes: usize,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    fast_probe: bool,
) -> Result<Vec<u8>> {
    let parsed = validate_download_url(url, allow_loopback_http)?;
    let timeouts = if fast_probe {
        WinHttpTimeouts::FAST_PROBE
    } else {
        WinHttpTimeouts::DEFAULT
    };
    winhttp_download_bytes_with_timeouts(&parsed, max_bytes, cancel, allow_loopback_http, timeouts)
}

fn check_for_updates_with_state_and_fetcher<F>(
    feed_override: Option<&str>,
    current_version: &str,
    channel: UpdateChannel,
    allow_loopback_http: bool,
    pubkey_x963: &[u8; 65],
    state_path: &Path,
    mut fetch_bytes: F,
) -> UpdateCheckOutcome
where
    F: FnMut(&str, usize, bool) -> Result<Vec<u8>>,
{
    if let Err(err) = parse_semver(current_version) {
        return UpdateCheckOutcome::Error(format!("invalid current version: {err}"));
    }

    let highest_seen_seq = load_highest_seen_seq(state_path);
    let config = ManifestFallbackConfig {
        channel,
        allow_loopback_http,
        direct_stable_url: DEFAULT_UPDATE_FEED_URL,
        direct_releases_api_url: DEFAULT_RELEASES_API_URL,
        cdn_bases: UPDATE_FEED_CDN_BASES,
        mirror_prefixes: DEFAULT_GITHUB_MIRROR_PREFIXES,
        pubkey_x963,
        current_version,
        current_build: "0",
        highest_seen_seq,
    };

    if let Some(url) = feed_override {
        let parsed = match validate_download_url(url, allow_loopback_http) {
            Ok(p) => p,
            Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
        };
        // Unsigned feed overrides are strictly restricted to explicit loopback HTTP test URLs.
        if allow_loopback_http && !parsed.is_https {
            return match fetch_bytes(url, MAX_MANIFEST_BYTES, false) {
                Ok(bytes) => evaluate_manifest_bytes_for_channel(
                    &bytes,
                    current_version,
                    channel,
                    allow_loopback_http,
                ),
                Err(err) => UpdateCheckOutcome::Error(err.to_string()),
            };
        }
        // Production / non-loopback feed_override MUST pass ECDSA P-256 signature & anti-rollback verification.
        let sig_url = format!("{url}.sig");
        return match try_fetch_signed_manifest(url, &sig_url, &config, true, &mut fetch_bytes) {
            Ok((manifest, accepted_seq)) => {
                if let Some(seq) = accepted_seq {
                    let _ = save_highest_seen_seq(state_path, seq);
                }
                evaluate_parsed_manifest_for_channel(manifest, current_version, channel)
            }
            Err(err) => UpdateCheckOutcome::Error(format!("{err:#}")),
        };
    }

    match fetch_manifest_with_fallback_and_seq(&config, fetch_bytes) {
        Ok(Some((manifest, accepted_seq))) => {
            if let Some(seq) = accepted_seq {
                let _ = save_highest_seen_seq(state_path, seq);
            }
            evaluate_parsed_manifest_for_channel(manifest, current_version, channel)
        }
        Ok(None) => UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
            latest: current_version.to_string(),
        },
        Err(err) => UpdateCheckOutcome::Error(format!("{err:#}")),
    }
}

/// Checks `feed_url` (defaulting to [`DEFAULT_UPDATE_FEED_URL`]) over HTTPS via WinHTTP.
pub fn check_for_updates(feed_url: Option<&str>, current_version: &str) -> UpdateCheckOutcome {
    check_for_updates_with_options(feed_url, current_version, false)
}

/// Checks `feed_url` with optional loopback HTTP allowance for local integration tests.
pub fn check_for_updates_with_options(
    feed_url: Option<&str>,
    current_version: &str,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    check_for_updates_for_channel(
        feed_url,
        current_version,
        UpdateChannel::Stable,
        allow_loopback_http,
    )
}

/// Checks for updates on `channel` (`Stable` manifest feed or `Prerelease` GitHub Releases API),
/// automatically falling back to signed CDN/mirror sources when `feed_override` is `None`.
pub fn check_for_updates_for_channel(
    feed_override: Option<&str>,
    current_version: &str,
    channel: UpdateChannel,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    let cancel = AtomicBool::new(false);
    let state_path = default_updater_state_path();
    check_for_updates_with_state_and_fetcher(
        feed_override,
        current_version,
        channel,
        allow_loopback_http,
        &EMBEDDED_UPDATE_PUBKEY_X963,
        &state_path,
        |url, max_bytes, fast_probe| {
            fetch_bytes_via_winhttp(url, max_bytes, &cancel, allow_loopback_http, fast_probe)
        },
    )
}

fn fetch_verified_mirrors_with_fetcher<F>(
    cdn_bases: &[&str],
    pubkey_x963: &[u8; 65],
    cancel: &AtomicBool,
    mut fetch_bytes: F,
) -> Option<Vec<String>>
where
    F: FnMut(&str, usize, bool) -> Result<Vec<u8>>,
{
    for base in cdn_bases {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let trimmed_base = base.trim();
        let normalized_base = if trimmed_base.ends_with('/') {
            trimmed_base.to_string()
        } else {
            format!("{trimmed_base}/")
        };
        let mirrors_url = format!("{normalized_base}mirrors.json");
        let sig_url = format!("{normalized_base}mirrors.json.sig");
        let Ok(json_bytes) = fetch_bytes(&mirrors_url, MAX_MIRRORS_JSON_BYTES, true) else {
            continue;
        };
        let Ok(sig_bytes) = fetch_bytes(&sig_url, MAX_SIGNATURE_BYTES, true) else {
            continue;
        };
        let Ok(sig_str) = std::str::from_utf8(&sig_bytes) else {
            continue;
        };
        if let Ok(mirrors) = parse_and_verify_mirrors_json(&json_bytes, sig_str, pubkey_x963) {
            return Some(mirrors);
        }
    }
    None
}

fn fetch_verified_mirrors_or_default(cancel: &AtomicBool) -> Vec<String> {
    fetch_verified_mirrors_with_fetcher(
        UPDATE_FEED_CDN_BASES,
        &EMBEDDED_UPDATE_PUBKEY_X963,
        cancel,
        |url, max_bytes, fast_probe| {
            fetch_bytes_via_winhttp(url, max_bytes, cancel, false, fast_probe)
        },
    )
    .unwrap_or_else(|| {
        DEFAULT_GITHUB_MIRROR_PREFIXES
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    })
}

fn download_verified_installer_with_hooks<FResolveMirrors, FDownload>(
    manifest: &WindowsReleaseManifest,
    dest_dir: &Path,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
    resolve_mirrors_on_fallback: FResolveMirrors,
    mut attempt_download: FDownload,
) -> Result<PathBuf>
where
    FResolveMirrors: FnOnce() -> Vec<String>,
    FDownload: FnMut(&ValidatedDownloadUrl, StreamWriteSpec<'_>, bool) -> Result<()>,
{
    parse_semver(&manifest.version)
        .with_context(|| format!("invalid manifest version '{}'", manifest.version))?;
    let expected_sha = normalize_sha256_hex(&manifest.sha256)?;
    ensure!(
        manifest.size > 0 && manifest.size <= MAX_INSTALLER_BYTES,
        "manifest installer size ({}) is outside allowed bounds (1..={MAX_INSTALLER_BYTES})",
        manifest.size
    );
    ensure!(
        !dest_dir.as_os_str().is_empty()
            && !dest_dir.components().any(|c| c == Component::ParentDir),
        "unsafe installer destination directory '{}'",
        dest_dir.display()
    );
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "installer download cancelled before start"
    );

    let parsed_primary = validate_download_url(&manifest.url, allow_loopback_http)?;
    let filename = extract_safe_installer_filename(&parsed_primary)?;
    let dest = dest_dir.join(filename);

    let make_spec = || StreamWriteSpec {
        dest: &dest,
        expected_size: Some(manifest.size),
        max_bytes: MAX_INSTALLER_BYTES,
        expected_sha256: &expected_sha,
        total_hint: Some(manifest.size),
    };

    // Attempt 1: direct download (short connect/header probe timeout; full streaming timeout once connected).
    let primary_err = match attempt_download(&parsed_primary, make_spec(), true)
        .and_then(|()| validate_downloaded_installer(&dest, manifest))
    {
        Ok(()) => return Ok(dest),
        Err(err) => {
            let _ = fs::remove_file(&dest);
            err
        }
    };

    if cancel.load(Ordering::Relaxed) {
        bail!("installer download cancelled");
    }

    // Only apply third-party mirror prefixes to pinned GitHub Releases URLs.
    if !is_pinned_github_releases_url(&manifest.url) {
        return Err(primary_err);
    }

    let mirrors = resolve_mirrors_on_fallback();
    let candidates = build_download_candidates(&manifest.url, &mirrors);
    let mut errors = vec![format!("direct: {primary_err}")];

    for candidate_url in candidates.iter().skip(1) {
        if cancel.load(Ordering::Relaxed) {
            bail!("installer download cancelled");
        }
        let parsed_candidate = match validate_download_url(candidate_url, allow_loopback_http) {
            Ok(u) => u,
            Err(err) => {
                errors.push(format!("{candidate_url}: {err}"));
                continue;
            }
        };
        match attempt_download(&parsed_candidate, make_spec(), false)
            .and_then(|()| validate_downloaded_installer(&dest, manifest))
        {
            Ok(()) => return Ok(dest),
            Err(err) => {
                let _ = fs::remove_file(&dest);
                if cancel.load(Ordering::Relaxed) {
                    bail!("installer download cancelled");
                }
                errors.push(format!("{candidate_url}: {err}"));
            }
        }
    }

    bail!(
        "failed to download verified installer from all sources: {}",
        errors.join("; ")
    )
}

/// Downloads the Windows installer described by `manifest` into `dest_dir` using WinHTTP
/// (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`), trying direct GitHub first (short connect timeout)
/// and falling back through verified/default GitHub mirrors while enforcing exact size and SHA-256.
pub fn download_verified_installer(
    manifest: &WindowsReleaseManifest,
    dest_dir: &Path,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
) -> Result<PathBuf> {
    download_verified_installer_with_hooks(
        manifest,
        dest_dir,
        cancel,
        allow_loopback_http,
        || fetch_verified_mirrors_or_default(cancel),
        |parsed, spec, is_primary_direct| {
            let timeouts = if is_primary_direct {
                WinHttpTimeouts::FAST_PROBE
            } else {
                WinHttpTimeouts::DEFAULT
            };
            winhttp_stream_download_with_timeouts(
                parsed,
                spec,
                cancel,
                allow_loopback_http,
                timeouts,
                &mut |_, _| {},
            )
        },
    )
}

/// Re-verifies `path` against `expected_sha256` immediately before launching via `ShellExecuteExW`.
/// Explicitly refuses to execute setup installers when running in portable mode.
pub fn launch_verified_installer(path: &Path, expected_sha256: &str) -> Result<()> {
    ensure!(
        !crate::paths::is_portable(),
        "refusing to launch setup installer in portable mode"
    );
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("missing installer {}", path.display()))?;
    ensure!(
        !meta.file_type().is_symlink() && meta.is_file(),
        "refusing non-regular or symlinked installer {}",
        path.display()
    );
    ensure!(
        !is_non_resident_or_reparse(&meta),
        "refusing cloud placeholder or reparse installer {}",
        path.display()
    );
    ensure!(
        meta.len() > 0 && meta.len() <= MAX_INSTALLER_BYTES,
        "installer file size ({}) is outside allowed bounds (1..={MAX_INSTALLER_BYTES})",
        meta.len()
    );

    verify_file_sha256(path, expected_sha256)?;

    #[cfg(windows)]
    {
        shell_execute_installer(path)
    }

    #[cfg(not(windows))]
    {
        anyhow::bail!("launching Windows installer is only supported on Windows")
    }
}

/// Validates a portable ZIP entry name against path traversal, absolute paths, drive prefixes,
/// NUL bytes, and nested directory escapes.
pub fn validate_portable_zip_entry_name(raw_name: &str) -> Result<PathBuf> {
    ensure!(
        !raw_name.is_empty() && !raw_name.contains('\0'),
        "invalid empty or NUL-containing zip entry name"
    );
    ensure!(
        !raw_name.starts_with('/') && !raw_name.starts_with('\\'),
        "refusing absolute zip entry '{raw_name}'"
    );
    let normalized = raw_name.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    ensure!(
        !trimmed.is_empty(),
        "refusing empty zip directory entry '{raw_name}'"
    );
    ensure!(
        !trimmed.contains(':'),
        "refusing drive/ADS zip entry '{raw_name}'"
    );
    let mut clean = PathBuf::new();
    for segment in trimmed.split('/') {
        ensure!(
            !segment.is_empty() && segment != "." && segment != "..",
            "refusing path traversal zip entry '{raw_name}'"
        );
        clean.push(segment);
    }
    ensure!(
        !clean.components().any(|c| matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )),
        "refusing unsafe zip entry '{raw_name}'"
    );
    Ok(clean)
}

/// Validates a portable update ZIP archive (no traversal, no symlinks, bounded expanded size,
/// required `lumen-win.exe` entry) without modifying `install_dir`.
pub fn validate_portable_zip_archive(
    zip_path: &Path,
    max_uncompressed_bytes: u64,
) -> Result<Vec<PathBuf>> {
    let meta = fs::symlink_metadata(zip_path)
        .with_context(|| format!("missing portable zip {}", zip_path.display()))?;
    ensure!(
        !meta.file_type().is_symlink() && meta.is_file() && !is_non_resident_or_reparse(&meta),
        "refusing symlinked, non-regular, or cloud placeholder portable zip {}",
        zip_path.display()
    );
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("invalid portable update ZIP archive")?;
    ensure!(
        !archive.is_empty() && archive.len() <= MAX_PORTABLE_ZIP_ENTRIES,
        "portable zip entry count ({}) is outside allowed bounds (1..={MAX_PORTABLE_ZIP_ENTRIES})",
        archive.len()
    );

    let mut total_uncompressed = 0u64;
    let mut entries = Vec::new();
    let mut has_exe = false;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let raw_name = entry
            .name()
            .context("invalid non-UTF8 zip entry name")?
            .into_owned();
        if entry.is_dir() {
            let _ = validate_portable_zip_entry_name(&raw_name)?;
            continue;
        }
        ensure!(
            !entry.is_symlink() && entry.unix_mode().is_none_or(|m| (m & 0o170000) != 0o120000),
            "refusing symlink entry '{raw_name}' inside portable zip"
        );
        let rel = validate_portable_zip_entry_name(&raw_name)?;
        // Never allow an update archive to overwrite user data/ directory contents.
        if let Some(first) = rel.components().next() {
            let seg = first.as_os_str().to_string_lossy();
            ensure!(
                !seg.eq_ignore_ascii_case("data"),
                "refusing portable zip entry targeting protected data/ directory: '{raw_name}'"
            );
        }
        total_uncompressed = total_uncompressed
            .checked_add(entry.size())
            .context("portable zip expanded size overflow")?;
        ensure!(
            total_uncompressed <= max_uncompressed_bytes,
            "portable zip expanded size ({total_uncompressed}) exceeds limit ({max_uncompressed_bytes})"
        );
        if rel == Path::new("lumen-win.exe") {
            has_exe = true;
        }
        entries.push(rel);
    }
    ensure!(
        has_exe,
        "portable update ZIP is missing required lumen-win.exe at archive root"
    );
    Ok(entries)
}

/// Stages, verifies, and atomically applies a portable ZIP update inside `install_dir`.
/// Strictly preserves `data/` and portable marker files (`portable.flag` / `lumen.portable`),
/// and rolls back every replaced file if any swap step fails.
pub fn stage_and_apply_portable_update(
    zip_path: &Path,
    install_dir: &Path,
    expected_sha256: &str,
) -> Result<PortableUpdateReport> {
    let marker_name =
        if crate::paths::is_regular_non_reparse_file(&install_dir.join("portable.flag")) {
            "portable.flag"
        } else if crate::paths::is_regular_non_reparse_file(&install_dir.join("lumen.portable")) {
            "lumen.portable"
        } else {
            bail!(
                "refusing portable ZIP apply: target directory '{}' is missing portable marker",
                install_dir.display()
            );
        };

    verify_file_sha256(zip_path, expected_sha256)?;
    let _validated = validate_portable_zip_archive(zip_path, MAX_PORTABLE_UNCOMPRESSED_BYTES)?;

    let pid = std::process::id();
    let stage_dir = install_dir.join(format!(".lumen-update-stage-{pid}"));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir)?;

    let result = (|| -> Result<PortableUpdateReport> {
        let file = fs::File::open(zip_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        let mut staged_rel_paths: Vec<PathBuf> = Vec::new();
        let mut total_written = 0u64;

        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let entry_name = entry
                .name()
                .context("invalid non-UTF8 zip entry name")?
                .into_owned();
            let rel = validate_portable_zip_entry_name(&entry_name)?;
            let name_lower = rel.to_string_lossy().to_ascii_lowercase();
            // Preserve existing portable marker unconditionally.
            if name_lower == "portable.flag" || name_lower == "lumen.portable" {
                continue;
            }
            let out_path = stage_dir.join(&rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create(&out_path)?;
            let copied = std::io::copy(&mut entry, &mut out)?;
            total_written = total_written
                .checked_add(copied)
                .context("portable zip write size overflow")?;
            ensure!(
                total_written <= MAX_PORTABLE_UNCOMPRESSED_BYTES,
                "portable zip extracted payload exceeded max allowed size"
            );
            drop(out);
            staged_rel_paths.push(rel);
        }

        // Swap staged files in with rollback tracking.
        let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut created: Vec<PathBuf> = Vec::new();
        let mut updated_names: Vec<String> = Vec::new();

        for rel in &staged_rel_paths {
            let src = stage_dir.join(rel);
            let dst = install_dir.join(rel);
            if let Some(parent) = dst.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                rollback_portable_swap(&backups, &created);
                return Err(err.into());
            }
            if dst.exists() {
                let bak = install_dir.join(format!(
                    ".lumen-bak-{pid}-{}",
                    rel.to_string_lossy().replace(['/', '\\'], "_")
                ));
                let _ = fs::remove_file(&bak);
                if let Err(err) = fs::rename(&dst, &bak) {
                    rollback_portable_swap(&backups, &created);
                    return Err(err.into());
                }
                backups.push((dst.clone(), bak));
            } else {
                created.push(dst.clone());
            }
            if let Err(err) = fs::rename(&src, &dst) {
                rollback_portable_swap(&backups, &created);
                return Err(err.into());
            }
            updated_names.push(rel.to_string_lossy().replace('\\', "/"));
        }

        for (_dst, bak) in backups {
            let _ = fs::remove_file(bak);
        }

        Ok(PortableUpdateReport {
            install_dir: install_dir.to_path_buf(),
            updated_files: updated_names,
            preserved_marker: marker_name.to_string(),
        })
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    result
}

fn rollback_portable_swap(backups: &[(PathBuf, PathBuf)], created: &[PathBuf]) {
    for path in created.iter().rev() {
        let _ = fs::remove_file(path);
    }
    for (dst, bak) in backups.iter().rev() {
        if bak.exists() {
            let _ = fs::remove_file(dst);
            let _ = fs::rename(bak, dst);
        }
    }
}

/// Parses structured JSON output from `Get-AuthenticodeSignature`.
pub fn parse_authenticode_json(raw: &str) -> AuthenticodeStatus {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
        return AuthenticodeStatus::Invalid {
            status: "ParseError".to_string(),
            reason: "malformed Authenticode verification output".to_string(),
        };
    };
    let status = val
        .get("Status")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown");
    let reason = val
        .get("StatusMessage")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let signer = val
        .get("Subject")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match status {
        "Valid" => AuthenticodeStatus::SignedValid { signer },
        "NotSigned" => AuthenticodeStatus::DevUnsigned {
            reason: if reason.is_empty() {
                "binary is unsigned (development build)".to_string()
            } else {
                reason
            },
        },
        other => AuthenticodeStatus::Invalid {
            status: other.to_string(),
            reason: if reason.is_empty() {
                format!("Authenticode status: {other}")
            } else {
                reason
            },
        },
    }
}

/// Checks Windows Authenticode signature trust on `path` without faking validity.
/// - `SignedValid`: valid OS-trusted signature.
/// - `DevUnsigned`: unsigned build (accepted only when `require_signed == false`).
/// - `Invalid`: tampered/untrusted/unknown status (always rejected).
pub fn verify_authenticode_signature(
    path: &Path,
    require_signed: bool,
) -> Result<AuthenticodeStatus> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("missing artifact {}", path.display()))?;
    ensure!(
        !meta.file_type().is_symlink() && meta.is_file() && !is_non_resident_or_reparse(&meta),
        "refusing non-regular, symlinked, or cloud placeholder artifact {}",
        path.display()
    );

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;

        let output = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$s = Get-AuthenticodeSignature -LiteralPath $env:LUMEN_SIG_TARGET; \
                 @{ Status = $s.Status.ToString(); StatusMessage = $s.StatusMessage; \
                 Subject = if ($s.SignerCertificate) { $s.SignerCertificate.Subject } else { $null } } \
                 | ConvertTo-Json -Compress",
            ])
            .env("LUMEN_SIG_TARGET", path)
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .context("failed to invoke PowerShell Get-AuthenticodeSignature")?;
        ensure!(
            output.status.success(),
            "Get-AuthenticodeSignature failed (exit {:?})",
            output.status.code()
        );
        let parsed = parse_authenticode_json(&String::from_utf8_lossy(&output.stdout));
        match &parsed {
            AuthenticodeStatus::SignedValid { .. } => Ok(parsed),
            AuthenticodeStatus::DevUnsigned { reason } => {
                if require_signed {
                    bail!("Authenticode signature required but missing: {reason}");
                }
                Ok(parsed)
            }
            AuthenticodeStatus::Invalid { status, reason } => {
                bail!("Authenticode signature invalid ({status}): {reason}");
            }
        }
    }

    #[cfg(not(windows))]
    {
        if require_signed {
            bail!("Authenticode signature verification requires Windows");
        }
        Ok(AuthenticodeStatus::DevUnsigned {
            reason: "Authenticode verification unavailable on non-Windows host".to_string(),
        })
    }
}

#[cfg(windows)]
fn shell_execute_installer(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{S_FALSE, S_OK};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_core::PCWSTR;

    struct CoInitGuard(bool);
    impl CoInitGuard {
        fn enter() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr == S_OK || hr == S_FALSE)
        }
    }
    impl Drop for CoInitGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let _co = CoInitGuard::enter();
    let verb_w: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let file_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR::from_raw(verb_w.as_ptr()),
        lpFile: PCWSTR::from_raw(file_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut sei) }
        .with_context(|| format!("ShellExecuteExW failed for installer {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemma_runtime::Sha256;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-updater-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        h.finalize_hex()
    }

    #[test]
    fn semver_ordering_handles_stable_and_prerelease_versions() {
        assert!(is_newer_version("1.0.0", "1.0.0-rc.1"));
        assert!(is_newer_version("1.0.0-rc.1", "0.9.0"));
        assert!(is_newer_version("1.0.0-rc.10", "1.0.0-rc.2"));
        assert!(is_newer_version("1.0.0-beta", "1.0.0-alpha.1"));
        assert!(is_newer_version("1.0.0-1", "0.9.9"));
        assert!(is_newer_version("v1.0.1", "1.0.0"));

        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer_version("0.9.0", "1.0.0"));
        assert!(!is_newer_version("not-semver", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "not-semver"));
        assert!(parse_semver("01.0.0").is_err());
        assert!(parse_semver("1.0.0-").is_err());
    }

    #[test]
    fn release_manifest_parsing_and_update_evaluation() {
        let sha = "b".repeat(64);
        let json = format!(
            r#"{{
                "version": "1.1.0",
                "build": "105",
                "url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-1.1.0-win64-setup.exe",
                "sha256": "{sha}",
                "size": 1048576,
                "notes": "Phase 4 release"
            }}"#
        );

        let parsed = parse_release_manifest(json.as_bytes(), false).expect("valid manifest");
        assert_eq!(parsed.version, "1.1.0");
        assert_eq!(parsed.sha256, sha);
        assert_eq!(parsed.size, 1_048_576);

        assert_eq!(
            evaluate_manifest_bytes(json.as_bytes(), "1.0.0", false),
            UpdateCheckOutcome::Available(parsed)
        );
        assert_eq!(
            evaluate_manifest_bytes(json.as_bytes(), "1.1.0", false),
            UpdateCheckOutcome::UpToDate {
                current: "1.1.0".to_string(),
                latest: "1.1.0".to_string(),
            }
        );

        // Oversized (> 256 KiB) manifest rejected.
        let oversized = vec![b' '; MAX_MANIFEST_BYTES + 1];
        assert!(parse_release_manifest(&oversized, false).is_err());

        // Oversized (> 256 MiB) or zero installer size rejected.
        let too_big_installer = format!(
            r#"{{"version":"1.1.0","build":"1","url":"https://github.com/Surfire/Lumen/releases/download/v1.1.0/setup.exe","sha256":"{sha}","size":{},"notes":""}}"#,
            MAX_INSTALLER_BYTES + 1
        );
        assert!(parse_release_manifest(too_big_installer.as_bytes(), false).is_err());
    }

    #[test]
    fn url_validation_enforces_https_and_loopback_test_flag() {
        assert!(validate_download_url(DEFAULT_UPDATE_FEED_URL, false).is_ok());

        // Insecure http:// rejected unless explicit loopback flag is set.
        let loopback_manifest = format!(
            r#"{{
                "version": "1.2.0",
                "build": "120",
                "url": "http://127.0.0.1:41234/Lumen-1.2.0-win64-setup.exe",
                "sha256": "{}",
                "size": 4096,
                "notes": "loopback test"
            }}"#,
            "c".repeat(64)
        );
        assert!(parse_release_manifest(loopback_manifest.as_bytes(), false).is_err());
        assert!(parse_release_manifest(loopback_manifest.as_bytes(), true).is_ok());

        let ipv6_loopback = validate_download_url("http://[::1]:5000/setup.exe", true).unwrap();
        assert_eq!(
            extract_safe_installer_filename(&ipv6_loopback).unwrap(),
            "setup.exe"
        );

        // Non-loopback HTTP still rejected even when allow_loopback_http is true.
        assert!(validate_download_url("http://evil.example.com/setup.exe", true).is_err());
        assert!(validate_download_url("http://localhost:8080/setup.exe", true).is_err());

        // Unsafe path traversal or disallowed characters in filename rejected.
        assert!(
            validate_download_url("https://github.com/Surfire/Lumen/../setup.exe", false).is_err()
        );
        let bad_name =
            validate_download_url("https://github.com/Surfire/bad:name.exe", false).unwrap();
        assert!(extract_safe_installer_filename(&bad_name).is_err());

        // check_for_updates surfaces HTTPS-only policy errors cleanly.
        assert!(matches!(
            check_for_updates(Some("http://127.0.0.1:8080/feed.json"), "1.0.0"),
            UpdateCheckOutcome::Error(_)
        ));
    }

    #[test]
    fn installer_verification_and_pre_launch_reject_tampered_binaries() {
        let dir = unique_temp_dir("installer");
        fs::create_dir_all(&dir).unwrap();
        let installer_path = dir.join("Lumen-1.1.0-win64-setup.exe");
        let payload = b"MZ-synthetic-inno-setup-payload";
        fs::write(&installer_path, payload).unwrap();
        let sha = sha256_hex(payload);

        let manifest = WindowsReleaseManifest {
            version: "1.1.0".to_string(),
            build: "105".to_string(),
            url: "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-1.1.0-win64-setup.exe"
                .to_string(),
            sha256: sha.clone(),
            size: payload.len() as u64,
            notes: "test".to_string(),
            portable: None,
        };

        verify_file_sha256(&installer_path, &sha).expect("sha256 passes");
        validate_downloaded_installer(&installer_path, &manifest)
            .expect("manifest validation passes");

        // Tamper one byte -> both validation and launch_verified_installer must reject BEFORE launch.
        let mut tampered = payload.to_vec();
        tampered[5] ^= 0xFF;
        fs::write(&installer_path, &tampered).unwrap();

        assert!(validate_downloaded_installer(&installer_path, &manifest).is_err());
        let launch_err = launch_verified_installer(&installer_path, &sha)
            .unwrap_err()
            .to_string();
        assert!(
            launch_err.contains("SHA-256 mismatch"),
            "unexpected launch error: {launch_err}"
        );

        #[cfg(unix)]
        {
            fs::write(&installer_path, payload).unwrap();
            let link = dir.join("symlink-setup.exe");
            std::os::unix::fs::symlink(&installer_path, &link).unwrap();
            assert!(launch_verified_installer(&link, &sha).is_err());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_verified_installer_respects_cancellation_and_unsafe_dest() {
        let dir = unique_temp_dir("cancel");
        let manifest = WindowsReleaseManifest {
            version: "1.1.0".to_string(),
            build: "105".to_string(),
            url: "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-1.1.0-win64-setup.exe"
                .to_string(),
            sha256: "d".repeat(64),
            size: 1024,
            notes: String::new(),
            portable: None,
        };
        let cancel = AtomicBool::new(true);
        let err = download_verified_installer(&manifest, &dir, &cancel, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("cancelled"));

        let active = AtomicBool::new(false);
        let bad_dir = Path::new("foo/../bar");
        assert!(download_verified_installer(&manifest, bad_dir, &active, false).is_err());
    }

    #[test]
    fn localized_update_helpers_cover_zh_and_en() {
        let up_to_date = UpdateCheckOutcome::UpToDate {
            current: "0.8.0".to_string(),
            latest: "0.8.0".to_string(),
        };
        assert_eq!(
            localized_update_status_message(&up_to_date, false),
            "Lumen is up to date"
        );
        assert_eq!(
            localized_update_status_message(&up_to_date, true),
            "Lumen 已是最新版本"
        );

        let err_outcome = UpdateCheckOutcome::Error("manifest sha256 must be 64 hex".to_string());
        assert!(localized_update_status_message(&err_outcome, true).contains("检查更新失败"));
        assert!(localize_updater_error("SHA-256 mismatch for file", true).contains("SHA-256"));
        let net_zh = localize_updater_error("WinHttpSendRequest failed: 0x80072EFD", true);
        assert!(net_zh.contains("系统代理") && net_zh.contains("0x80072EFD"));
    }

    #[test]
    fn select_manifest_url_from_releases_json_filters_drafts_channels_and_unsafe_urls() {
        let releases_json = br#"[
            {
                "tag_name": "v2.0.0",
                "draft": true,
                "prerelease": false,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v2.0.0/lumen-update-windows.json"
                    }
                ]
            },
            {
                "tag_name": "v1.1.0-rc.2",
                "draft": false,
                "prerelease": true,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0-rc.2/lumen-update-windows.json"
                    }
                ]
            },
            {
                "tag_name": "v1.0.0",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "other.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v1.0.0/other.json"
                    },
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v1.0.0/lumen-update-windows.json"
                    }
                ]
            }
        ]"#;

        // Draft v2.0.0 ignored; prerelease v1.1.0-rc.2 ignored on Stable -> picks v1.0.0.
        assert_eq!(
            select_manifest_url_from_releases_json(
                releases_json,
                UpdateChannel::Stable,
                "lumen-update-windows.json",
                false
            )
            .unwrap()
            .as_deref(),
            Some(
                "https://github.com/Surfire/Lumen/releases/download/v1.0.0/lumen-update-windows.json"
            )
        );

        // On Prerelease, RC v1.1.0-rc.2 > v1.0.0 -> picks v1.1.0-rc.2.
        assert_eq!(
            select_manifest_url_from_releases_json(
                releases_json,
                UpdateChannel::Prerelease,
                "lumen-update-windows.json",
                false
            )
            .unwrap()
            .as_deref(),
            Some(
                "https://github.com/Surfire/Lumen/releases/download/v1.1.0-rc.2/lumen-update-windows.json"
            )
        );

        // When GA > RC exists (1.1.0 > 1.1.0-rc.2), Prerelease selects GA.
        let ga_gt_rc = br#"[
            {
                "tag_name": "v1.1.0-rc.2",
                "draft": false,
                "prerelease": true,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0-rc.2/lumen-update-windows.json"
                    }
                ]
            },
            {
                "tag_name": "v1.1.0",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0/lumen-update-windows.json"
                    }
                ]
            }
        ]"#;
        assert_eq!(
            select_manifest_url_from_releases_json(
                ga_gt_rc,
                UpdateChannel::Prerelease,
                "lumen-update-windows.json",
                false
            )
            .unwrap()
            .as_deref(),
            Some(
                "https://github.com/Surfire/Lumen/releases/download/v1.1.0/lumen-update-windows.json"
            )
        );

        // Unsafe http:// URLs are rejected; loopback http:// is only allowed when flag is true.
        let unsafe_urls = br#"[
            {
                "tag_name": "v1.3.0-rc.1",
                "draft": false,
                "prerelease": true,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "http://evil.example.com/lumen-update-windows.json"
                    }
                ]
            },
            {
                "tag_name": "v1.2.0-rc.1",
                "draft": false,
                "prerelease": true,
                "assets": [
                    {
                        "name": "lumen-update-windows.json",
                        "browser_download_url": "http://127.0.0.1:41234/lumen-update-windows.json"
                    }
                ]
            }
        ]"#;
        assert_eq!(
            select_manifest_url_from_releases_json(
                unsafe_urls,
                UpdateChannel::Prerelease,
                "lumen-update-windows.json",
                false
            )
            .unwrap(),
            None
        );
        assert_eq!(
            select_manifest_url_from_releases_json(
                unsafe_urls,
                UpdateChannel::Prerelease,
                "lumen-update-windows.json",
                true
            )
            .unwrap()
            .as_deref(),
            Some("http://127.0.0.1:41234/lumen-update-windows.json")
        );
    }

    #[test]
    fn evaluate_manifest_bytes_for_channel_respects_stable_and_prerelease_rules() {
        let sha = "e".repeat(64);
        let rc_manifest = format!(
            r#"{{
                "version": "0.9.0-rc.1",
                "build": "90",
                "url": "https://github.com/Surfire/Lumen/releases/download/v0.9.0-rc.1/Lumen-0.9.0-rc.1-win64-setup.exe",
                "sha256": "{sha}",
                "size": 2048,
                "notes": "RC build"
            }}"#
        );

        // Stable rejects prerelease manifest versions even when SemVer is newer.
        assert_eq!(
            evaluate_manifest_bytes_for_channel(
                rc_manifest.as_bytes(),
                "0.8.0",
                UpdateChannel::Stable,
                false
            ),
            UpdateCheckOutcome::UpToDate {
                current: "0.8.0".to_string(),
                latest: "0.8.0".to_string(),
            }
        );

        // Prerelease accepts newer prerelease manifest versions.
        let available = evaluate_manifest_bytes_for_channel(
            rc_manifest.as_bytes(),
            "0.8.0",
            UpdateChannel::Prerelease,
            false,
        );
        assert!(matches!(available, UpdateCheckOutcome::Available(_)));

        // Prerelease does not downgrade from GA 0.9.0 to 0.9.0-rc.1.
        assert_eq!(
            evaluate_manifest_bytes_for_channel(
                rc_manifest.as_bytes(),
                "0.9.0",
                UpdateChannel::Prerelease,
                false
            ),
            UpdateCheckOutcome::UpToDate {
                current: "0.9.0".to_string(),
                latest: "0.9.0-rc.1".to_string(),
            }
        );

        // Stable upgrades an RC installation to a GA release.
        let ga_manifest = format!(
            r#"{{
                "version": "0.9.0",
                "build": "95",
                "url": "https://github.com/Surfire/Lumen/releases/download/v0.9.0/Lumen-0.9.0-win64-setup.exe",
                "sha256": "{sha}",
                "size": 2048,
                "notes": "GA build"
            }}"#
        );
        assert!(matches!(
            evaluate_manifest_bytes_for_channel(
                ga_manifest.as_bytes(),
                "0.9.0-rc.1",
                UpdateChannel::Stable,
                false
            ),
            UpdateCheckOutcome::Available(_)
        ));
    }

    // Dedicated test-only ECDSA P-256 public key (uncompressed X9.63) and real signatures
    // so identical cryptographic tests run via Win32 CNG on Windows and OpenSSL on macOS/Linux.
    const TEST_P256_PUBKEY_X963: [u8; 65] = [
        0x04, 0x2a, 0x9e, 0xdc, 0x54, 0x98, 0xc7, 0xc1, 0x4f, 0xc2, 0x5d, 0x6c, 0xd6, 0x80, 0x4f,
        0x57, 0xd5, 0x76, 0xe5, 0x0e, 0x32, 0x6f, 0xd0, 0xf1, 0xe3, 0xdd, 0x51, 0x72, 0x19, 0xf3,
        0x83, 0x08, 0xe9, 0x56, 0x41, 0x39, 0x24, 0xd7, 0xa9, 0x6d, 0x03, 0xdf, 0x5d, 0x52, 0x06,
        0x19, 0x1a, 0xb3, 0xec, 0xa5, 0x3b, 0x1a, 0x6c, 0xb2, 0xcf, 0xdf, 0xe5, 0x24, 0x53, 0x08,
        0x32, 0x45, 0xe1, 0x8e, 0xd7,
    ];
    const TEST_BASIC_PAYLOAD: &[u8] = b"lumen-windows-updater-p256-test-payload";
    const TEST_BASIC_SIG_B64: &str =
        "KjFI5KgeH31MshfHoZC302vFy3VArr98H0E/ff9ZeNI9Q9Mf1Tph7pxa5L/RN3FcbWGV3W/p9tG8JdEhjiXdRA==";

    const TEST_SIGNED_STABLE_MANIFEST: &[u8] = br#"{"version":"1.2.0","build":"120","url":"https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe","sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","size":1048576,"notes":"Signed CDN stable release"}"#;
    const TEST_SIGNED_STABLE_SIG_B64: &str =
        "N8CM+OwXXCUgNA2fzNhxxDLFFqy5/ofpx6ebkd4uOlKpxEhTB/tJPKXC1Ref9T+JSjLiT0DGL17EEL0bKI1PRA==";

    const TEST_SIGNED_PRERELEASE_MANIFEST: &[u8] = br#"{"version":"1.3.0-rc.1","build":"130","url":"https://github.com/Surfire/Lumen/releases/download/v1.3.0-rc.1/Lumen-1.3.0-rc.1-win64-setup.exe","sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","size":2097152,"notes":"Signed CDN prerelease"}"#;
    const TEST_SIGNED_PRERELEASE_SIG_B64: &str =
        "UBoF+UIuIdJ203D7rGgKCQCO522rbCNRTjQFRzLOWPTRo0FfUX4TwO4Uk2O3Bymjp4UvIW5uyyFyX/VZWUr5oQ==";

    const TEST_SIGNED_UNPINNED_MANIFEST: &[u8] = br#"{"version":"1.9.0","build":"190","url":"https://evil.example.com/Lumen-1.9.0-win64-setup.exe","sha256":"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","size":1048576,"notes":"Signed but unpinned URL"}"#;
    const TEST_SIGNED_UNPINNED_SIG_B64: &str =
        "+BN8YjoIjSO0B1kB6Sjvc6eRDXmFVtxA+uVGs3OmMB6yWYKxXmE3HVT6tcUZqDG3acPYApoi9/VLJGu1rarwFw==";

    const TEST_MIRRORS_MIXED_JSON: &[u8] = br#"{"version":1,"updated_at":"2026-12-08T00:00:00Z","github_mirrors":["http://insecure.example.com/","https://user:pass@proxy.example.com/","https://query.example.com/?x=1","https://frag.example.com/#top","https://gh-proxy.org","https://ghfast.top/","https://GH-PROXY.ORG/"]}"#;
    const TEST_MIRRORS_MIXED_SIG_B64: &str =
        "vAaZg3pzJq+YLdgVGD2Qi0FYGMlA2S/MrY9YroQJMVEoc8IVl9t6xN/MTUuWRrMMf10SSCPg8gpCd+f5bYmwlg==";

    const TEST_MIRRORS_ALL_BAD_JSON: &[u8] = br#"{"version":1,"updated_at":"2026-12-08T00:00:00Z","github_mirrors":["http://insecure.example.com/","https://user@proxy.example.com/","https://proxy.example.com/?token=1"]}"#;
    const TEST_MIRRORS_ALL_BAD_SIG_B64: &str =
        "k3IpTz8vfQGbpclzqMAMwKrXSxb6jOGMw/MiLv9aImKzyaV4Owr3RZhsirDEmHtw5UJFf2gx0zFADnHKDbZDlg==";

    #[test]
    fn embedded_update_pubkey_and_constants_match_shared_contract() {
        const EXPECTED_HEX: &str = "0429f17d5ab0a8305a6d0f9490277fb072d81a4936346541972042cd9f141ab6c6ca65286820ff6458df89e48179577b46dc61a93fe4cf74312d08c700265b56ea";
        const EXPECTED_B64: &str = "BCnxfVqwqDBabQ+UkCd/sHLYGkk2NGVBlyBCzZ8UGrbGymUoaCD/ZFjfieSBeVd7RtxhqT/kz3QxLQjHACZbVuo=";

        let mut actual_hex = String::with_capacity(130);
        for b in EMBEDDED_UPDATE_PUBKEY_X963 {
            use std::fmt::Write as _;
            let _ = write!(actual_hex, "{b:02x}");
        }
        assert_eq!(actual_hex, EXPECTED_HEX);
        assert_eq!(
            crate::apps::base64_encode(&EMBEDDED_UPDATE_PUBKEY_X963),
            EXPECTED_B64
        );
        assert_eq!(
            decode_base64_strict(EXPECTED_B64).unwrap(),
            EMBEDDED_UPDATE_PUBKEY_X963
        );
        assert_eq!(
            DEFAULT_GITHUB_MIRROR_PREFIXES,
            &[
                "https://gh-proxy.org/",
                "https://ghfast.top/",
                "https://gh-proxy.com/",
                "https://hk.gh-proxy.com/",
            ]
        );
        assert_eq!(
            UPDATE_FEED_CDN_BASES,
            &[
                "https://fastly.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
                "https://gcore.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
                "https://cdn.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
            ]
        );
    }

    #[test]
    fn strict_base64_decoder_validates_format_and_padding() {
        assert_eq!(decode_base64_strict("Zm9vYmFy\n").unwrap(), b"foobar");
        assert_eq!(decode_base64_strict("  Zm9v\r\nYmFy  ").unwrap(), b"foobar");
        assert_eq!(decode_base64_strict("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64_strict("Zm8=").unwrap(), b"fo");

        assert!(decode_base64_strict("").is_err());
        assert!(decode_base64_strict("   \n\t").is_err());
        assert!(decode_base64_strict("abc").is_err());
        assert!(decode_base64_strict("Zm9v===").is_err());
        assert!(decode_base64_strict("Zm=v").is_err());
        assert!(decode_base64_strict("Zm 9v").is_err());
        assert!(decode_base64_strict("Zh==").is_err()); // non-zero trailing padding bits
        assert!(decode_base64_strict("Zm9=").is_err()); // non-zero trailing padding bits
    }

    #[test]
    fn ecdsa_p256_signature_verification_accepts_valid_and_rejects_tampering() {
        // Valid signature passes, including outer whitespace and line wrapping.
        verify_p256_signature(
            TEST_BASIC_PAYLOAD,
            TEST_BASIC_SIG_B64,
            &TEST_P256_PUBKEY_X963,
        )
        .expect("valid P-256 signature must verify");
        let wrapped_sig = format!(
            "  {}\r\n{}  \n",
            &TEST_BASIC_SIG_B64[..44],
            &TEST_BASIC_SIG_B64[44..]
        );
        verify_p256_signature(TEST_BASIC_PAYLOAD, &wrapped_sig, &TEST_P256_PUBKEY_X963)
            .expect("line-wrapped P-256 signature must verify");

        // 1-bit flipped payload fails.
        let mut flipped_payload = TEST_BASIC_PAYLOAD.to_vec();
        flipped_payload[0] ^= 0x01;
        assert!(
            verify_p256_signature(&flipped_payload, TEST_BASIC_SIG_B64, &TEST_P256_PUBKEY_X963)
                .is_err()
        );

        // 1-bit flipped signature fails (in r and in s).
        let raw_sig = decode_base64_strict(TEST_BASIC_SIG_B64).unwrap();
        assert_eq!(raw_sig.len(), 64);
        let mut flipped_r = raw_sig.clone();
        flipped_r[0] ^= 0x01;
        assert!(
            verify_p256_signature(
                TEST_BASIC_PAYLOAD,
                &crate::apps::base64_encode(&flipped_r),
                &TEST_P256_PUBKEY_X963,
            )
            .is_err()
        );
        let mut flipped_s = raw_sig.clone();
        flipped_s[63] ^= 0x01;
        assert!(
            verify_p256_signature(
                TEST_BASIC_PAYLOAD,
                &crate::apps::base64_encode(&flipped_s),
                &TEST_P256_PUBKEY_X963,
            )
            .is_err()
        );

        // Wrong lengths (63 bytes, 65 bytes, empty, all-zero r) fail.
        let short_sig = crate::apps::base64_encode(&raw_sig[..63]);
        assert!(
            verify_p256_signature(TEST_BASIC_PAYLOAD, &short_sig, &TEST_P256_PUBKEY_X963).is_err()
        );
        let mut long_bytes = raw_sig.clone();
        long_bytes.push(0x00);
        let long_sig = crate::apps::base64_encode(&long_bytes);
        assert!(
            verify_p256_signature(TEST_BASIC_PAYLOAD, &long_sig, &TEST_P256_PUBKEY_X963).is_err()
        );
        assert!(verify_p256_signature(TEST_BASIC_PAYLOAD, "", &TEST_P256_PUBKEY_X963).is_err());
        let zero_sig = crate::apps::base64_encode(&[0u8; 64]);
        assert!(
            verify_p256_signature(TEST_BASIC_PAYLOAD, &zero_sig, &TEST_P256_PUBKEY_X963).is_err()
        );

        // Wrong public key (production key vs test key) and invalid X9.63 header fail.
        assert!(verify_embedded_update_signature(TEST_BASIC_PAYLOAD, TEST_BASIC_SIG_B64).is_err());
        let mut bad_pubkey = TEST_P256_PUBKEY_X963;
        bad_pubkey[0] = 0x02;
        assert!(
            verify_p256_signature(TEST_BASIC_PAYLOAD, TEST_BASIC_SIG_B64, &bad_pubkey).is_err()
        );
    }

    #[test]
    fn parse_and_verify_mirrors_json_rejects_unsafe_entries_and_normalizes_https() {
        // Mixed signed mirrors.json drops HTTP, userinfo, query, and fragment entries,
        // normalizes trailing '/' and host casing, and deduplicates.
        let mirrors = parse_and_verify_mirrors_json(
            TEST_MIRRORS_MIXED_JSON,
            TEST_MIRRORS_MIXED_SIG_B64,
            &TEST_P256_PUBKEY_X963,
        )
        .expect("signed mixed mirrors.json should succeed with safe entries");
        assert_eq!(
            mirrors,
            vec![
                "https://gh-proxy.org/".to_string(),
                "https://ghfast.top/".to_string(),
            ]
        );

        // Signed mirrors.json containing ONLY HTTP/userinfo/query mirrors is rejected.
        assert!(
            parse_and_verify_mirrors_json(
                TEST_MIRRORS_ALL_BAD_JSON,
                TEST_MIRRORS_ALL_BAD_SIG_B64,
                &TEST_P256_PUBKEY_X963,
            )
            .is_err()
        );

        // Tampered payload or wrong signature is rejected.
        let mut tampered_json = TEST_MIRRORS_MIXED_JSON.to_vec();
        tampered_json[2] ^= 0x01;
        assert!(
            parse_and_verify_mirrors_json(
                &tampered_json,
                TEST_MIRRORS_MIXED_SIG_B64,
                &TEST_P256_PUBKEY_X963,
            )
            .is_err()
        );
        assert!(
            parse_and_verify_mirrors_json(
                TEST_MIRRORS_MIXED_JSON,
                TEST_BASIC_SIG_B64,
                &TEST_P256_PUBKEY_X963,
            )
            .is_err()
        );

        // Direct sanitizer checks.
        assert_eq!(
            sanitize_mirror_prefix("https://Mirror.Example.com:443/proxy").unwrap(),
            "https://mirror.example.com/proxy/"
        );
        assert_eq!(
            sanitize_mirror_prefix("https://mirror.example.com:8443").unwrap(),
            "https://mirror.example.com:8443/"
        );
        assert!(sanitize_mirror_prefix("http://gh-proxy.org/").is_err());
        assert!(sanitize_mirror_prefix("https://user:pass@gh-proxy.org/").is_err());
        assert!(sanitize_mirror_prefix("https://gh-proxy.org/?token=1").is_err());
        assert!(sanitize_mirror_prefix("https://gh-proxy.org/#frag").is_err());
        assert!(sanitize_mirror_prefix("https://gh-proxy.org/../escape/").is_err());
    }

    #[test]
    fn build_download_candidates_prefixes_only_pinned_github_releases_urls() {
        let release_url =
            "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe";
        let mirrors = vec![
            "http://insecure.example.com/".to_string(),
            "https://gh-proxy.org".to_string(),
            "https://user@bad.example.com/".to_string(),
            "https://ghfast.top/".to_string(),
            "https://gh-proxy.org/".to_string(),
        ];
        assert_eq!(
            build_download_candidates(release_url, &mirrors),
            vec![
                release_url.to_string(),
                format!("https://gh-proxy.org/{release_url}"),
                format!("https://ghfast.top/{release_url}"),
            ]
        );

        // Non-GitHub-Releases URLs (e.g. loopback or custom hosts) are never wrapped in mirrors.
        let loopback = "http://127.0.0.1:41234/Lumen-1.2.0-win64-setup.exe";
        assert_eq!(
            build_download_candidates(loopback, &mirrors),
            vec![loopback.to_string()]
        );
        let custom = "https://releases.internal.example.com/Lumen-1.2.0-win64-setup.exe";
        assert_eq!(
            build_download_candidates(custom, &mirrors),
            vec![custom.to_string()]
        );
    }

    #[test]
    fn fetch_manifest_with_fallback_stable_handles_direct_cdn_and_mirror_verification() {
        let cdn_bases = [
            "https://cdn1.example.com/feed/",
            "https://cdn2.example.com/feed/",
            "https://cdn3.example.com/feed/",
        ];
        let mirrors = ["https://gh-proxy.org/", "https://ghfast.top/"];
        let cfg = ManifestFallbackConfig {
            channel: UpdateChannel::Stable,
            allow_loopback_http: false,
            direct_stable_url: DEFAULT_UPDATE_FEED_URL,
            direct_releases_api_url: DEFAULT_RELEASES_API_URL,
            cdn_bases: &cdn_bases,
            mirror_prefixes: &mirrors,
            pubkey_x963: &TEST_P256_PUBKEY_X963,
            current_version: "1.0.0",
            current_build: "100",
            highest_seen_seq: 0,
        };

        // Case 1: Direct fails; CDN1 missing .sig; CDN2 tampered sig; CDN3 valid signed manifest.
        let mut requested_urls = Vec::new();
        let manifest = fetch_manifest_with_fallback(&cfg, |url, _max_bytes, fast_probe| {
            assert!(
                fast_probe,
                "manifest fallback probes should use fast timeout"
            );
            requested_urls.push(url.to_string());
            match url {
                u if u == DEFAULT_UPDATE_FEED_URL => anyhow::bail!("direct timeout"),
                "https://cdn1.example.com/feed/windows-stable.json" => {
                    Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
                }
                "https://cdn1.example.com/feed/windows-stable.json.sig" => {
                    anyhow::bail!("HTTP 404 missing sig")
                }
                "https://cdn2.example.com/feed/windows-stable.json" => {
                    Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
                }
                "https://cdn2.example.com/feed/windows-stable.json.sig" => {
                    // Valid Base64 64-byte signature, but for the wrong payload!
                    Ok(TEST_BASIC_SIG_B64.as_bytes().to_vec())
                }
                "https://cdn3.example.com/feed/windows-stable.json" => {
                    Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
                }
                "https://cdn3.example.com/feed/windows-stable.json.sig" => {
                    Ok(TEST_SIGNED_STABLE_SIG_B64.as_bytes().to_vec())
                }
                other => anyhow::bail!("unexpected url: {other}"),
            }
        })
        .expect("should recover from CDN3")
        .expect("stable manifest should be Some");
        assert_eq!(manifest.version, "1.2.0");
        assert!(
            requested_urls
                .iter()
                .all(|u| !u.starts_with("https://gh-proxy.org/"))
        );

        // Case 2: Direct fails; CDN returns a validly-signed manifest whose URL is NOT pinned to
        // GitHub Releases -> rejected! Falls through to mirror #1 with valid signed manifest.
        let mirror1_manifest = format!("https://gh-proxy.org/{DEFAULT_UPDATE_FEED_URL}");
        let mirror1_sig = format!("https://gh-proxy.org/{DEFAULT_UPDATE_FEED_URL}.sig");
        let cfg_unpinned = ManifestFallbackConfig {
            cdn_bases: &["https://cdn1.example.com/feed/"],
            ..cfg.clone()
        };
        let manifest_from_mirror = fetch_manifest_with_fallback(&cfg_unpinned, |url, _, _| {
            if url == DEFAULT_UPDATE_FEED_URL {
                anyhow::bail!("direct reset");
            } else if url == "https://cdn1.example.com/feed/windows-stable.json" {
                Ok(TEST_SIGNED_UNPINNED_MANIFEST.to_vec())
            } else if url == "https://cdn1.example.com/feed/windows-stable.json.sig" {
                Ok(TEST_SIGNED_UNPINNED_SIG_B64.as_bytes().to_vec())
            } else if url == mirror1_manifest {
                Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
            } else if url == mirror1_sig {
                Ok(TEST_SIGNED_STABLE_SIG_B64.as_bytes().to_vec())
            } else {
                anyhow::bail!("unexpected url: {url}")
            }
        })
        .expect("should reject unpinned CDN manifest and recover via signed mirror")
        .expect("manifest should be Some");
        assert_eq!(manifest_from_mirror.version, "1.2.0");
        assert!(is_pinned_github_releases_url(&manifest_from_mirror.url));
    }

    #[test]
    fn fetch_manifest_with_fallback_prerelease_recovers_via_signed_cdn() {
        let cdn_bases = [
            "https://cdn1.example.com/feed/",
            "https://cdn2.example.com/feed/",
        ];
        let cfg = ManifestFallbackConfig {
            channel: UpdateChannel::Prerelease,
            allow_loopback_http: false,
            direct_stable_url: DEFAULT_UPDATE_FEED_URL,
            direct_releases_api_url: DEFAULT_RELEASES_API_URL,
            cdn_bases: &cdn_bases,
            mirror_prefixes: DEFAULT_GITHUB_MIRROR_PREFIXES,
            pubkey_x963: &TEST_P256_PUBKEY_X963,
            current_version: "1.0.0",
            current_build: "100",
            highest_seen_seq: 0,
        };

        // Direct Releases API rate-limited (HTTP 403) -> CDN1 tampered -> CDN2 valid signed prerelease.
        let manifest = fetch_manifest_with_fallback(&cfg, |url, _, _| match url {
            u if u == DEFAULT_RELEASES_API_URL => {
                anyhow::bail!("download server returned HTTP 403")
            }
            "https://cdn1.example.com/feed/windows-prerelease.json" => {
                let mut tampered = TEST_SIGNED_PRERELEASE_MANIFEST.to_vec();
                tampered[0] ^= 0x01;
                Ok(tampered)
            }
            "https://cdn1.example.com/feed/windows-prerelease.json.sig" => {
                Ok(TEST_SIGNED_PRERELEASE_SIG_B64.as_bytes().to_vec())
            }
            "https://cdn2.example.com/feed/windows-prerelease.json" => {
                Ok(TEST_SIGNED_PRERELEASE_MANIFEST.to_vec())
            }
            "https://cdn2.example.com/feed/windows-prerelease.json.sig" => {
                Ok(TEST_SIGNED_PRERELEASE_SIG_B64.as_bytes().to_vec())
            }
            other => anyhow::bail!("unexpected url: {other}"),
        })
        .expect("prerelease should recover from signed CDN2")
        .expect("prerelease manifest should be Some");
        assert_eq!(manifest.version, "1.3.0-rc.1");

        // Direct Releases API succeeds with empty list -> returns Ok(None) without hitting CDN.
        let none_result = fetch_manifest_with_fallback(&cfg, |url, _, _| {
            assert_eq!(url, DEFAULT_RELEASES_API_URL);
            Ok(b"[]".to_vec())
        })
        .expect("empty releases list is valid");
        assert_eq!(none_result, None);
    }

    #[test]
    fn fetch_manifest_with_fallback_prerelease_recovers_via_signed_github_mirrors_and_rejects_unpinned()
     {
        let cdn_bases = ["https://cdn1.example.com/feed/"];
        let mirrors = ["https://gh-proxy.org/", "https://ghfast.top/"];
        let cfg = ManifestFallbackConfig {
            channel: UpdateChannel::Prerelease,
            allow_loopback_http: false,
            direct_stable_url: DEFAULT_UPDATE_FEED_URL,
            direct_releases_api_url: DEFAULT_RELEASES_API_URL,
            cdn_bases: &cdn_bases,
            mirror_prefixes: &mirrors,
            pubkey_x963: &TEST_P256_PUBKEY_X963,
            current_version: "1.0.0",
            current_build: "100",
            highest_seen_seq: 0,
        };

        let raw_pre = format!("{UPDATE_FEED_RAW_GITHUB_BASE}windows-prerelease.json");
        let mirror1_manifest = format!("https://gh-proxy.org/{raw_pre}");
        let mirror1_sig = format!("{mirror1_manifest}.sig");
        let mirror2_manifest = format!("https://ghfast.top/{raw_pre}");
        let mirror2_sig = format!("{mirror2_manifest}.sig");

        // Direct API + CDN all fail with 0x80072EFD; mirror #1 serves signed unpinned URL (rejected!);
        // mirror #2 serves valid ECDSA P-256 signed prerelease manifest -> recovers cleanly!
        let mut saw_mirror2 = false;
        let manifest = fetch_manifest_with_fallback(&cfg, |url, _, _| {
            if url == DEFAULT_RELEASES_API_URL || url.starts_with("https://cdn1.example.com/feed/")
            {
                anyhow::bail!("WinHttpSendRequest failed: 0x80072EFD");
            } else if url == mirror1_manifest {
                Ok(TEST_SIGNED_UNPINNED_MANIFEST.to_vec())
            } else if url == mirror1_sig {
                Ok(TEST_SIGNED_UNPINNED_SIG_B64.as_bytes().to_vec())
            } else if url == mirror2_manifest {
                saw_mirror2 = true;
                Ok(TEST_SIGNED_PRERELEASE_MANIFEST.to_vec())
            } else if url == mirror2_sig {
                Ok(TEST_SIGNED_PRERELEASE_SIG_B64.as_bytes().to_vec())
            } else {
                anyhow::bail!("unexpected url: {url}")
            }
        })
        .expect("prerelease should fall back to signed GitHub mirrors when direct API and CDN fail")
        .expect("prerelease manifest should be Some");

        assert!(saw_mirror2);
        assert_eq!(manifest.version, "1.3.0-rc.1");
        assert!(is_pinned_github_releases_url(&manifest.url));
    }

    #[test]
    fn download_verified_installer_fallback_recovers_and_rejects_tampered_mirror_bytes() {
        let dir = unique_temp_dir("fallback-download");
        fs::create_dir_all(&dir).unwrap();

        let valid_payload = b"MZ-verified-lumen-windows-installer-binary-payload-v1.2.0";
        let mut tampered_payload = valid_payload.to_vec();
        tampered_payload[10] ^= 0xFF;

        let manifest = WindowsReleaseManifest {
            version: "1.2.0".to_string(),
            build: "120".to_string(),
            url: "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe"
                .to_string(),
            sha256: sha256_hex(valid_payload),
            size: valid_payload.len() as u64,
            notes: "test fallback".to_string(),
            portable: None,
        };

        // 1) Primary fails -> resolve verified mirrors from CDN -> mirror1 serves tampered bytes
        //    (rejected via SHA-256!) -> mirror2 serves valid bytes -> succeeds!
        let cancel = AtomicBool::new(false);
        let mut attempts: Vec<(String, bool)> = Vec::new();
        let mut mirror_resolver_called = false;
        let downloaded = download_verified_installer_with_hooks(
            &manifest,
            &dir,
            &cancel,
            false,
            || {
                mirror_resolver_called = true;
                fetch_verified_mirrors_with_fetcher(
                    &["https://cdn1.example.com/feed/"],
                    &TEST_P256_PUBKEY_X963,
                    &cancel,
                    |url, _, _| match url {
                        "https://cdn1.example.com/feed/mirrors.json" => {
                            Ok(TEST_MIRRORS_MIXED_JSON.to_vec())
                        }
                        "https://cdn1.example.com/feed/mirrors.json.sig" => {
                            Ok(TEST_MIRRORS_MIXED_SIG_B64.as_bytes().to_vec())
                        }
                        other => anyhow::bail!("unexpected url: {other}"),
                    },
                )
                .expect("verified mirrors from CDN")
            },
            |parsed, spec, is_primary| {
                attempts.push((parsed.original.clone(), is_primary));
                if is_primary {
                    anyhow::bail!("direct github connect timeout");
                }
                let bytes: &[u8] = if parsed.original.starts_with("https://gh-proxy.org/") {
                    &tampered_payload
                } else if parsed.original.starts_with("https://ghfast.top/") {
                    valid_payload
                } else {
                    anyhow::bail!("unexpected candidate: {}", parsed.original);
                };
                let mut offset = 0usize;
                let mut reader = |buf: &mut [u8]| -> Result<usize> {
                    if offset >= bytes.len() {
                        return Ok(0);
                    }
                    let n = (bytes.len() - offset).min(buf.len());
                    buf[..n].copy_from_slice(&bytes[offset..offset + n]);
                    offset += n;
                    Ok(n)
                };
                crate::gemma_runtime::stream_verified_to_file(
                    spec,
                    &cancel,
                    &mut reader,
                    &mut |_, _| {},
                )
            },
        )
        .expect("should recover on mirror2 after mirror1 SHA-256 tamper rejection");

        assert!(mirror_resolver_called);
        assert_eq!(attempts.len(), 3);
        assert!(attempts[0].1);
        assert!(!attempts[1].1 && attempts[1].0.starts_with("https://gh-proxy.org/"));
        assert!(!attempts[2].1 && attempts[2].0.starts_with("https://ghfast.top/"));
        assert_eq!(fs::read(&downloaded).unwrap(), valid_payload);
        assert!(
            !dir.join("Lumen-1.2.0-win64-setup.exe.part").exists(),
            "staging .part file should be cleaned up"
        );

        // 2) Healthy direct download never triggers CDN mirror resolution.
        let _ = fs::remove_file(&downloaded);
        let mut resolver_called_on_direct = false;
        download_verified_installer_with_hooks(
            &manifest,
            &dir,
            &cancel,
            false,
            || {
                resolver_called_on_direct = true;
                vec![]
            },
            |_parsed, spec, is_primary| {
                assert!(is_primary);
                let mut sent = false;
                let mut reader = |buf: &mut [u8]| -> Result<usize> {
                    if sent {
                        return Ok(0);
                    }
                    sent = true;
                    buf[..valid_payload.len()].copy_from_slice(valid_payload);
                    Ok(valid_payload.len())
                };
                crate::gemma_runtime::stream_verified_to_file(
                    spec,
                    &cancel,
                    &mut reader,
                    &mut |_, _| {},
                )
            },
        )
        .expect("direct download should succeed");
        assert!(!resolver_called_on_direct);

        // 3) All mirrors tampered -> fails cleanly and leaves no tampered installer on disk.
        let _ = fs::remove_file(&downloaded);
        let all_tampered_err = download_verified_installer_with_hooks(
            &manifest,
            &dir,
            &cancel,
            false,
            || vec!["https://gh-proxy.org/".to_string()],
            |_parsed, spec, is_primary| {
                if is_primary {
                    anyhow::bail!("direct reset");
                }
                let mut sent = false;
                let mut reader = |buf: &mut [u8]| -> Result<usize> {
                    if sent {
                        return Ok(0);
                    }
                    sent = true;
                    buf[..tampered_payload.len()].copy_from_slice(&tampered_payload);
                    Ok(tampered_payload.len())
                };
                crate::gemma_runtime::stream_verified_to_file(
                    spec,
                    &cancel,
                    &mut reader,
                    &mut |_, _| {},
                )
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            all_tampered_err.contains("SHA-256"),
            "unexpected error: {all_tampered_err}"
        );
        assert!(!downloaded.exists());

        // 4) Cancellation flipped during direct failure stops immediately before mirrors.
        let cancel_mid = AtomicBool::new(false);
        let mut mirror_attempts_after_cancel = 0usize;
        let cancel_err = download_verified_installer_with_hooks(
            &manifest,
            &dir,
            &cancel_mid,
            false,
            || vec!["https://gh-proxy.org/".to_string()],
            |_parsed, _spec, is_primary| {
                if is_primary {
                    cancel_mid.store(true, Ordering::Relaxed);
                    anyhow::bail!("aborted");
                }
                mirror_attempts_after_cancel += 1;
                Ok(())
            },
        )
        .unwrap_err()
        .to_string();
        assert!(cancel_err.contains("cancelled"));
        assert_eq!(mirror_attempts_after_cancel, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn direct_github_enforces_p256_sig_resolves_mirrors_json_and_compares_build() {
        // Build tie-breaking via lumen_domain::update_envelope::compare_version_and_build.
        assert!(is_newer_version_and_build("1.0.0", "102", "1.0.0", "101"));
        assert!(!is_newer_version_and_build("1.0.0", "101", "1.0.0", "101"));
        assert!(!is_newer_version_and_build("1.0.0", "99", "1.0.0", "101"));
        assert!(is_newer_version_and_build("1.0.1", "1", "1.0.0", "999"));

        let cdn_bases = ["https://cdn1.example.com/feed/"];
        let fallback_mirrors = ["https://fallback-only.example.com/"];
        let cfg = ManifestFallbackConfig {
            channel: UpdateChannel::Stable,
            allow_loopback_http: false,
            direct_stable_url: DEFAULT_UPDATE_FEED_URL,
            direct_releases_api_url: DEFAULT_RELEASES_API_URL,
            cdn_bases: &cdn_bases,
            mirror_prefixes: &fallback_mirrors,
            pubkey_x963: &TEST_P256_PUBKEY_X963,
            current_version: "1.0.0",
            current_build: "100",
            highest_seen_seq: 0,
        };

        // Direct GitHub returns unsigned manifest (missing .sig) -> rejected, falls back to CDN ->
        // CDN manifest fails -> resolves signed mirrors.json (https://gh-proxy.org/) BEFORE fallback_mirrors!
        let mut saw_dynamic_mirror = false;
        let mirror_manifest_url = format!("https://gh-proxy.org/{DEFAULT_UPDATE_FEED_URL}");
        let mirror_sig_url = format!("https://gh-proxy.org/{DEFAULT_UPDATE_FEED_URL}.sig");
        let manifest = fetch_manifest_with_fallback(&cfg, |url, _, _| match url {
            u if u == DEFAULT_UPDATE_FEED_URL => Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec()),
            u if u == format!("{DEFAULT_UPDATE_FEED_URL}.sig") => {
                anyhow::bail!("missing direct .sig")
            }
            "https://cdn1.example.com/feed/windows-stable.json" => {
                anyhow::bail!("cdn manifest 502")
            }
            "https://cdn1.example.com/feed/mirrors.json" => Ok(TEST_MIRRORS_MIXED_JSON.to_vec()),
            "https://cdn1.example.com/feed/mirrors.json.sig" => {
                Ok(TEST_MIRRORS_MIXED_SIG_B64.as_bytes().to_vec())
            }
            u if u == mirror_manifest_url => {
                saw_dynamic_mirror = true;
                Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
            }
            u if u == mirror_sig_url => Ok(TEST_SIGNED_STABLE_SIG_B64.as_bytes().to_vec()),
            other => anyhow::bail!("unexpected url: {other}"),
        })
        .expect("should reject unsigned direct manifest and recover via signed mirrors.json")
        .expect("manifest");
        assert!(saw_dynamic_mirror);
        assert_eq!(manifest.version, "1.2.0");

        // Atomic SignedUpdateEnvelope decoded transparently via evaluate_signed_envelope (no extra .sig fetch!).
        let env_cfg = ManifestFallbackConfig {
            pubkey_x963: &TEST_ENVELOPE_PUBKEY_X963,
            ..cfg.clone()
        };
        let envelope_json = serde_json::to_vec(&SignedUpdateEnvelope {
            schema_version: 1,
            payload_b64: crate::apps::base64_encode(TEST_ENV_WIN_STABLE_SEQ10_PAYLOAD),
            sig_p256_b64: TEST_ENV_WIN_STABLE_SEQ10_SIG_B64.to_string(),
        })
        .unwrap();
        let (envelope_manifest, envelope_seq) =
            fetch_manifest_with_fallback_and_seq(&env_cfg, |url, _, _| {
                assert_eq!(
                    url, DEFAULT_UPDATE_FEED_URL,
                    "atomic envelope needs no separate .sig request"
                );
                Ok(envelope_json.clone())
            })
            .expect("atomic envelope verified")
            .expect("manifest");
        assert_eq!(envelope_manifest.version, "1.2.0");
        assert_eq!(envelope_seq, Some(10));
    }

    const TEST_ENVELOPE_PUBKEY_X963: [u8; 65] = [
        0x04, 0x2e, 0xde, 0x7e, 0xe2, 0x3f, 0x01, 0x68, 0x81, 0x49, 0x65, 0xcd, 0x1d, 0x77, 0x9f,
        0xdd, 0x12, 0x94, 0xd3, 0xa8, 0xfd, 0xcb, 0xaf, 0xcc, 0x21, 0x92, 0xab, 0x10, 0x1b, 0x5c,
        0x45, 0xb7, 0xf0, 0xd0, 0x3f, 0x7e, 0x37, 0x03, 0xb8, 0x59, 0x18, 0xe9, 0xe5, 0x1a, 0xda,
        0x40, 0x7c, 0xaf, 0x94, 0x0b, 0xe5, 0x13, 0xc2, 0x39, 0xf1, 0x35, 0xa2, 0xe0, 0xbe, 0x88,
        0x37, 0xe6, 0x49, 0x0b, 0xb1,
    ];
    const TEST_ENV_WIN_STABLE_SEQ10_PAYLOAD: &[u8] = br#"{"version":"1.2.0","build":"120","channel":"stable","platform":"windows","seq":10,"published_at":"2026-12-08T12:00:00Z","url":"https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe","sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","size":1048576,"notes":"Signed envelope v1.2.0"}"#;
    const TEST_ENV_WIN_STABLE_SEQ10_SIG_B64: &str =
        "+FHUwxhlpvw78xYRi3vMpEpF/VVg333dwYSRcq+0/ObV3s8tMwh+ibYDcVThi/4KWZYQ+ZyocImW/sJBtmKNtw==";
    const TEST_ENV_WIN_STABLE_SEQ11_PAYLOAD: &[u8] = br#"{"version":"1.3.0","build":"130","channel":"stable","platform":"windows","seq":11,"published_at":"2026-12-09T12:00:00Z","url":"https://github.com/Surfire/Lumen/releases/download/v1.3.0/Lumen-1.3.0-win64-setup.exe","sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","size":1048576,"notes":"Signed envelope v1.3.0"}"#;
    const TEST_ENV_WIN_STABLE_SEQ11_SIG_B64: &str =
        "I9TSoIUTlekUGa+uhOhQzxQbOOpxD+ZRxC5/WAyR3PYOQnZVrOvuNq6kMqKVHBzIiMP2icNxr5NHGltAlCywKQ==";
    const TEST_ENV_MACOS_WRONG_OS_PAYLOAD: &[u8] = br#"{"version":"1.5.0","build":"150","channel":"stable","platform":"macos","seq":20,"published_at":"2026-12-09T12:00:00Z","url":"https://github.com/Surfire/Lumen/releases/download/v1.5.0/Lumen-1.5.0-macos.dmg","sha256":"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","size":1048576,"notes":"Wrong OS"}"#;
    const TEST_ENV_MACOS_WRONG_OS_SIG_B64: &str =
        "qyK7xfVZEaCglEtFhJtL4ffGlrFXWZk4/oH+T5SajCpGdodmtitSxeAgGuZfe1gC733FmJSgJCFYpA9/wnUPvQ==";
    const TEST_ENV_WIN_PRERELEASE_SEQ21_PAYLOAD: &[u8] = br#"{"version":"1.4.0-rc.1","build":"140","channel":"prerelease","platform":"windows","seq":21,"published_at":"2026-12-09T12:00:00Z","url":"https://github.com/Surfire/Lumen/releases/download/v1.4.0-rc.1/Lumen-1.4.0-rc.1-win64-setup.exe","sha256":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","size":2097152,"notes":"Prerelease envelope"}"#;
    const TEST_ENV_WIN_PRERELEASE_SEQ21_SIG_B64: &str =
        "XcQlMnbJC4oa7pVrzXp9ZQkfHair2DZsqMhHPCyByYDuCaodgKfTFqVcXOPEtL7pU+VkEPuBYI6npZkA33qwow==";
    const TEST_ENV_WIN_DOWNGRADE_SEQ22_PAYLOAD: &[u8] = br#"{"version":"0.9.0","build":"90","channel":"stable","platform":"windows","seq":22,"published_at":"2026-12-09T12:00:00Z","url":"https://github.com/Surfire/Lumen/releases/download/v0.9.0/Lumen-0.9.0-win64-setup.exe","sha256":"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff","size":1048576,"notes":"Downgrade attack"}"#;
    const TEST_ENV_WIN_DOWNGRADE_SEQ22_SIG_B64: &str =
        "oGK1U2FebQB/EWweqJtNOwJEAHuPTS+DktFvnoMhY3Ae1uz8gS0wRKXNLZgY9HCf4wQvYrVlhXNgQH6boufqwg==";

    fn make_envelope_bytes(payload: &[u8], sig_b64: &str) -> Vec<u8> {
        serde_json::to_vec(&SignedUpdateEnvelope {
            schema_version: 1,
            payload_b64: crate::apps::base64_encode(payload),
            sig_p256_b64: sig_b64.to_string(),
        })
        .unwrap()
    }

    #[test]
    fn signed_envelope_enforces_anti_rollback_target_os_channel_and_metadata_binding() {
        let dir = unique_temp_dir("anti-rollback");
        fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("updater-state.json");
        assert_eq!(load_highest_seen_seq(&state_path), 0);

        let seq10 = make_envelope_bytes(
            TEST_ENV_WIN_STABLE_SEQ10_PAYLOAD,
            TEST_ENV_WIN_STABLE_SEQ10_SIG_B64,
        );
        let seq11 = make_envelope_bytes(
            TEST_ENV_WIN_STABLE_SEQ11_PAYLOAD,
            TEST_ENV_WIN_STABLE_SEQ11_SIG_B64,
        );

        // 1) Initial check with seq=10 > 0 succeeds and persists highest_seen_seq=10.
        let outcome1 = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(seq10.clone())
                } else {
                    anyhow::bail!("unexpected fallback {url}")
                }
            },
        );
        assert!(
            matches!(outcome1, UpdateCheckOutcome::Available(ref m) if m.version == "1.2.0"),
            "expected Available(1.2.0), got {outcome1:?}"
        );
        assert_eq!(load_highest_seen_seq(&state_path), 10);

        // 2) Re-checking the same latest release (equal seq 10 == 10) is idempotent:
        //    returns Available when user is still on 1.0.0, and UpToDate once on 1.2.0.
        let recheck_available = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(seq10.clone())
                } else {
                    anyhow::bail!("unexpected fallback {url}")
                }
            },
        );
        assert!(
            matches!(recheck_available, UpdateCheckOutcome::Available(ref m) if m.version == "1.2.0"),
            "equal seq re-check for older installed version must remain Available, got {recheck_available:?}"
        );
        let recheck_up_to_date = check_for_updates_with_state_and_fetcher(
            None,
            "1.2.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(seq10.clone())
                } else {
                    anyhow::bail!("unexpected fallback {url}")
                }
            },
        );
        assert!(
            matches!(
                recheck_up_to_date,
                UpdateCheckOutcome::UpToDate { ref current, ref latest }
                    if current == "1.2.0" && latest == "1.2.0"
            ),
            "equal seq re-check when already on latest version must return UpToDate, got {recheck_up_to_date:?}"
        );
        assert_eq!(load_highest_seen_seq(&state_path), 10);

        // 3) Advance to seq=11 succeeds and persists highest_seen_seq=11.
        let outcome2 = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(seq11.clone())
                } else {
                    anyhow::bail!("unexpected fallback {url}")
                }
            },
        );
        assert!(
            matches!(outcome2, UpdateCheckOutcome::Available(ref m) if m.version == "1.3.0"),
            "expected Available(1.3.0), got {outcome2:?}"
        );
        assert_eq!(load_highest_seen_seq(&state_path), 11);

        // 4) Downgrade replay attack with lower seq (10 < 11) is HARD REJECTED.
        let rollback_lt = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(seq10.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(rollback_lt, UpdateCheckOutcome::Error(ref e) if e.contains("anti-rollback")),
            "lower seq rollback must be hard-rejected, got {rollback_lt:?}"
        );
        assert_eq!(load_highest_seen_seq(&state_path), 11);

        // 5) Signed envelope for wrong target_os (macos) is HARD REJECTED.
        let wrong_os = make_envelope_bytes(
            TEST_ENV_MACOS_WRONG_OS_PAYLOAD,
            TEST_ENV_MACOS_WRONG_OS_SIG_B64,
        );
        let wrong_os_outcome = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(wrong_os.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(wrong_os_outcome, UpdateCheckOutcome::Error(ref e) if e.contains("platform")),
            "macos envelope must be rejected on windows, got {wrong_os_outcome:?}"
        );

        // 6) Signed prerelease envelope on Stable channel is HARD REJECTED.
        let prerelease_env = make_envelope_bytes(
            TEST_ENV_WIN_PRERELEASE_SEQ21_PAYLOAD,
            TEST_ENV_WIN_PRERELEASE_SEQ21_SIG_B64,
        );
        let wrong_chan_outcome = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(prerelease_env.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(wrong_chan_outcome, UpdateCheckOutcome::Error(ref e) if e.contains("channel")),
            "prerelease envelope on stable channel must be rejected, got {wrong_chan_outcome:?}"
        );

        // 7) Signed version downgrade (0.9.0 < current 1.0.0) even with higher seq=22 is HARD REJECTED.
        let downgrade_env = make_envelope_bytes(
            TEST_ENV_WIN_DOWNGRADE_SEQ22_PAYLOAD,
            TEST_ENV_WIN_DOWNGRADE_SEQ22_SIG_B64,
        );
        let downgrade_outcome = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(downgrade_env.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(downgrade_outcome, UpdateCheckOutcome::Error(ref e) if e.contains("anti-rollback")),
            "version downgrade must be rejected, got {downgrade_outcome:?}"
        );

        // 8) Tampered outer metadata (outer seq/target_os/channel disagrees with signed inner payload)
        //    is HARD REJECTED.
        let mut tampered_outer: serde_json::Value = serde_json::from_slice(&seq11).unwrap();
        tampered_outer["target_os"] = serde_json::json!("linux");
        let tampered_outer_bytes = serde_json::to_vec(&tampered_outer).unwrap();
        let fresh_state = dir.join("fresh-state.json");
        let tampered_outer_outcome = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &fresh_state,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(tampered_outer_bytes.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(tampered_outer_outcome, UpdateCheckOutcome::Error(ref e) if e.contains("target_os")),
            "tampered outer metadata must be rejected, got {tampered_outer_outcome:?}"
        );

        // 9) Tampered inner payload bytes (signature mismatch) is HARD REJECTED.
        let mut tampered_payload = TEST_ENV_WIN_STABLE_SEQ11_PAYLOAD.to_vec();
        tampered_payload[15] ^= 0x01;
        let tampered_sig_env =
            make_envelope_bytes(&tampered_payload, TEST_ENV_WIN_STABLE_SEQ11_SIG_B64);
        let tampered_sig_outcome = check_for_updates_with_state_and_fetcher(
            None,
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &fresh_state,
            |url, _, _| {
                if url == DEFAULT_UPDATE_FEED_URL {
                    Ok(tampered_sig_env.clone())
                } else {
                    anyhow::bail!("fallback blocked")
                }
            },
        );
        assert!(
            matches!(tampered_sig_outcome, UpdateCheckOutcome::Error(ref e) if e.contains("signature")),
            "tampered payload signature must be rejected, got {tampered_sig_outcome:?}"
        );
        assert_eq!(load_highest_seen_seq(&fresh_state), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn production_feed_override_blocks_unsigned_manifest_bypass() {
        let dir = unique_temp_dir("feed-override");
        fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("updater-state.json");

        // 1) Production path (allow_loopback_http=false) with unsigned HTTPS feed_override MUST fail.
        let prod_unsigned = check_for_updates_with_state_and_fetcher(
            Some("https://attacker.example.com/lumen-update-windows.json"),
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url.ends_with(".sig") {
                    anyhow::bail!("HTTP 404 no signature")
                } else {
                    Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
                }
            },
        );
        assert!(
            matches!(prod_unsigned, UpdateCheckOutcome::Error(_)),
            "production feed_override must reject unsigned manifests, got {prod_unsigned:?}"
        );

        // 2) Even with allow_loopback_http=true, non-loopback HTTPS feed_override MUST still require signature.
        let https_unsigned = check_for_updates_with_state_and_fetcher(
            Some("https://attacker.example.com/lumen-update-windows.json"),
            "1.0.0",
            UpdateChannel::Stable,
            true,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |url, _, _| {
                if url.ends_with(".sig") {
                    anyhow::bail!("HTTP 404 no signature")
                } else {
                    Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec())
                }
            },
        );
        assert!(
            matches!(https_unsigned, UpdateCheckOutcome::Error(_)),
            "non-loopback HTTPS feed_override must never bypass signature verification, got {https_unsigned:?}"
        );

        // 3) Only explicit loopback HTTP (http://127.0.0.1:...) with allow_loopback_http=true allows unsigned test feed.
        let loopback_unsigned = check_for_updates_with_state_and_fetcher(
            Some("http://127.0.0.1:41234/feed.json"),
            "1.0.0",
            UpdateChannel::Stable,
            true,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |_, _, _| Ok(TEST_SIGNED_STABLE_MANIFEST.to_vec()),
        );
        assert!(
            matches!(loopback_unsigned, UpdateCheckOutcome::Available(ref m) if m.version == "1.2.0"),
            "loopback HTTP test override should succeed, got {loopback_unsigned:?}"
        );

        // 4) Valid signed envelope over HTTPS feed_override succeeds and persists highest_seen_seq.
        let seq10 = make_envelope_bytes(
            TEST_ENV_WIN_STABLE_SEQ10_PAYLOAD,
            TEST_ENV_WIN_STABLE_SEQ10_SIG_B64,
        );
        let prod_signed = check_for_updates_with_state_and_fetcher(
            Some("https://mirror.example.com/lumen-update-windows.json"),
            "1.0.0",
            UpdateChannel::Stable,
            false,
            &TEST_ENVELOPE_PUBKEY_X963,
            &state_path,
            |_, _, _| Ok(seq10.clone()),
        );
        assert!(
            matches!(prod_signed, UpdateCheckOutcome::Available(ref m) if m.version == "1.2.0"),
            "valid signed envelope on feed_override should succeed, got {prod_signed:?}"
        );
        assert_eq!(load_highest_seen_seq(&state_path), 10);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dual_artifact_manifest_routes_portable_vs_setup_strictly() {
        let legacy_json = serde_json::json!({
            "version": "1.2.0",
            "build": "120",
            "url": "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe",
            "sha256": "a".repeat(64),
            "size": 1024,
            "notes": "legacy"
        });
        let legacy = parse_release_manifest(legacy_json.to_string().as_bytes(), false)
            .expect("legacy parses");
        assert!(legacy.portable.is_none());
        let (setup_kind, setup_url, _, _) = resolve_update_artifact(&legacy, false).unwrap();
        assert_eq!(setup_kind, UpdateArtifactKind::Setup);
        assert!(setup_url.ends_with(".exe"));
        // Portable mode MUST refuse falling back to setup .exe when manifest lacks portable ZIP.
        let err = resolve_update_artifact(&legacy, true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("portable update package is not available"));

        let dual_json = serde_json::json!({
            "version": "1.2.0",
            "build": "120",
            "url": "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe",
            "sha256": "a".repeat(64),
            "size": 1024,
            "notes": "dual",
            "portable": {
                "url": "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-portable.zip",
                "sha256": "b".repeat(64),
                "size": 2048
            }
        });
        let dual =
            parse_release_manifest(dual_json.to_string().as_bytes(), false).expect("dual parses");
        let (port_kind, port_url, port_sha, port_size) =
            resolve_update_artifact(&dual, true).unwrap();
        assert_eq!(port_kind, UpdateArtifactKind::PortableZip);
        assert!(port_url.ends_with(".zip"));
        assert_eq!(port_sha, "b".repeat(64));
        assert_eq!(port_size, 2048);

        let bad_portable_ext = serde_json::json!({
            "version": "1.2.0",
            "build": "120",
            "url": "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe",
            "sha256": "a".repeat(64),
            "size": 1024,
            "notes": "bad",
            "portable": {
                "url": "https://github.com/Surfire/Lumen/releases/download/v1.2.0/Lumen-1.2.0-win64-setup.exe",
                "sha256": "b".repeat(64),
                "size": 2048
            }
        });
        assert!(parse_release_manifest(bad_portable_ext.to_string().as_bytes(), false).is_err());
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) -> String {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, content, mode) in entries {
            let opts = SimpleFileOptions::default();
            if mode.is_some_and(|m| (m & 0o170000) == 0o120000) {
                writer
                    .add_symlink(*name, String::from_utf8_lossy(content), opts)
                    .unwrap();
            } else {
                let opts = if let Some(m) = mode {
                    opts.unix_permissions(*m)
                } else {
                    opts
                };
                writer.start_file(*name, opts).unwrap();
                writer.write_all(content).unwrap();
            }
        }
        writer.finish().unwrap();
        sha256_file_stream(path).unwrap().1
    }

    #[test]
    fn portable_zip_validation_and_apply_preserve_data_and_marker() {
        let root = unique_temp_dir("portable-zip");
        let install_dir = root.join("app");
        let data_dir = install_dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(install_dir.join("portable.flag"), b"keep-me\n").unwrap();
        fs::write(install_dir.join("lumen-win.exe"), b"old-exe-v1").unwrap();
        fs::write(install_dir.join("gemma-assets.json"), b"old-assets").unwrap();
        fs::write(data_dir.join("index.sqlite"), b"user-db").unwrap();

        // Bad archives: traversal, absolute, data/ overwrite, symlink, missing exe, size cap.
        let bad_trav = root.join("trav.zip");
        write_test_zip(
            &bad_trav,
            &[("lumen-win.exe", b"x", None), ("../evil.exe", b"y", None)],
        );
        assert!(validate_portable_zip_archive(&bad_trav, MAX_PORTABLE_UNCOMPRESSED_BYTES).is_err());

        let bad_abs = root.join("abs.zip");
        write_test_zip(&bad_abs, &[("/etc/passwd", b"x", None)]);
        assert!(validate_portable_zip_archive(&bad_abs, MAX_PORTABLE_UNCOMPRESSED_BYTES).is_err());

        let bad_data = root.join("data.zip");
        write_test_zip(
            &bad_data,
            &[
                ("lumen-win.exe", b"x", None),
                ("data/index.sqlite", b"wipe", None),
            ],
        );
        assert!(validate_portable_zip_archive(&bad_data, MAX_PORTABLE_UNCOMPRESSED_BYTES).is_err());

        let bad_sym = root.join("sym.zip");
        write_test_zip(&bad_sym, &[("lumen-win.exe", b"x", Some(0o120777))]);
        assert!(validate_portable_zip_archive(&bad_sym, MAX_PORTABLE_UNCOMPRESSED_BYTES).is_err());

        let bad_missing = root.join("missing.zip");
        write_test_zip(&bad_missing, &[("gemma-assets.json", b"{}", None)]);
        assert!(
            validate_portable_zip_archive(&bad_missing, MAX_PORTABLE_UNCOMPRESSED_BYTES).is_err()
        );

        let good_zip = root.join("good.zip");
        let good_sha = write_test_zip(
            &good_zip,
            &[
                ("lumen-win.exe", b"new-exe-v2", None),
                ("lumen.exe", b"new-cli-v2", None),
                ("gemma-assets.json", b"new-assets-v2", None),
                ("portable.flag", b"overwrite-attempt", None),
            ],
        );
        assert!(
            validate_portable_zip_archive(&good_zip, 4).is_err(),
            "size cap enforced"
        );

        // Wrong SHA-256 fails without touching existing files.
        assert!(stage_and_apply_portable_update(&good_zip, &install_dir, &"0".repeat(64)).is_err());
        assert_eq!(
            fs::read(install_dir.join("lumen-win.exe")).unwrap(),
            b"old-exe-v1"
        );

        // Non-portable target dir is rejected.
        let non_portable = root.join("standard");
        fs::create_dir_all(&non_portable).unwrap();
        assert!(stage_and_apply_portable_update(&good_zip, &non_portable, &good_sha).is_err());

        // Valid apply updates binaries, preserves data/ and original portable.flag byte-for-byte.
        let report =
            stage_and_apply_portable_update(&good_zip, &install_dir, &good_sha).expect("apply ok");
        assert_eq!(report.preserved_marker, "portable.flag");
        assert_eq!(
            fs::read(install_dir.join("lumen-win.exe")).unwrap(),
            b"new-exe-v2"
        );
        assert_eq!(
            fs::read(install_dir.join("lumen.exe")).unwrap(),
            b"new-cli-v2"
        );
        assert_eq!(
            fs::read(install_dir.join("gemma-assets.json")).unwrap(),
            b"new-assets-v2"
        );
        assert_eq!(
            fs::read(install_dir.join("portable.flag")).unwrap(),
            b"keep-me\n"
        );
        assert_eq!(fs::read(data_dir.join("index.sqlite")).unwrap(), b"user-db");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn authenticode_parser_distinguishes_signed_dev_unsigned_and_invalid() {
        let valid = parse_authenticode_json(
            r#"{"Status":"Valid","StatusMessage":"Signature verified.","Subject":"CN=Lumen"}"#,
        );
        assert_eq!(
            valid,
            AuthenticodeStatus::SignedValid {
                signer: Some("CN=Lumen".to_string())
            }
        );
        let unsigned =
            parse_authenticode_json(r#"{"Status":"NotSigned","StatusMessage":"Not signed."}"#);
        assert!(matches!(unsigned, AuthenticodeStatus::DevUnsigned { .. }));
        let invalid =
            parse_authenticode_json(r#"{"Status":"HashMismatch","StatusMessage":"File altered."}"#);
        assert!(matches!(
            invalid,
            AuthenticodeStatus::Invalid { status, .. } if status == "HashMismatch"
        ));
        assert!(matches!(
            parse_authenticode_json("not-json"),
            AuthenticodeStatus::Invalid { .. }
        ));

        #[cfg(not(windows))]
        {
            let dir = unique_temp_dir("auth-nonwin");
            fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("dummy.exe");
            fs::write(&bin, b"MZ").unwrap();
            assert!(matches!(
                verify_authenticode_signature(&bin, false).unwrap(),
                AuthenticodeStatus::DevUnsigned { .. }
            ));
            assert!(verify_authenticode_signature(&bin, true).is_err());
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn verify_authenticode_signature_sets_create_no_window_flag() {
        let prod_src = include_str!("updater.rs")
            .split("\n#[cfg(test)]")
            .next()
            .expect("updater.rs must have production section above #[cfg(test)]");
        let fn_start = prod_src
            .find("pub fn verify_authenticode_signature(")
            .expect("verify_authenticode_signature definition must exist");
        let rest = &prod_src[fn_start..];
        let fn_end = rest
            .find("\n#[cfg(windows)]\nfn shell_execute_installer(")
            .unwrap_or(rest.len());
        let body = &rest[..fn_end];

        assert!(
            body.contains("Command::new(\"powershell\")"),
            "verify_authenticode_signature should invoke powershell"
        );
        assert!(
            body.contains("std::os::windows::process::CommandExt"),
            "verify_authenticode_signature must import Windows CommandExt"
        );
        assert!(
            body.contains("CREATE_NO_WINDOW"),
            "verify_authenticode_signature must reference CREATE_NO_WINDOW"
        );
        assert!(
            body.contains(".creation_flags(CREATE_NO_WINDOW.0)"),
            "verify_authenticode_signature must set .creation_flags(CREATE_NO_WINDOW.0) to prevent console flash"
        );
    }
}
