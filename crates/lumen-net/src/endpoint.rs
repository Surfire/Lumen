//! Provider endpoint validation, local/LAN HTTP URL parsing, and versioned-path normalization.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// Maximum accepted URL byte length (`1 KiB`).
pub const MAX_URL_BYTES: usize = 1024;
/// Maximum accepted model identifier byte length (`512 B`).
pub const MAX_MODEL_ID_BYTES: usize = 512;
/// Maximum accepted API key byte length (`4 KiB`).
pub const MAX_API_KEY_BYTES: usize = 4096;

/// Policy governing plaintext `http://` local AI and embedding endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalHttpPolicy {
    /// Strict loopback only (`127.0.0.1`, `[::1]`, `localhost`).
    #[default]
    LoopbackOnly,
    /// Loopback plus opt-in private LAN endpoints (RFC 1918 IPv4, IPv6 ULA `fc00::/7`,
    /// IPv4-mapped RFC 1918, and `.local` mDNS hostnames whose resolved IPs are strictly
    /// loopback or private LAN).
    LoopbackAndPrivateLan,
}

impl LocalHttpPolicy {
    pub const fn from_allow_lan(allow_lan_http: bool) -> Self {
        if allow_lan_http {
            Self::LoopbackAndPrivateLan
        } else {
            Self::LoopbackOnly
        }
    }

    pub const fn allows_private_lan(self) -> bool {
        matches!(self, Self::LoopbackAndPrivateLan)
    }
}

/// Wire API dialect for LLM completion endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderApiFormat {
    #[default]
    OpenAiChat,
    AnthropicMessages,
}

/// Validated pure-local (loopback or opted-in private LAN) HTTP authority and request path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLoopback {
    pub host_header: String,
    pub pool_key: String,
    pub addrs: Vec<SocketAddr>,
    pub path: String,
}

impl ParsedLoopback {
    /// Returns the normalized display host without port (e.g. `127.0.0.1`, `[::1]`,
    /// `localhost`, `192.168.1.10`, `[fd12:3456::1]`, or `ollama.local`).
    pub fn display_host(&self) -> &str {
        self.pool_key
            .rsplit_once(':')
            .map_or(self.pool_key.as_str(), |(host, _)| host)
    }
}

fn is_rfc1918_v4(v4: Ipv4Addr) -> bool {
    match v4.octets() {
        [10, ..] => true,
        [172, b, ..] if (16..=31).contains(&b) => true,
        [192, 168, ..] => true,
        _ => false,
    }
}

/// Returns `true` ONLY for private LAN IP addresses:
/// - IPv4 RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`)
/// - IPv6 Unique Local Addresses (`fc00::/7`) and IPv4-mapped RFC 1918 (`::ffff:10.x.x.x`, etc.)
///
/// Explicitly rejects loopback, `0.0.0.0/8`, link-local / cloud metadata (`169.254.0.0/16`,
/// `fe80::/10`), CGNAT (`100.64.0.0/10`), multicast, broadcast, documentation ranges,
/// unspecified (`::`), and all public IPs.
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_rfc1918_v4(v4),
        IpAddr::V6(v6) => {
            (v6.segments()[0] & 0xfe00) == 0xfc00 || v6.to_ipv4_mapped().is_some_and(is_rfc1918_v4)
        }
    }
}

/// Returns `true` when `ip` is permitted under `policy`.
///
/// - `LoopbackOnly`: strict `ip.is_loopback()` (`127.0.0.0/8` / `::1`)
/// - `LoopbackAndPrivateLan`: `ip.is_loopback() || is_private_lan_ip(ip)`
pub fn is_local_or_private_lan_ip(ip: IpAddr, policy: LocalHttpPolicy) -> bool {
    match policy {
        LocalHttpPolicy::LoopbackOnly => ip.is_loopback(),
        LocalHttpPolicy::LoopbackAndPrivateLan => ip.is_loopback() || is_private_lan_ip(ip),
    }
}

/// Returns `true` when `host` is a syntactically valid mDNS `.local` hostname:
/// at least one non-empty ASCII alphanumeric/hyphen label before `.local`, no empty labels
/// (`..`), no leading/trailing dot or hyphen, and total length `<= 253`.
pub fn is_valid_mdns_local_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    let mut count = 0usize;
    let mut last = "";
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        count += 1;
        last = label;
    }
    count >= 2 && last.eq_ignore_ascii_case("local")
}

/// Returns `true` when `host` (unbracketed or bracketed IPv6 literal, IPv4 literal, or hostname)
/// is allowed for plaintext `http://` under `policy`.
pub fn is_allowed_local_http_host(host: &str, policy: LocalHttpPolicy) -> bool {
    let unbracketed = if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
    {
        if inner.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        inner
    } else if host.contains('[') || host.contains(']') {
        return false;
    } else {
        host
    };

    if unbracketed == "127.0.0.1"
        || unbracketed == "::1"
        || unbracketed.eq_ignore_ascii_case("localhost")
    {
        return true;
    }

    match policy {
        LocalHttpPolicy::LoopbackOnly => false,
        LocalHttpPolicy::LoopbackAndPrivateLan => {
            if let Ok(ip) = unbracketed.parse::<IpAddr>() {
                is_private_lan_ip(ip)
            } else {
                is_valid_mdns_local_host(unbracketed)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalHttpTarget {
    Literal(IpAddr),
    Hostname(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedLocalHttpParts {
    display_host: String,
    target: LocalHttpTarget,
    port: u16,
    path: String,
}

fn parse_local_http_parts(url: &str, policy: LocalHttpPolicy) -> Result<ParsedLocalHttpParts> {
    let trimmed = url.trim();
    ensure!(!trimmed.is_empty(), "local HTTP URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_URL_BYTES,
        "local HTTP URL exceeds {MAX_URL_BYTES} bytes"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "local HTTP URL contains disallowed characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "local HTTP URL must not contain query or fragment components"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("expected http:// local URL")?;
    ensure!(
        scheme.eq_ignore_ascii_case("http"),
        "expected http:// local URL"
    );

    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "invalid local HTTP authority"
    );
    ensure!(
        !path_raw.split('/').any(|seg| seg == ".."),
        "local HTTP URL path must not contain '..'"
    );

    let (display_host, target, port) = if let Some(after) = authority.strip_prefix('[') {
        let close = after.find(']').context("unclosed IPv6 bracket")?;
        let inner = &after[..close];
        let v6: Ipv6Addr = inner.parse().context("invalid IPv6 literal in HTTP URL")?;
        let port = parse_port(&after[close + 1..], 80)?;
        if inner == "::1" {
            (
                "[::1]".to_owned(),
                LocalHttpTarget::Literal(IpAddr::V6(v6)),
                port,
            )
        } else if policy.allows_private_lan() && is_private_lan_ip(IpAddr::V6(v6)) {
            (
                format!("[{v6}]"),
                LocalHttpTarget::Literal(IpAddr::V6(v6)),
                port,
            )
        } else if policy.allows_private_lan() {
            bail!(
                "IPv6 HTTP host '[{inner}]' rejected; only [::1] or private LAN ULA (fc00::/7) is permitted"
            );
        } else {
            bail!("only [::1] IPv6 loopback is permitted");
        }
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in local HTTP authority"
        );
        let (h, tail) = match authority.find(':') {
            Some(c) => (&authority[..c], &authority[c..]),
            None => (authority, ""),
        };
        ensure!(!h.is_empty(), "empty host in local HTTP URL");
        let port = parse_port(tail, 80)?;
        if h == "127.0.0.1" {
            (
                "127.0.0.1".to_owned(),
                LocalHttpTarget::Literal(IpAddr::V4(Ipv4Addr::LOCALHOST)),
                port,
            )
        } else if h.eq_ignore_ascii_case("localhost") {
            (
                "localhost".to_owned(),
                LocalHttpTarget::Hostname("localhost".to_owned()),
                port,
            )
        } else if policy.allows_private_lan() {
            if let Ok(v4) = h.parse::<Ipv4Addr>() {
                ensure!(
                    is_private_lan_ip(IpAddr::V4(v4)),
                    "HTTP host '{h}' rejected; only loopback or RFC1918 private LAN IPs are permitted"
                );
                (
                    v4.to_string(),
                    LocalHttpTarget::Literal(IpAddr::V4(v4)),
                    port,
                )
            } else if is_valid_mdns_local_host(h) {
                let lower = h.to_ascii_lowercase();
                (lower.clone(), LocalHttpTarget::Hostname(lower), port)
            } else {
                bail!(
                    "HTTP host '{h}' rejected; only loopback, private LAN IP (RFC1918/ULA), or .local mDNS hostname is permitted"
                );
            }
        } else {
            bail!("non-loopback HTTP host '{h}' rejected");
        }
    };

    Ok(ParsedLocalHttpParts {
        display_host,
        target,
        port,
        path: path_raw.to_owned(),
    })
}

/// Validates an `http://` URL against `policy` syntactically without performing DNS resolution.
pub fn validate_local_http_syntax(url: &str, policy: LocalHttpPolicy) -> Result<()> {
    let _ = parse_local_http_parts(url, policy)?;
    Ok(())
}

/// Returns `true` when `raw` uses `http://` targeting a host permitted under `policy`
/// (syntax-only check; does not perform DNS resolution).
pub fn is_allowed_http_base_url(raw: &str, policy: LocalHttpPolicy) -> bool {
    parse_local_http_parts(raw, policy).is_ok()
}

/// Returns `true` when `raw` uses `http://` targeting a loopback host
/// (`127.0.0.1`, `localhost`, or `[::1]`).
pub fn is_loopback_base_url(raw: &str) -> bool {
    is_allowed_http_base_url(raw, LocalHttpPolicy::LoopbackOnly)
}

/// Parses and validates an `http://` URL under `policy`, resolving hostnames and verifying
/// that EVERY resolved `SocketAddr::ip()` satisfies [`is_local_or_private_lan_ip`].
pub fn parse_local_http_with_policy(url: &str, policy: LocalHttpPolicy) -> Result<ParsedLoopback> {
    let parts = parse_local_http_parts(url, policy)?;

    let mut addrs = Vec::new();
    match &parts.target {
        LocalHttpTarget::Literal(ip) => {
            ensure!(
                is_local_or_private_lan_ip(*ip, policy),
                "host '{}' resolved outside permitted local HTTP policy ({ip})",
                parts.display_host
            );
            addrs.push(SocketAddr::new(*ip, parts.port));
        }
        LocalHttpTarget::Hostname(resolve_host) => {
            for addr in (resolve_host.as_str(), parts.port)
                .to_socket_addrs()
                .with_context(|| format!("resolve local HTTP host '{}'", parts.display_host))?
            {
                ensure!(
                    is_local_or_private_lan_ip(addr.ip(), policy),
                    "host '{}' resolved outside permitted local HTTP policy ({})",
                    parts.display_host,
                    addr.ip()
                );
                if !addrs.contains(&addr) {
                    addrs.push(addr);
                }
            }
        }
    }
    ensure!(!addrs.is_empty(), "failed to resolve local HTTP address");

    let host_header = if parts.port == 80 {
        parts.display_host.clone()
    } else {
        format!("{}:{}", parts.display_host, parts.port)
    };
    let pool_key = format!("{}:{}", parts.display_host, parts.port);
    Ok(ParsedLoopback {
        host_header,
        pool_key,
        addrs,
        path: parts.path,
    })
}

/// Parses and validates an `http://` loopback URL and resolves its loopback socket addresses.
pub fn parse_loopback_http(url: &str) -> Result<ParsedLoopback> {
    parse_local_http_with_policy(url, LocalHttpPolicy::LoopbackOnly)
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
/// security constraints (`https://` or `http://` permitted by `policy`, no userinfo, no
/// control/query/fragment/`..`).
fn validate_and_split_base_url_with_policy(
    base_url: &str,
    policy: LocalHttpPolicy,
) -> Result<(String, String)> {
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
    let is_allowed_http = scheme_lower == "http" && is_allowed_http_base_url(trimmed, policy);
    if !is_https && !is_allowed_http {
        if policy.allows_private_lan() {
            bail!(
                "provider URL must use https:// or local/private LAN http:// (loopback, RFC1918/ULA IP, or .local)"
            );
        } else {
            bail!(
                "provider URL must use https:// or loopback http:// (127.0.0.1 / localhost / [::1])"
            );
        }
    }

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

/// Normalizes a user-configured provider base URL to its concrete completion endpoint under
/// `policy` without mangling versioned suffixes such as `/v1`, `/api/v3`, `/api/paas/v4`,
/// or `/v1beta/openai`.
pub fn normalize_provider_endpoint_with_policy(
    base_url: &str,
    api_format: ProviderApiFormat,
    policy: LocalHttpPolicy,
) -> Result<String> {
    let (origin, path) = validate_and_split_base_url_with_policy(base_url, policy)?;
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

/// Normalizes a user-configured provider base URL to its concrete completion endpoint
/// under the strict `LoopbackOnly` HTTP policy.
pub fn normalize_provider_endpoint(
    base_url: &str,
    api_format: ProviderApiFormat,
) -> Result<String> {
    normalize_provider_endpoint_with_policy(base_url, api_format, LocalHttpPolicy::LoopbackOnly)
}

/// Normalizes a provider base URL to its `/models` discovery endpoint under `policy` while
/// preserving versioned suffixes like `/v1`, `/api/v3`, `/api/paas/v4`.
pub fn normalize_models_endpoint_with_policy(
    base_url: &str,
    policy: LocalHttpPolicy,
) -> Result<String> {
    let (origin, path) = validate_and_split_base_url_with_policy(base_url, policy)?;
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

/// Normalizes a provider base URL to its `/models` discovery endpoint under the strict
/// `LoopbackOnly` HTTP policy.
pub fn normalize_models_endpoint(base_url: &str) -> Result<String> {
    normalize_models_endpoint_with_policy(base_url, LocalHttpPolicy::LoopbackOnly)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_lan_ip_enforces_rfc1918_and_ula_only() {
        for allowed in [
            "10.0.0.0",
            "10.0.0.5",
            "10.255.255.255",
            "172.16.0.0",
            "172.16.0.1",
            "172.31.255.254",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.1.100",
            "192.168.255.255",
            "fc00::1",
            "fd00::1",
            "fd12:3456::1",
            "fdff:ffff::1",
            "::ffff:10.0.0.5",
            "::ffff:172.16.0.1",
            "::ffff:192.168.1.100",
        ] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(is_private_lan_ip(ip), "expected private LAN IP: {allowed}");
            assert!(
                !is_local_or_private_lan_ip(ip, LocalHttpPolicy::LoopbackOnly),
                "private LAN IP must be rejected under LoopbackOnly: {allowed}"
            );
            assert!(
                is_local_or_private_lan_ip(ip, LocalHttpPolicy::LoopbackAndPrivateLan),
                "private LAN IP must be accepted under LoopbackAndPrivateLan: {allowed}"
            );
        }

        for rejected in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "169.254.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.2.1",
            "192.167.255.255",
            "192.169.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "1.1.1.1",
            "8.8.8.8",
            "::",
            "::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "fbff::1",
            "fe00::1",
            "2001:4860:4860::8888",
            "::ffff:0.0.0.0",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:8.8.8.8",
        ] {
            let ip: IpAddr = rejected.parse().unwrap();
            assert!(
                !is_private_lan_ip(ip),
                "expected non-private-LAN IP to be rejected: {rejected}"
            );
        }

        // Loopback IPs are allowed under both policies.
        for loopback in ["127.0.0.1", "::1"] {
            let ip: IpAddr = loopback.parse().unwrap();
            assert!(is_local_or_private_lan_ip(
                ip,
                LocalHttpPolicy::LoopbackOnly
            ));
            assert!(is_local_or_private_lan_ip(
                ip,
                LocalHttpPolicy::LoopbackAndPrivateLan
            ));
        }
    }

    #[test]
    fn mdns_host_and_policy_normalization_rules() {
        for ok in [
            "ollama.local",
            "mac-studio.local",
            "ollama.home.local",
            "GPU1.LOCAL",
        ] {
            assert!(is_valid_mdns_local_host(ok), "expected valid mDNS: {ok}");
            assert!(!is_allowed_local_http_host(
                ok,
                LocalHttpPolicy::LoopbackOnly
            ));
            assert!(is_allowed_local_http_host(
                ok,
                LocalHttpPolicy::LoopbackAndPrivateLan
            ));
        }
        for bad in [
            "",
            "local",
            ".local",
            "ollama.local.",
            "ollama..local",
            "-ollama.local",
            "ollama-.local",
            "ollama.local.evil.com",
            "bad_name.local",
            "example.com",
        ] {
            assert!(
                !is_valid_mdns_local_host(bad),
                "expected invalid mDNS: {bad}"
            );
            assert!(!is_allowed_local_http_host(
                bad,
                LocalHttpPolicy::LoopbackAndPrivateLan
            ));
        }

        // Endpoint normalization with policy.
        assert!(
            normalize_provider_endpoint(
                "http://192.168.1.100:11434",
                ProviderApiFormat::OpenAiChat
            )
            .is_err()
        );
        assert_eq!(
            normalize_provider_endpoint_with_policy(
                "http://192.168.1.100:11434",
                ProviderApiFormat::OpenAiChat,
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .unwrap(),
            "http://192.168.1.100:11434/v1/chat/completions"
        );
        assert_eq!(
            normalize_provider_endpoint_with_policy(
                "http://[fd12:3456::1]:8000/v1/",
                ProviderApiFormat::AnthropicMessages,
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .unwrap(),
            "http://[fd12:3456::1]:8000/v1/messages"
        );
        assert_eq!(
            normalize_models_endpoint_with_policy(
                "http://mac-studio.local:11434/v1",
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .unwrap(),
            "http://mac-studio.local:11434/v1/models"
        );
        assert!(
            normalize_models_endpoint_with_policy(
                "http://169.254.169.254/latest",
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .is_err()
        );

        // Policy serde contract.
        assert_eq!(
            serde_json::to_string(&LocalHttpPolicy::LoopbackOnly).unwrap(),
            "\"loopback_only\""
        );
        assert_eq!(
            serde_json::to_string(&LocalHttpPolicy::LoopbackAndPrivateLan).unwrap(),
            "\"loopback_and_private_lan\""
        );
    }
}
