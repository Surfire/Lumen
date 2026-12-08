//! Provider endpoint validation, loopback URL parsing, and versioned-path normalization.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, ToSocketAddrs};

/// Maximum accepted URL byte length (`1 KiB`).
pub const MAX_URL_BYTES: usize = 1024;
/// Maximum accepted model identifier byte length (`512 B`).
pub const MAX_MODEL_ID_BYTES: usize = 512;
/// Maximum accepted API key byte length (`4 KiB`).
pub const MAX_API_KEY_BYTES: usize = 4096;

/// Wire API dialect for LLM completion endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderApiFormat {
    #[default]
    OpenAiChat,
    AnthropicMessages,
}

/// Validated pure loopback HTTP authority and request path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLoopback {
    pub host_header: String,
    pub pool_key: String,
    pub addrs: Vec<SocketAddr>,
    pub path: String,
}

/// Returns `true` when `raw` uses `http://` targeting a loopback host
/// (`127.0.0.1`, `localhost`, or `[::1]`).
pub fn is_loopback_base_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if let Some(after) = authority.strip_prefix('[') {
        let Some((inner, _)) = after.split_once(']') else {
            return false;
        };
        inner
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")
}

/// Parses and validates an `http://` loopback URL and resolves its loopback socket addresses.
pub fn parse_loopback_http(url: &str) -> Result<ParsedLoopback> {
    let trimmed = url.trim();
    ensure!(!trimmed.is_empty(), "loopback URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_URL_BYTES,
        "loopback URL exceeds {MAX_URL_BYTES} bytes"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "loopback URL contains disallowed characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "loopback URL must not contain query or fragment components"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("expected http:// loopback URL")?;
    ensure!(
        scheme.eq_ignore_ascii_case("http"),
        "expected http:// loopback URL"
    );

    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "invalid loopback authority"
    );
    ensure!(
        !path_raw.split('/').any(|seg| seg == ".."),
        "loopback URL path must not contain '..'"
    );

    let (display_host, resolve_host, port) = if let Some(after) = authority.strip_prefix('[') {
        let close = after.find(']').context("unclosed IPv6 bracket")?;
        let inner = &after[..close];
        ensure!(inner == "::1", "only [::1] IPv6 loopback is permitted");
        let port = parse_port(&after[close + 1..], 80)?;
        ("[::1]".to_owned(), "::1", port)
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in loopback authority"
        );
        let (h, tail) = match authority.find(':') {
            Some(c) => (&authority[..c], &authority[c..]),
            None => (authority, ""),
        };
        let port = parse_port(tail, 80)?;
        if h == "127.0.0.1" {
            ("127.0.0.1".to_owned(), "127.0.0.1", port)
        } else if h.eq_ignore_ascii_case("localhost") {
            ("localhost".to_owned(), "localhost", port)
        } else {
            bail!("non-loopback HTTP host '{h}' rejected");
        }
    };

    let mut addrs = Vec::new();
    for addr in (resolve_host, port).to_socket_addrs()? {
        ensure!(addr.ip().is_loopback(), "host resolved outside loopback");
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    ensure!(!addrs.is_empty(), "failed to resolve loopback address");

    let host_header = if port == 80 {
        display_host.clone()
    } else {
        format!("{display_host}:{port}")
    };
    let pool_key = format!("{display_host}:{port}");
    Ok(ParsedLoopback {
        host_header,
        pool_key,
        addrs,
        path: path_raw.to_owned(),
    })
}

fn parse_port(tail: &str, default_port: u16) -> Result<u16> {
    if tail.is_empty() {
        return Ok(default_port);
    }
    let port_str = tail.strip_prefix(':').context("invalid port syntax")?;
    ensure!(
        !port_str.is_empty() && port_str.bytes().all(|b| b.is_ascii_digit()),
        "invalid port '{port_str}'"
    );
    let port: u16 = port_str.parse().context("invalid port number")?;
    ensure!(port != 0, "port must not be zero");
    Ok(port)
}

/// Returns `true` when `segment` is a versioned API path component such as
/// `v1`, `v2`, `v3`, `v4`, `v1beta`, `v1alpha`, or `v2024-06-01`.
fn is_version_segment(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() >= 2 && matches!(bytes[0], b'v' | b'V') && bytes[1].is_ascii_digit()
}

/// Extracts `(scheme_and_authority, normalized_path_without_trailing_slash)` after validating
/// security constraints (`https://` or loopback `http://`, no userinfo, no control/query/fragment/`..`).
fn validate_and_split_base_url(base_url: &str) -> Result<(String, String)> {
    let trimmed = base_url.trim();
    ensure!(!trimmed.is_empty(), "provider base URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_URL_BYTES,
        "provider base URL exceeds {MAX_URL_BYTES} bytes"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "provider base URL contains invalid characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "provider base URL must not contain query or fragment"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("provider URL must include https:// or loopback http://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    let is_https = scheme_lower == "https";
    let is_loopback = scheme_lower == "http" && is_loopback_base_url(trimmed);
    ensure!(
        is_https || is_loopback,
        "provider URL must use https:// or loopback http:// (127.0.0.1 / localhost / [::1])"
    );

    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "provider URL authority is invalid or contains userinfo"
    );

    // Validate host + optional port syntax.
    let norm_authority = if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .context("unclosed IPv6 bracket in provider URL")?;
        let inner = &after_open[..close];
        ensure!(!inner.is_empty(), "empty IPv6 host in provider URL");
        let default_port = if is_https { 443 } else { 80 };
        let port = parse_port(&after_open[close + 1..], default_port)?;
        if after_open[close + 1..].is_empty() {
            format!("[{}]", inner.to_ascii_lowercase())
        } else {
            format!("[{}]:{port}", inner.to_ascii_lowercase())
        }
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in provider URL host"
        );
        let (host, tail) = match authority.find(':') {
            Some(c) => (&authority[..c], &authority[c..]),
            None => (authority, ""),
        };
        ensure!(!host.is_empty(), "empty host in provider URL");
        let default_port = if is_https { 443 } else { 80 };
        let port = parse_port(tail, default_port)?;
        let lower_host = host.to_ascii_lowercase();
        if tail.is_empty() {
            lower_host
        } else {
            format!("{lower_host}:{port}")
        }
    };

    ensure!(
        !raw_path.split('/').any(|seg| seg == ".."),
        "provider base URL path must not contain '..'"
    );

    let norm_path = raw_path.trim_end_matches('/').to_owned();
    Ok((format!("{scheme_lower}://{norm_authority}"), norm_path))
}

/// Returns `true` if `path` already ends with a versioned API prefix (e.g., `/v1`, `/api/v3`,
/// `/api/paas/v4`, `/v1beta`) or a provider compatibility suffix (`/openai`, `/v1/openai`, etc.).
fn has_explicit_version_or_compat_path(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let Some(&last) = segments.last() else {
        return false;
    };
    if is_version_segment(last)
        || last.eq_ignore_ascii_case("openai")
        || last.eq_ignore_ascii_case("anthropic")
    {
        return true;
    }
    // Preserve paths that already include an explicit version segment earlier in the prefix,
    // e.g. `/v1beta/openai` or `/api/v3/compat`.
    segments.iter().any(|seg| is_version_segment(seg))
}

/// Normalizes a user-configured provider base URL to its concrete completion endpoint
/// without mangling versioned suffixes such as `/v1`, `/api/v3`, `/api/paas/v4`, or `/v1beta/openai`.
pub fn normalize_provider_endpoint(
    base_url: &str,
    api_format: ProviderApiFormat,
) -> Result<String> {
    let (origin, path) = validate_and_split_base_url(base_url)?;
    let lower_path = path.to_ascii_lowercase();

    let final_path = match api_format {
        ProviderApiFormat::OpenAiChat => {
            if lower_path.ends_with("/chat/completions") {
                path
            } else if has_explicit_version_or_compat_path(&path) {
                format!("{path}/chat/completions")
            } else if path.is_empty() {
                "/v1/chat/completions".to_owned()
            } else {
                format!("{path}/v1/chat/completions")
            }
        }
        ProviderApiFormat::AnthropicMessages => {
            if lower_path.ends_with("/messages") {
                path
            } else if has_explicit_version_or_compat_path(&path) {
                format!("{path}/messages")
            } else if path.is_empty() {
                "/v1/messages".to_owned()
            } else {
                format!("{path}/v1/messages")
            }
        }
    };

    Ok(format!("{origin}{final_path}"))
}

/// Normalizes a provider base URL to its `/models` discovery endpoint while preserving
/// versioned suffixes like `/v1`, `/api/v3`, `/api/paas/v4`.
pub fn normalize_models_endpoint(base_url: &str) -> Result<String> {
    let (origin, path) = validate_and_split_base_url(base_url)?;
    let lower_path = path.to_ascii_lowercase();

    let base_path = if lower_path.ends_with("/chat/completions") {
        &path[..path.len() - "/chat/completions".len()]
    } else if lower_path.ends_with("/messages") {
        &path[..path.len() - "/messages".len()]
    } else if lower_path.ends_with("/models") {
        return Ok(format!("{origin}{path}"));
    } else {
        path.as_str()
    };

    let final_path = if has_explicit_version_or_compat_path(base_path) {
        format!("{base_path}/models")
    } else if base_path.is_empty() {
        "/v1/models".to_owned()
    } else {
        format!("{base_path}/v1/models")
    };

    Ok(format!("{origin}{final_path}"))
}

/// Validates an API key (1..=4096 printable ASCII bytes, no whitespace).
pub fn validate_api_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty() && key.len() <= MAX_API_KEY_BYTES,
        "API key must be 1..={MAX_API_KEY_BYTES} bytes"
    );
    ensure!(
        key.bytes().all(|b| (33..=126).contains(&b)),
        "API key must contain printable ASCII without whitespace"
    );
    Ok(())
}

/// Validates and trims a model identifier (1..=512 bytes, no control characters).
pub fn validate_model_id(model: &str) -> Result<&str> {
    let trimmed = model.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= MAX_MODEL_ID_BYTES
            && !trimmed.chars().any(char::is_control),
        "model ID must be a non-empty string up to {MAX_MODEL_ID_BYTES} bytes without control chars"
    );
    Ok(trimmed)
}
