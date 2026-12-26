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
    /// Loopback plus opt-in private LAN / Tailscale endpoints (RFC 1918 IPv4, Tailscale CGNAT
    /// `100.64.0.0/10`, IPv6 ULA `fc00::/7` including `fd7a:115c:a1e0::/48`, IPv4-mapped
    /// RFC 1918 / CGNAT, `.local` mDNS hostnames resolving strictly to local/LAN IPs, and
    /// `*.ts.net` Tailscale MagicDNS hostnames resolving strictly to Tailscale IPs).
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

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    matches!(v4.octets(), [100, b, ..] if (64..=127).contains(&b))
}

fn is_private_or_cgnat_v4(v4: Ipv4Addr) -> bool {
    match v4.octets() {
        [10, ..] => true,
        [100, b, ..] if (64..=127).contains(&b) => true,
        [172, b, ..] if (16..=31).contains(&b) => true,
        [192, 168, ..] => true,
        _ => false,
    }
}

/// Returns `true` ONLY for private LAN or Tailscale IP addresses:
/// - IPv4 RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and RFC 6598 CGNAT (`100.64.0.0/10`)
/// - IPv6 Unique Local Addresses (`fc00::/7`, including Tailscale `fd7a:115c:a1e0::/48`) and
///   IPv4-mapped RFC 1918 / CGNAT (`::ffff:10.x.x.x`, `::ffff:100.64.0.0/106`, etc.)
///
/// Explicitly rejects loopback, `0.0.0.0/8`, link-local / cloud metadata (`169.254.0.0/16`,
/// `fe80::/10`), `100.63.255.255`, `100.128.0.0`, multicast, broadcast, documentation ranges,
/// unspecified (`::`), and all public IPs.
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_or_cgnat_v4(v4),
        IpAddr::V6(v6) => {
            (v6.segments()[0] & 0xfe00) == 0xfc00
                || v6.to_ipv4_mapped().is_some_and(is_private_or_cgnat_v4)
        }
    }
}

/// Returns `true` ONLY for Tailscale IP addresses:
/// - IPv4 Tailscale CGNAT (`100.64.0.0/10`, RFC 6598)
/// - IPv6 Tailscale ULA (`fd7a:115c:a1e0::/48`)
/// - IPv4-mapped Tailscale CGNAT (`::ffff:100.64.0.0/106`)
pub fn is_tailscale_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_cgnat_v4(v4),
        IpAddr::V6(v6) => {
            matches!(v6.segments(), [0xfd7a, 0x115c, 0xa1e0, ..])
                || v6.to_ipv4_mapped().is_some_and(is_cgnat_v4)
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

fn has_valid_ascii_hostname_labels(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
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
    }
    true
}

/// Returns `true` when `host` is a syntactically valid mDNS `.local` hostname:
/// at least one non-empty ASCII alphanumeric/hyphen label before `.local`, no empty labels
/// (`..`), no leading/trailing dot or hyphen, and total length `<= 253`.
pub fn is_valid_mdns_local_host(host: &str) -> bool {
    if !has_valid_ascii_hostname_labels(host) {
        return false;
    }
    let mut labels = host.rsplit('.');
    let Some(tld) = labels.next() else {
        return false;
    };
    tld.eq_ignore_ascii_case("local") && labels.next().is_some()
}

/// Returns `true` when `host` is a syntactically valid Tailscale MagicDNS `*.ts.net` hostname:
/// ASCII alphanumeric/hyphen labels (`1..=63` bytes each, total `<= 253`), no leading/trailing
/// dot or hyphen, and at least 3 labels ending with `.ts.net` (e.g. `home.tailnet.ts.net`,
/// `box.ts.net`; rejects bare `ts.net` and `foo.ts.net.evil.com`).
pub fn is_valid_tailscale_magicdns_host(host: &str) -> bool {
    if !has_valid_ascii_hostname_labels(host) {
        return false;
    }
    let mut labels = host.rsplit('.');
    let (Some(tld), Some(sld), Some(_sub)) = (labels.next(), labels.next(), labels.next()) else {
        return false;
    };
    sld.eq_ignore_ascii_case("ts") && tld.eq_ignore_ascii_case("net")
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
                    || is_valid_tailscale_magicdns_host(unbracketed)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalHttpTarget {
    Literal(IpAddr),
    LoopbackHostname(String),
    MdnsHostname(String),
    TailscaleHostname(String),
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
                "IPv6 HTTP host '[{inner}]' rejected; only [::1], private LAN ULA (fc00::/7), or IPv4-mapped LAN/Tailscale IP is permitted"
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
                LocalHttpTarget::LoopbackHostname("localhost".to_owned()),
                port,
            )
        } else if policy.allows_private_lan() {
            if let Ok(v4) = h.parse::<Ipv4Addr>() {
                ensure!(
                    is_private_lan_ip(IpAddr::V4(v4)),
                    "HTTP host '{h}' rejected; only loopback, RFC1918 private LAN, or Tailscale CGNAT (100.64.0.0/10) IPs are permitted"
                );
                (
                    v4.to_string(),
                    LocalHttpTarget::Literal(IpAddr::V4(v4)),
                    port,
                )
            } else if is_valid_mdns_local_host(h) {
                let lower = h.to_ascii_lowercase();
                (lower.clone(), LocalHttpTarget::MdnsHostname(lower), port)
            } else if is_valid_tailscale_magicdns_host(h) {
                let lower = h.to_ascii_lowercase();
                (
                    lower.clone(),
                    LocalHttpTarget::TailscaleHostname(lower),
                    port,
                )
            } else {
                bail!(
                    "HTTP host '{h}' rejected; only loopback, private LAN / Tailscale IP (RFC1918, 100.64.0.0/10, ULA), .local mDNS, or *.ts.net MagicDNS hostname is permitted"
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

fn parse_local_http_with_resolver<F>(
    url: &str,
    policy: LocalHttpPolicy,
    resolve: F,
) -> Result<ParsedLoopback>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>>,
{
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
        LocalHttpTarget::LoopbackHostname(resolve_host) => {
            for addr in resolve(resolve_host.as_str(), parts.port)? {
                ensure!(
                    addr.ip().is_loopback(),
                    "host '{}' resolved outside loopback policy ({})",
                    parts.display_host,
                    addr.ip()
                );
                if !addrs.contains(&addr) {
                    addrs.push(addr);
                }
            }
        }
        LocalHttpTarget::MdnsHostname(resolve_host) => {
            for addr in resolve(resolve_host.as_str(), parts.port)? {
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
        LocalHttpTarget::TailscaleHostname(resolve_host) => {
            ensure!(
                policy.allows_private_lan(),
                "Tailscale host '{}' requires private LAN HTTP policy",
                parts.display_host
            );
            for addr in resolve(resolve_host.as_str(), parts.port)? {
                ensure!(
                    is_tailscale_ip(addr.ip()),
                    "Tailscale host '{}' resolved outside permitted Tailscale IP range ({})",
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

/// Parses and validates an `http://` URL under `policy`, resolving hostnames and verifying
/// that EVERY resolved `SocketAddr::ip()` satisfies the target's IP boundary (`localhost` ->
/// `is_loopback()`, `.local` -> [`is_local_or_private_lan_ip`], `*.ts.net` -> [`is_tailscale_ip`]).
pub fn parse_local_http_with_policy(url: &str, policy: LocalHttpPolicy) -> Result<ParsedLoopback> {
    parse_local_http_with_resolver(url, policy, |host, port| {
        Ok((host, port)
            .to_socket_addrs()
            .with_context(|| format!("resolve local HTTP host '{host}'"))?
            .collect())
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
                "provider URL must use https:// or local/private LAN http:// (loopback, RFC1918/Tailscale/ULA IP, .local, or *.ts.net)"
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
    fn private_lan_ip_enforces_rfc1918_cgnat_and_ula_only() {
        for allowed in [
            "10.0.0.0",
            "10.0.0.5",
            "10.255.255.255",
            "100.64.0.0",
            "100.64.0.1",
            "100.100.100.100",
            "100.127.255.254",
            "100.127.255.255",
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
            "fd7a:115c:a1e0::1",
            "fdff:ffff::1",
            "::ffff:10.0.0.5",
            "::ffff:100.64.0.0",
            "::ffff:100.64.0.1",
            "::ffff:100.127.255.254",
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
            "100.63.255.255",
            "100.128.0.0",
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
            "::ffff:100.63.255.255",
            "::ffff:100.128.0.0",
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
    fn tailscale_ip_magicdns_and_dns_rebinding_guards() {
        for ts_ip_str in [
            "100.64.0.0",
            "100.64.0.1",
            "100.100.100.100",
            "100.127.255.254",
            "100.127.255.255",
            "fd7a:115c:a1e0::1",
            "fd7a:115c:a1e0:ab12:4843:cd96:626b:430b",
            "::ffff:100.64.0.0",
            "::ffff:100.64.0.1",
            "::ffff:100.127.255.254",
        ] {
            let ip: IpAddr = ts_ip_str.parse().unwrap();
            assert!(is_tailscale_ip(ip), "expected Tailscale IP: {ts_ip_str}");
            assert!(
                is_private_lan_ip(ip),
                "every Tailscale IP must satisfy is_private_lan_ip: {ts_ip_str}"
            );
            assert!(
                !is_local_or_private_lan_ip(ip, LocalHttpPolicy::LoopbackOnly),
                "Tailscale IP must be rejected under LoopbackOnly: {ts_ip_str}"
            );
        }

        for non_ts_ip_str in [
            "100.63.255.255",
            "100.128.0.0",
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.100",
            "127.0.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "8.8.8.8",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fd7a:115c:a1df:ffff::1",
            "fd7a:115c:a1e1::1",
            "fe80::1",
            "::ffff:100.63.255.255",
            "::ffff:100.128.0.0",
            "::ffff:192.168.1.100",
            "::ffff:169.254.169.254",
            "::ffff:8.8.8.8",
        ] {
            let ip: IpAddr = non_ts_ip_str.parse().unwrap();
            assert!(
                !is_tailscale_ip(ip),
                "expected non-Tailscale IP to be rejected by is_tailscale_ip: {non_ts_ip_str}"
            );
        }

        let max_label = "a".repeat(63);
        let valid_63 = format!("{max_label}.tailnet.ts.net");
        for ok in [
            "home.tailnet.ts.net",
            "box.ts.net",
            "gpu-1.tail-1234.ts.net",
            "HOME.TAILNET.TS.NET",
            "a.b.c.ts.net",
            valid_63.as_str(),
        ] {
            assert!(
                is_valid_tailscale_magicdns_host(ok),
                "expected valid Tailscale MagicDNS host: {ok}"
            );
            assert!(
                !is_allowed_local_http_host(ok, LocalHttpPolicy::LoopbackOnly),
                "MagicDNS host must fail LoopbackOnly: {ok}"
            );
            assert!(
                is_allowed_local_http_host(ok, LocalHttpPolicy::LoopbackAndPrivateLan),
                "MagicDNS host must pass LoopbackAndPrivateLan: {ok}"
            );
        }

        let over_63 = format!("{}.ts.net", "a".repeat(64));
        let over_253 = format!(
            "{}.{}.{}.{}.ts.net",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(60)
        );
        assert!(over_253.len() > 253);
        for bad in [
            "",
            "ts.net",
            ".ts.net",
            "box.ts.net.",
            "box..ts.net",
            "-box.ts.net",
            "box-.ts.net",
            "box.-tail.ts.net",
            "evil.ts.net.com",
            "foo.ts.net.evil.com",
            "fakets.net",
            "a.fakets.net",
            "bad_name.ts.net",
            "ollama.local",
            over_63.as_str(),
            over_253.as_str(),
        ] {
            assert!(
                !is_valid_tailscale_magicdns_host(bad),
                "expected invalid Tailscale MagicDNS host: {bad}"
            );
        }

        // Endpoint normalization for Tailscale IP & MagicDNS requires LoopbackAndPrivateLan for http://,
        // while https://*.ts.net remains allowed under LoopbackOnly.
        assert_eq!(
            normalize_provider_endpoint(
                "https://home.tailnet.ts.net/v1",
                ProviderApiFormat::OpenAiChat
            )
            .unwrap(),
            "https://home.tailnet.ts.net/v1/chat/completions"
        );
        for ts_http in [
            "http://100.64.0.1:11434",
            "http://[fd7a:115c:a1e0::1]:11434",
            "http://[::ffff:100.64.0.1]:11434",
            "http://home.tailnet.ts.net:11434",
        ] {
            assert!(normalize_provider_endpoint(ts_http, ProviderApiFormat::OpenAiChat).is_err());
            assert!(normalize_models_endpoint(ts_http).is_err());
            assert!(
                normalize_provider_endpoint_with_policy(
                    ts_http,
                    ProviderApiFormat::OpenAiChat,
                    LocalHttpPolicy::LoopbackAndPrivateLan
                )
                .is_ok(),
                "expected provider normalize ok under LoopbackAndPrivateLan: {ts_http}"
            );
            assert!(
                normalize_models_endpoint_with_policy(
                    ts_http,
                    LocalHttpPolicy::LoopbackAndPrivateLan
                )
                .is_ok(),
                "expected models normalize ok under LoopbackAndPrivateLan: {ts_http}"
            );
        }

        // Deterministic DNS resolution & DNS-rebinding guards in parse_local_http_with_resolver:
        // 1) *.ts.net accepts ONLY when EVERY resolved IP satisfies is_tailscale_ip.
        let parsed_ts = parse_local_http_with_resolver(
            "http://Home.Tailnet.TS.NET:11434/v1",
            LocalHttpPolicy::LoopbackAndPrivateLan,
            |host, port| {
                assert_eq!(host, "home.tailnet.ts.net");
                assert_eq!(port, 11434);
                Ok(vec![
                    "100.64.0.1:11434".parse().unwrap(),
                    "[fd7a:115c:a1e0::1]:11434".parse().unwrap(),
                ])
            },
        )
        .unwrap();
        assert_eq!(parsed_ts.display_host(), "home.tailnet.ts.net");
        assert_eq!(parsed_ts.host_header, "home.tailnet.ts.net:11434");
        assert_eq!(parsed_ts.addrs.len(), 2);

        for rebound_addrs in [
            vec!["8.8.8.8:11434".parse().unwrap()],
            vec!["169.254.169.254:11434".parse().unwrap()],
            vec![
                "100.64.0.1:11434".parse().unwrap(),
                "8.8.8.8:11434".parse().unwrap(),
            ],
            vec![
                "100.64.0.1:11434".parse().unwrap(),
                "169.254.169.254:11434".parse().unwrap(),
            ],
            vec!["192.168.1.1:11434".parse().unwrap()],
            vec!["127.0.0.1:11434".parse().unwrap()],
            vec!["[fd12:3456::1]:11434".parse().unwrap()],
            vec!["100.63.255.255:11434".parse().unwrap()],
            vec!["100.128.0.0:11434".parse().unwrap()],
        ] {
            let err = parse_local_http_with_resolver(
                "http://home.tailnet.ts.net:11434/v1",
                LocalHttpPolicy::LoopbackAndPrivateLan,
                |_, _| Ok(rebound_addrs.clone()),
            )
            .expect_err("DNS rebinding outside Tailscale IPs must be rejected");
            assert!(
                err.to_string().contains("Tailscale"),
                "unexpected error for {rebound_addrs:?}: {err}"
            );
        }

        // 2) localhost STILL strictly enforces is_loopback() even under LoopbackAndPrivateLan.
        assert!(
            parse_local_http_with_resolver(
                "http://localhost:11434/v1",
                LocalHttpPolicy::LoopbackAndPrivateLan,
                |_, _| Ok(vec![
                    "127.0.0.1:11434".parse().unwrap(),
                    "[::1]:11434".parse().unwrap(),
                ]),
            )
            .is_ok()
        );
        for non_loopback in [
            "192.168.1.10:11434".parse().unwrap(),
            "100.64.0.1:11434".parse().unwrap(),
            "8.8.8.8:11434".parse().unwrap(),
        ] {
            assert!(
                parse_local_http_with_resolver(
                    "http://localhost:11434/v1",
                    LocalHttpPolicy::LoopbackAndPrivateLan,
                    |_, _| Ok(vec![non_loopback]),
                )
                .is_err(),
                "localhost must reject non-loopback IP {non_loopback} even under LoopbackAndPrivateLan"
            );
        }

        // 3) *.local mDNS enforces is_local_or_private_lan_ip(ip, policy) on every resolved IP.
        assert!(
            parse_local_http_with_resolver(
                "http://ollama.local:11434/v1",
                LocalHttpPolicy::LoopbackAndPrivateLan,
                |_, _| Ok(vec!["192.168.1.10:11434".parse().unwrap()]),
            )
            .is_ok()
        );
        assert!(
            parse_local_http_with_resolver(
                "http://ollama.local:11434/v1",
                LocalHttpPolicy::LoopbackAndPrivateLan,
                |_, _| Ok(vec![
                    "192.168.1.10:11434".parse().unwrap(),
                    "169.254.169.254:11434".parse().unwrap(),
                ]),
            )
            .is_err()
        );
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
