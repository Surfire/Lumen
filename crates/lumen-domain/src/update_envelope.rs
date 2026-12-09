//! Atomic signed update JSON envelope (`payload_b64`, `sig_p256_b64`),
//! monotonic `seq` anti-rollback validation, SemVer + build comparison,
//! and delta patch metadata resolution.

use crate::crypto::base64_decode_strict;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Maximum signed update envelope JSON size (`256 KiB`).
pub const MAX_ENVELOPE_BYTES: usize = 256 * 1024;
/// Maximum verified installer/archive size (`256 MiB`).
pub const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
/// Supported signed update envelope schema version.
pub const ENVELOPE_SCHEMA_VERSION: u32 = 1;

/// Embedded Lumen ECDSA P-256 release signing public key (uncompressed 65-byte X9.63).
pub const EMBEDDED_UPDATE_PUBKEY_X963: [u8; 65] = [
    0x04, 0x29, 0xf1, 0x7d, 0x5a, 0xb0, 0xa8, 0x30, 0x5a, 0x6d, 0x0f, 0x94, 0x90, 0x27, 0x7f, 0xb0,
    0x72, 0xd8, 0x1a, 0x49, 0x36, 0x34, 0x65, 0x41, 0x97, 0x20, 0x42, 0xcd, 0x9f, 0x14, 0x1a, 0xb6,
    0xc6, 0xca, 0x65, 0x28, 0x68, 0x20, 0xff, 0x64, 0x58, 0xdf, 0x89, 0xe4, 0x81, 0x79, 0x57, 0x7b,
    0x46, 0xdc, 0x61, 0xa9, 0x3f, 0xe4, 0xcf, 0x74, 0x31, 0x2d, 0x08, 0xc7, 0x00, 0x26, 0x5b, 0x56,
    0xea,
];

/// Update release track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Prerelease,
}

/// SemVer 2.0.0 prerelease identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreIdentifier {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PreIdentifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parsed SemVer 2.0.0 version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdentifier>,
}

impl SemVer {
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            Ordering::Equal => match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            },
            non_eq => non_eq,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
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

fn validate_build_metadata(build: &str) -> Result<()> {
    ensure!(!build.is_empty(), "empty SemVer build metadata");
    for seg in build.split('.') {
        ensure!(
            !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid SemVer build metadata identifier '{seg}'"
        );
    }
    Ok(())
}

/// Strictly parses a SemVer 2.0.0 string (`major.minor.patch[-prerelease][+build]`, optional `v`).
pub fn parse_semver(raw: &str) -> Result<SemVer> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "SemVer string is empty");
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = match without_v.split_once('+') {
        Some((core, build)) => {
            validate_build_metadata(build)?;
            core
        }
        None => without_v,
    };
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

/// Parses an integer build number string (accepting numeric strings without leading whitespace/signs).
pub fn parse_build_number(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()),
        "invalid build number '{raw}'"
    );
    trimmed
        .parse::<u64>()
        .with_context(|| format!("build number '{raw}' out of range"))
}

/// Compares `(candidate_ver, candidate_build)` against `(current_ver, current_build)`:
/// SemVer precedence first, with integer `build` tie-breaking identical versions.
pub fn compare_version_and_build(
    candidate_ver: &SemVer,
    candidate_build: u64,
    current_ver: &SemVer,
    current_build: u64,
) -> Ordering {
    candidate_ver
        .cmp(current_ver)
        .then_with(|| candidate_build.cmp(&current_build))
}

/// Binary delta patch metadata allowing smaller differential updates from a specific prior build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaPatchMetadata {
    pub from_version: String,
    pub from_build: String,
    pub from_sha256: String,
    pub patch_url: String,
    pub patch_sha256: String,
    pub patch_size: u64,
    /// Patch algorithm identifier (e.g., `"bsdiff"`, `"zstd-patch"`).
    pub algorithm: String,
}

/// Inner signed update manifest payload decoded from `SignedUpdateEnvelope::payload_b64`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePayload {
    pub version: String,
    pub build: String,
    #[serde(default)]
    pub channel: UpdateChannel,
    pub platform: String,
    /// Strictly monotonic release publication sequence number for anti-rollback enforcement.
    pub seq: u64,
    /// RFC 3339 UTC publication timestamp (e.g. `"2026-12-08T12:00:00Z"`).
    pub published_at: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub delta_patches: Vec<DeltaPatchMetadata>,
}

/// Atomic outer signed update envelope fetched in one HTTP request so payload and signature
/// can never drift across CDN cache layers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedUpdateEnvelope {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub payload_b64: String,
    pub sig_p256_b64: String,
}

const fn default_schema_version() -> u32 {
    ENVELOPE_SCHEMA_VERSION
}

/// Local anti-rollback and installed-version state provided by the host updater.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntiRollbackState {
    pub current_version: String,
    pub current_build: String,
    pub installed_sha256: Option<String>,
    pub last_accepted_seq: u64,
    pub channel: UpdateChannel,
    pub expected_platform: String,
    /// Permit `http://127.0.0.1` / `[::1]` URLs strictly for local smoke tests.
    #[serde(default)]
    pub allow_loopback_urls: bool,
}

/// Verified update evaluation result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateDecision {
    Available {
        payload: Box<UpdatePayload>,
        matched_delta: Option<Box<DeltaPatchMetadata>>,
    },
    UpToDate {
        current_version: String,
        latest_version: String,
        seq: u64,
    },
}

/// Validates and decodes an atomic [`SignedUpdateEnvelope`] JSON blob:
/// 1. Enforces byte size caps and schema version.
/// 2. Strictly Base64-decodes `payload_b64` and `sig_p256_b64` (verifying non-zero 64-byte raw
///    IEEE P1363 `r || s` or ASN.1 DER ECDSA P-256 signature shape).
/// 3. Invokes `verify_p256(payload_bytes, sig_bytes)` (host CryptoKit / Windows CNG).
/// 4. Validates SemVer, build, `published_at`, SHA-256 hex, URL security, size bounds, delta metadata.
/// 5. Enforces strict monotonic `seq` anti-rollback (`payload.seq >= state.last_accepted_seq`)
///    and prevents silent version downgrades.
pub fn verify_and_evaluate_envelope<V>(
    envelope_json: &[u8],
    state: &AntiRollbackState,
    verify_p256: V,
) -> Result<UpdateDecision>
where
    V: FnOnce(&[u8], &[u8]) -> Result<()>,
{
    ensure!(
        envelope_json.len() <= MAX_ENVELOPE_BYTES,
        "update envelope exceeded {MAX_ENVELOPE_BYTES} byte limit"
    );
    let envelope: SignedUpdateEnvelope =
        serde_json::from_slice(envelope_json).context("invalid signed update envelope JSON")?;
    ensure!(
        envelope.schema_version == ENVELOPE_SCHEMA_VERSION,
        "unsupported update envelope schema version {}",
        envelope.schema_version
    );

    let payload_bytes =
        base64_decode_strict(&envelope.payload_b64).context("failed to decode payload_b64")?;
    ensure!(
        !payload_bytes.is_empty() && payload_bytes.len() <= MAX_ENVELOPE_BYTES,
        "decoded update payload size out of bounds"
    );

    let sig_bytes =
        base64_decode_strict(&envelope.sig_p256_b64).context("failed to decode sig_p256_b64")?;
    validate_p256_signature_shape(&sig_bytes)?;

    verify_p256(&payload_bytes, &sig_bytes).context("ECDSA P-256 signature verification failed")?;

    let mut payload: UpdatePayload =
        serde_json::from_slice(&payload_bytes).context("invalid update payload JSON")?;

    // Validate payload fields strictly.
    ensure!(payload.seq > 0, "update payload seq must be positive");
    ensure!(
        payload
            .platform
            .eq_ignore_ascii_case(&state.expected_platform),
        "update payload platform '{}' does not match expected '{}'",
        payload.platform,
        state.expected_platform
    );
    validate_rfc3339_utc(&payload.published_at)?;
    payload.sha256 = normalize_sha256_hex(&payload.sha256)?;
    validate_asset_url(&payload.url, state.allow_loopback_urls)?;
    ensure!(
        payload.size > 0 && payload.size <= MAX_INSTALLER_BYTES,
        "installer size {} outside allowed bounds",
        payload.size
    );

    for delta in &mut payload.delta_patches {
        let _ = parse_semver(&delta.from_version).context("invalid delta from_version")?;
        let _ = parse_build_number(&delta.from_build).context("invalid delta from_build")?;
        delta.from_sha256 =
            normalize_sha256_hex(&delta.from_sha256).context("invalid delta from_sha256")?;
        delta.patch_sha256 =
            normalize_sha256_hex(&delta.patch_sha256).context("invalid delta patch_sha256")?;
        validate_asset_url(&delta.patch_url, state.allow_loopback_urls)
            .context("invalid delta patch_url")?;
        ensure!(
            delta.patch_size > 0 && delta.patch_size <= payload.size,
            "delta patch size {} must be in 1..={}",
            delta.patch_size,
            payload.size
        );
        ensure!(
            matches!(
                delta.algorithm.as_str(),
                "bsdiff" | "zstd-patch" | "xdelta3"
            ),
            "unsupported delta patch algorithm '{}'",
            delta.algorithm
        );
    }

    // Strict anti-rollback on monotonic `seq`.
    ensure!(
        payload.seq >= state.last_accepted_seq,
        "anti-rollback violation: payload seq {} < last accepted seq {}",
        payload.seq,
        state.last_accepted_seq
    );

    let candidate_ver = parse_semver(&payload.version).context("invalid manifest version")?;
    let candidate_build = parse_build_number(&payload.build).context("invalid manifest build")?;
    let current_ver = parse_semver(&state.current_version).context("invalid current version")?;
    let current_build =
        parse_build_number(&state.current_build).context("invalid current build")?;

    // Stable channel rejects prerelease payloads.
    if state.channel == UpdateChannel::Stable
        && (candidate_ver.is_prerelease() || payload.channel == UpdateChannel::Prerelease)
    {
        return Ok(UpdateDecision::UpToDate {
            current_version: state.current_version.clone(),
            latest_version: payload.version,
            seq: payload.seq,
        });
    }

    match compare_version_and_build(&candidate_ver, candidate_build, &current_ver, current_build) {
        Ordering::Greater => {
            let matched_delta = select_matching_delta(&payload, state).map(Box::new);
            Ok(UpdateDecision::Available {
                payload: Box::new(payload),
                matched_delta,
            })
        }
        Ordering::Equal => Ok(UpdateDecision::UpToDate {
            current_version: state.current_version.clone(),
            latest_version: payload.version,
            seq: payload.seq,
        }),
        Ordering::Less => {
            // If seq advanced yet version went backward, reject as version rollback attack.
            if payload.seq > state.last_accepted_seq {
                bail!(
                    "anti-rollback violation: manifest version {} (build {}) downgrades current {} (build {})",
                    payload.version,
                    payload.build,
                    state.current_version,
                    state.current_build
                );
            }
            Ok(UpdateDecision::UpToDate {
                current_version: state.current_version.clone(),
                latest_version: payload.version,
                seq: payload.seq,
            })
        }
    }
}

fn select_matching_delta(
    payload: &UpdatePayload,
    state: &AntiRollbackState,
) -> Option<DeltaPatchMetadata> {
    let installed_sha = state
        .installed_sha256
        .as_deref()
        .and_then(|s| normalize_sha256_hex(s).ok())?;
    let cur_ver = parse_semver(&state.current_version).ok()?;
    let cur_build = parse_build_number(&state.current_build).ok()?;

    payload
        .delta_patches
        .iter()
        .find(|d| {
            parse_semver(&d.from_version).ok().as_ref() == Some(&cur_ver)
                && parse_build_number(&d.from_build).ok() == Some(cur_build)
                && d.from_sha256 == installed_sha
        })
        .cloned()
}

fn validate_p256_signature_shape(sig: &[u8]) -> Result<()> {
    if sig.len() == 64 {
        ensure!(
            sig[..32].iter().any(|&b| b != 0) && sig[32..].iter().any(|&b| b != 0),
            "ECDSA P-256 signature r/s components must be non-zero"
        );
        return Ok(());
    }
    // Also accept ASN.1 DER ECDSA P-256 SEQUENCE (typical 68..=72 bytes starting with 0x30).
    if (8..=80).contains(&sig.len()) && sig[0] == 0x30 {
        return Ok(());
    }
    bail!(
        "ECDSA P-256 signature must be 64-byte raw P1363 or DER, got {} bytes",
        sig.len()
    );
}

fn normalize_sha256_hex(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()),
        "SHA-256 must be 64 hexadecimal characters"
    );
    Ok(trimmed.to_ascii_lowercase())
}

fn validate_asset_url(raw: &str, allow_loopback: bool) -> Result<()> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= 2048
            && !trimmed
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace()),
        "unsafe installer URL"
    );
    let (scheme, rest) = trimmed
        .split_once("://")
        .context("installer URL missing scheme")?;
    let authority = rest.split('/').next().unwrap_or("");
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "installer URL authority invalid or contains userinfo"
    );
    if scheme.eq_ignore_ascii_case("https") {
        return Ok(());
    }
    if allow_loopback && scheme.eq_ignore_ascii_case("http") {
        let host = if let Some(after) = authority.strip_prefix('[') {
            after.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        if matches!(host, "127.0.0.1" | "::1") || host.eq_ignore_ascii_case("localhost") {
            return Ok(());
        }
    }
    bail!("installer URL must use https://")
}

fn validate_rfc3339_utc(ts: &str) -> Result<()> {
    // Expects `YYYY-MM-DDTHH:MM:SSZ` (or fractional seconds before `Z`).
    let b = ts.as_bytes();
    ensure!(
        b.len() >= 20
            && b[4] == b'-'
            && b[7] == b'-'
            && (b[10] == b'T' || b[10] == b't')
            && b[13] == b':'
            && b[16] == b':'
            && (b.ends_with(b"Z") || b.ends_with(b"z")),
        "published_at must be an RFC 3339 UTC timestamp"
    );
    ensure!(
        b[..4].iter().all(u8::is_ascii_digit)
            && b[5..7].iter().all(u8::is_ascii_digit)
            && b[8..10].iter().all(u8::is_ascii_digit)
            && b[11..13].iter().all(u8::is_ascii_digit)
            && b[14..16].iter().all(u8::is_ascii_digit)
            && b[17..19].iter().all(u8::is_ascii_digit),
        "published_at contains non-digit date/time fields"
    );
    Ok(())
}
