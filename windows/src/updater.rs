//! Signed-URL HTTPS Windows release checking, SHA-256 installer download, and verified launch.

use crate::gemma_runtime::{
    StreamWriteSpec, is_non_resident_or_reparse, normalize_sha256_hex, sha256_file_stream,
    verify_file_size_and_sha256, winhttp_download_bytes, winhttp_stream_download,
};
use crate::settings::UpdateChannel;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering as CmpOrdering;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub use crate::gemma_runtime::{ValidatedDownloadUrl, validate_download_url};

/// Default GitHub Releases manifest feed URL for Windows Lumen builds.
pub const DEFAULT_UPDATE_FEED_URL: &str =
    "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update-windows.json";
/// GitHub Releases API URL used to discover prerelease manifests when `UpdateChannel::Prerelease` is selected.
pub const DEFAULT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Surfire/Lumen/releases?per_page=10";
/// Maximum update manifest payload size (`256 KiB`).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum GitHub Releases API JSON payload size (`1 MiB`).
pub const MAX_RELEASES_API_BYTES: usize = 1024 * 1024;
/// Maximum verified Windows installer payload size (`256 MiB`).
pub const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const WINDOWS_MANIFEST_ASSET_NAME: &str = "lumen-update-windows.json";

/// Windows release manifest published alongside GitHub Release artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsReleaseManifest {
    pub version: String,
    pub build: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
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
    } else if lower.contains("missing installer") {
        "找不到已下载的安装包".to_string()
    } else if lower.contains("symlinked")
        || lower.contains("reparse")
        || lower.contains("cloud placeholder")
    {
        "已拒绝启动符号链接或云端占位安装包".to_string()
    } else {
        err.to_string()
    }
}

/// Parsed SemVer 2.0.0 version supporting optional prerelease identifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdentifier>,
}

/// One dot-separated SemVer prerelease identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreIdentifier {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PreIdentifier {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => CmpOrdering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => CmpOrdering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            CmpOrdering::Equal => match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => CmpOrdering::Equal,
                (true, false) => CmpOrdering::Greater,
                (false, true) => CmpOrdering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            },
            non_eq => non_eq,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

fn parse_semver_num(raw: &str) -> Result<u64> {
    ensure!(
        !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()),
        "invalid numeric SemVer component '{raw}'"
    );
    ensure!(
        raw == "0" || !raw.starts_with('0'),
        "SemVer numeric component '{raw}' cannot have leading zeros"
    );
    raw.parse::<u64>()
        .with_context(|| format!("SemVer numeric component '{raw}' out of range"))
}

/// Parses a SemVer string (`major.minor.patch[-prerelease][+build]`, optional leading `v`).
pub fn parse_semver(raw: &str) -> Result<SemVer> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = without_v
        .split_once('+')
        .map_or(without_v, |(core, _)| core);
    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parse_semver_num(parts.next().context("missing major version")?)?;
    let minor = parse_semver_num(parts.next().context("missing minor version")?)?;
    let patch = parse_semver_num(parts.next().context("missing patch version")?)?;
    ensure!(
        parts.next().is_none(),
        "unexpected extra version components in '{raw}'"
    );

    let mut pre = Vec::new();
    if let Some(pre_str) = pre_raw {
        ensure!(
            !pre_str.is_empty(),
            "empty prerelease suffix in SemVer '{raw}'"
        );
        for seg in pre_str.split('.') {
            ensure!(
                !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "invalid SemVer prerelease identifier '{seg}'"
            );
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                pre.push(PreIdentifier::Numeric(parse_semver_num(seg)?));
            } else {
                pre.push(PreIdentifier::AlphaNumeric(seg.to_string()));
            }
        }
    }

    Ok(SemVer {
        major,
        minor,
        patch,
        pre,
    })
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

/// Parses and validates a Windows release manifest JSON payload.
pub fn parse_release_manifest(
    bytes: &[u8],
    allow_loopback_http: bool,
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
    extract_safe_installer_filename(&parsed_url)?;
    Ok(manifest)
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

fn fetch_and_evaluate_manifest(
    url: &str,
    current_version: &str,
    channel: UpdateChannel,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    let parsed = match validate_download_url(url, allow_loopback_http) {
        Ok(u) => u,
        Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
    };
    match winhttp_download_bytes(&parsed, MAX_MANIFEST_BYTES, cancel, allow_loopback_http) {
        Ok(bytes) => evaluate_manifest_bytes_for_channel(
            &bytes,
            current_version,
            channel,
            allow_loopback_http,
        ),
        Err(err) => UpdateCheckOutcome::Error(err.to_string()),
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

/// Checks for updates on `channel` (`Stable` manifest feed or `Prerelease` GitHub Releases API).
pub fn check_for_updates_for_channel(
    feed_override: Option<&str>,
    current_version: &str,
    channel: UpdateChannel,
    allow_loopback_http: bool,
) -> UpdateCheckOutcome {
    if let Err(err) = parse_semver(current_version) {
        return UpdateCheckOutcome::Error(format!("invalid current version: {err}"));
    }
    let cancel = AtomicBool::new(false);
    if let Some(url) = feed_override {
        return fetch_and_evaluate_manifest(
            url,
            current_version,
            channel,
            &cancel,
            allow_loopback_http,
        );
    }
    if channel == UpdateChannel::Stable {
        return fetch_and_evaluate_manifest(
            DEFAULT_UPDATE_FEED_URL,
            current_version,
            channel,
            &cancel,
            allow_loopback_http,
        );
    }

    let api_parsed = match validate_download_url(DEFAULT_RELEASES_API_URL, allow_loopback_http) {
        Ok(u) => u,
        Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
    };
    let releases_bytes = match winhttp_download_bytes(
        &api_parsed,
        MAX_RELEASES_API_BYTES,
        &cancel,
        allow_loopback_http,
    ) {
        Ok(bytes) => bytes,
        Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
    };
    let manifest_url = match select_manifest_url_from_releases_json(
        &releases_bytes,
        channel,
        WINDOWS_MANIFEST_ASSET_NAME,
        allow_loopback_http,
    ) {
        Ok(Some(url)) => url,
        Ok(None) => {
            return UpdateCheckOutcome::UpToDate {
                current: current_version.to_string(),
                latest: current_version.to_string(),
            };
        }
        Err(err) => return UpdateCheckOutcome::Error(err.to_string()),
    };
    fetch_and_evaluate_manifest(
        &manifest_url,
        current_version,
        channel,
        &cancel,
        allow_loopback_http,
    )
}

/// Downloads the Windows installer described by `manifest` into `dest_dir` using WinHTTP
/// (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`), verifying exact size and SHA-256 before atomic publish.
pub fn download_verified_installer(
    manifest: &WindowsReleaseManifest,
    dest_dir: &Path,
    cancel: &AtomicBool,
    allow_loopback_http: bool,
) -> Result<PathBuf> {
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

    let parsed = validate_download_url(&manifest.url, allow_loopback_http)?;
    let filename = extract_safe_installer_filename(&parsed)?;
    let dest = dest_dir.join(filename);

    let spec = StreamWriteSpec {
        dest: &dest,
        expected_size: Some(manifest.size),
        max_bytes: MAX_INSTALLER_BYTES,
        expected_sha256: &expected_sha,
        total_hint: Some(manifest.size),
    };
    winhttp_stream_download(&parsed, spec, cancel, allow_loopback_http, &mut |_, _| {})?;
    validate_downloaded_installer(&dest, manifest)?;
    Ok(dest)
}

/// Re-verifies `path` against `expected_sha256` immediately before launching via `ShellExecuteExW`.
pub fn launch_verified_installer(path: &Path, expected_sha256: &str) -> Result<()> {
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
}
