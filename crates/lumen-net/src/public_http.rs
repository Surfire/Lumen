//! Lightweight pure-Rust `rustls` public HTTPS/HTTP client with system environment
//! proxy support (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`), manual
//! hop-by-hop redirect validation, DNS-rebinding SSRF protection, streaming byte
//! caps, and [`HttpTransport`] integration for headless CLI LLM & search APIs.

use crate::sse::sanitize_error_body;
use crate::transport::{HttpMethod, HttpStreamOutcome, HttpStreamRequest, HttpTransport};
use anyhow::{Context, Result, bail, ensure};
use rustls_pki_types::ServerName;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// Default maximum redirect hops followed by [`PublicFetchOptions`] (`5`).
pub const DEFAULT_PUBLIC_MAX_REDIRECTS: usize = 5;
/// Default maximum response body bytes buffered/streamed by [`PublicFetchOptions`] (`2 MiB`).
pub const DEFAULT_PUBLIC_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Default total request timeout in seconds for [`PublicFetchOptions`] (`20s`).
pub const DEFAULT_PUBLIC_TIMEOUT_SECS: u64 = 20;
/// Maximum accepted public URL byte length (`8 KiB`).
pub const MAX_PUBLIC_URL_BYTES: usize = 8 * 1024;

const CONNECT_STEP_TIMEOUT: Duration = Duration::from_secs(10);
const READ_POLL_SLICE: Duration = Duration::from_millis(100);
const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;
const MAX_PROXY_CONNECT_HEADER_BYTES: usize = 16 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 4 * 1024;
const MAX_TRAILER_BYTES: usize = 16 * 1024;
const MAX_ERROR_CAPTURE_BYTES: usize = 16 * 1024;
const MAX_INTERIM_RESPONSES: usize = 4;
const DEFAULT_USER_AGENT: &str = "Lumen/0.15";

fn is_public_unicast_v4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    // 0.0.0.0/8 ("This network" / unspecified)
    if octets[0] == 0 {
        return false;
    }
    // 127.0.0.0/8 (Loopback)
    if v4.is_loopback() {
        return false;
    }
    // 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 (RFC 1918 Private)
    if v4.is_private() {
        return false;
    }
    // 100.64.0.0/10 (RFC 6598 Shared CGNAT / Tailscale)
    if octets[0] == 100 && (64..=127).contains(&octets[1]) {
        return false;
    }
    // 169.254.0.0/16 (RFC 3927 Link-Local / Cloud IMDS)
    if v4.is_link_local() {
        return false;
    }
    // 192.0.0.0/24 (RFC 6890 IETF Protocol Assignments)
    if octets[0] == 192 && octets[1] == 0 && octets[2] == 0 {
        return false;
    }
    // 192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24 (RFC 5737 Documentation)
    if v4.is_documentation() {
        return false;
    }
    // 192.88.99.0/24 (RFC 7526 Deprecated 6to4 Relay Anycast)
    if octets[0] == 192 && octets[1] == 88 && octets[2] == 99 {
        return false;
    }
    // 198.18.0.0/15 (RFC 2544 Benchmarking / Clash Fake-IP)
    if octets[0] == 198 && matches!(octets[1], 18 | 19) {
        return false;
    }
    // 224.0.0.0/4 (Multicast) and 240.0.0.0/4 (Reserved Class E + 255.255.255.255 Broadcast)
    if v4.is_multicast() || octets[0] >= 240 || v4.is_broadcast() {
        return false;
    }
    true
}

fn ipv4_from_segments(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
}

/// Returns `true` ONLY when `ip` is a globally routable public unicast IP address.
///
/// Strictly rejects:
/// - Loopback (`127.0.0.0/8`, `::1`)
/// - Private RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`)
/// - Shared CGNAT RFC 6598 (`100.64.0.0/10`)
/// - IPv6 Unique Local (`fc00::/7`, including Tailscale `fd7a:115c:a1e0::/48`)
/// - Link-local & cloud IMDS (`169.254.0.0/16`, `fe80::/10`, deprecated site-local `fec0::/10`)
/// - Unspecified (`0.0.0.0/8`, `::`) and IETF reserved `0000::/8`
/// - Multicast (`224.0.0.0/4`, `ff00::/8`), Class E (`240.0.0.0/4`), and broadcast (`255.255.255.255`)
/// - Documentation, protocol-assignment, discard, NAT64-local, and benchmarking ranges
///   (`192.0.0.0/24`, `192.0.2.0/24`, `192.88.99.0/24`, `198.18.0.0/15`, `198.51.100.0/24`,
///   `203.0.113.0/24`, `100::/64`, `2001::/23`, `2001:2::/48`, `2001:db8::/32`, `3fff::/20`)
/// - IPv4-mapped (`::ffff:0:0/96`), NAT64 well-known (`64:ff9b::/96`), and 6to4 (`2002::/16`)
///   addresses embedding any non-public IPv4 address.
pub fn is_public_unicast_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_unicast_v4(v4),
        IpAddr::V6(v6) => {
            if v6.is_unspecified() || v6.is_loopback() || v6.is_multicast() {
                return false;
            }
            // IPv4-mapped IPv6 (`::ffff:a.b.c.d`)
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_unicast_v4(v4);
            }
            let seg = v6.segments();
            // Only IANA Global Unicast (`2000::/3`) is globally routable on the public IPv6
            // Internet; this rejects `0000::/8`, `64:ff9b::/96` & `64:ff9b:1::/48` (NAT64),
            // `100::/64` (Discard), `5f00::/16` (SRv6), `fc00::/7` (ULA/Tailscale),
            // `fe80::/10` (Link-Local), `fec0::/10` (Site-Local), and `ff00::/8` (Multicast).
            if (seg[0] & 0xe000) != 0x2000 {
                return false;
            }
            // IETF Protocol Assignments, Teredo, ORCHID/ORCHIDv2, Benchmarking (`2001:0000::/23`)
            if seg[0] == 0x2001 && (seg[1] & 0xfe00) == 0x0000 {
                return false;
            }
            // Documentation `2001:db8::/32` (RFC 3849) and `3fff::/20` (RFC 9637)
            if (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || (seg[0] == 0x3fff && (seg[1] & 0xf000) == 0x0000)
            {
                return false;
            }
            // 6to4 `2002::/16` embeds an IPv4 address in seg[1..=2]
            if seg[0] == 0x2002 {
                return is_public_unicast_v4(ipv4_from_segments(seg[1], seg[2]));
            }
            true
        }
    }
}

/// Request options governing redirects, body size caps, timeouts, and SSRF policy
/// for [`PublicHttpClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicFetchOptions {
    pub max_redirects: usize,
    pub max_bytes: usize,
    pub timeout_secs: u64,
    pub https_only: bool,
    /// Must remain `false` for untrusted web fetches (`web_fetch`) and [`HttpTransport`].
    pub allow_private_endpoints: bool,
}

impl Default for PublicFetchOptions {
    fn default() -> Self {
        Self {
            max_redirects: DEFAULT_PUBLIC_MAX_REDIRECTS,
            max_bytes: DEFAULT_PUBLIC_MAX_BYTES,
            timeout_secs: DEFAULT_PUBLIC_TIMEOUT_SECS,
            https_only: false,
            allow_private_endpoints: false,
        }
    }
}

/// Buffered HTTP response returned by [`PublicHttpClient::get`] and [`PublicHttpClient::fetch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicHttpResponse {
    pub status: u16,
    pub final_url: String,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub truncated: bool,
    pub redirect_count: usize,
}

/// Metadata returned when a streaming request via [`PublicHttpClient::send_stream`] completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicStreamOutcome {
    pub status: u16,
    pub final_url: String,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub error_body: Option<String>,
    pub truncated: bool,
    pub redirect_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Http,
    Https,
}

impl Scheme {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    const fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostKind {
    Literal(IpAddr),
    Domain(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedPublicUrl {
    scheme: Scheme,
    /// Unbracketed normalized host (`1.1.1.1`, `::1`, or lowercase `example.com`).
    host_unbracketed: String,
    host_kind: HostKind,
    port: u16,
    /// Non-empty request path + optional `?query` (always starts with `'/'`, never contains `#fragment`).
    path_and_query: String,
}

impl ParsedPublicUrl {
    fn authority_host(&self) -> String {
        match self.host_kind {
            HostKind::Literal(IpAddr::V6(v6)) => format!("[{v6}]"),
            _ => self.host_unbracketed.clone(),
        }
    }

    fn host_header(&self) -> String {
        let host = self.authority_host();
        if self.port == self.scheme.default_port() {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    fn canonical_url(&self) -> String {
        format!(
            "{}://{}{}",
            self.scheme.as_str(),
            self.host_header(),
            self.path_and_query
        )
    }

    fn origin_tuple(&self) -> (Scheme, &str, u16) {
        (self.scheme, self.host_unbracketed.as_str(), self.port)
    }

    fn path_without_query(&self) -> &str {
        self.path_and_query
            .split_once('?')
            .map_or(self.path_and_query.as_str(), |(p, _)| p)
    }
}

fn parse_port_opt(tail: &str, default_port: u16) -> Result<u16> {
    if tail.is_empty() {
        return Ok(default_port);
    }
    let port_str = tail.strip_prefix(':').context("invalid URL port syntax")?;
    ensure!(
        !port_str.is_empty() && port_str.bytes().all(|b| b.is_ascii_digit()),
        "invalid URL port '{port_str}'"
    );
    let port: u16 = port_str.parse().context("URL port overflow")?;
    ensure!(port != 0, "URL port must not be zero");
    Ok(port)
}

fn validate_domain_syntax(host: &str) -> Result<()> {
    ensure!(
        !host.is_empty() && host.len() <= 253,
        "invalid hostname length"
    );
    ensure!(
        !host.starts_with('.') && !host.ends_with('.'),
        "hostname must not start or end with '.'"
    );
    for label in host.split('.') {
        ensure!(
            !label.is_empty() && label.len() <= 63,
            "invalid hostname label in '{host}'"
        );
        let bytes = label.as_bytes();
        ensure!(
            bytes[0] != b'-' && bytes[bytes.len() - 1] != b'-',
            "hostname label in '{host}' must not start or end with '-'"
        );
        ensure!(
            bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_'),
            "hostname '{host}' contains invalid characters"
        );
    }
    // Block non-canonical numeric/octal/hex IPv4 representations (e.g. `2130706433`,
    // `0177.0.0.1`, `127.1`, `0x7f000001`, `0x7f.0.0.1`) that failed `Ipv4Addr::from_str`
    // so neither OS resolvers nor upstream HTTP proxies can reinterpret them as internal IPs.
    let last_label = host.rsplit('.').next().unwrap_or(host);
    if last_label.bytes().all(|b| b.is_ascii_digit())
        || last_label
            .strip_prefix("0x")
            .or_else(|| last_label.strip_prefix("0X"))
            .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        bail!("non-canonical numeric IP host '{host}' rejected");
    }
    Ok(())
}

fn is_forbidden_private_hostname(host_lower: &str) -> bool {
    // Reject single-label intranet/local names (e.g. `localhost`, `metadata`, `redis`)
    // and special-use local suffixes (`.localhost`, `.local`, `.internal`, `.home.arpa`).
    if !host_lower.contains('.') {
        return true;
    }
    for suffix in [".localhost", ".local", ".internal", ".home.arpa"] {
        if host_lower.ends_with(suffix) {
            return true;
        }
    }
    false
}

fn parse_and_validate_url(url: &str, options: &PublicFetchOptions) -> Result<ParsedPublicUrl> {
    let trimmed = url.trim();
    ensure!(!trimmed.is_empty(), "URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_PUBLIC_URL_BYTES,
        "URL exceeds {MAX_PUBLIC_URL_BYTES} byte limit"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace()),
        "URL contains disallowed control or whitespace characters"
    );

    // Strip client-only `#fragment` before parsing authority/path/query.
    let without_fragment = trimmed
        .split_once('#')
        .map_or(trimmed, |(before, _)| before);

    let (scheme_raw, rest) = without_fragment
        .split_once("://")
        .context("URL must include http:// or https:// scheme")?;
    let scheme = if scheme_raw.eq_ignore_ascii_case("https") {
        Scheme::Https
    } else if scheme_raw.eq_ignore_ascii_case("http") {
        Scheme::Http
    } else {
        bail!("unsupported URL scheme '{scheme_raw}'; only http:// and https:// are allowed");
    };
    if options.https_only && scheme != Scheme::Https {
        bail!("HTTPS is required; refusing plaintext http:// URL");
    }

    let (authority, path_and_query) = match (rest.find('/'), rest.find('?')) {
        (Some(s), Some(q)) if q < s => (&rest[..q], format!("/{}", &rest[q..])),
        (Some(s), _) => (&rest[..s], rest[s..].to_owned()),
        (None, Some(q)) => (&rest[..q], format!("/{}", &rest[q..])),
        (None, None) => (rest, "/".to_owned()),
    };

    ensure!(!authority.is_empty(), "URL authority must not be empty");
    ensure!(
        !authority.contains('@'),
        "URL userinfo ('@') is forbidden for SSRF safety"
    );
    ensure!(
        !authority.contains('\\'),
        "URL authority contains disallowed backslash"
    );

    let (host_unbracketed, host_kind, port) = if let Some(after) = authority.strip_prefix('[') {
        let close = after.find(']').context("unclosed IPv6 bracket in URL")?;
        let inner = &after[..close];
        ensure!(
            !inner.contains('%'),
            "IPv6 zone identifiers are forbidden in URLs"
        );
        let v6: Ipv6Addr = inner.parse().context("invalid IPv6 literal in URL")?;
        let ip = IpAddr::V6(v6);
        if !options.allow_private_endpoints && !is_public_unicast_ip(ip) {
            bail!("SSRF guard rejected non-public IPv6 target '[{v6}]'");
        }
        let port = parse_port_opt(&after[close + 1..], scheme.default_port())?;
        (v6.to_string(), HostKind::Literal(ip), port)
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in URL authority"
        );
        let (raw_host, port_tail) = match authority.find(':') {
            Some(idx) => (&authority[..idx], &authority[idx..]),
            None => (authority, ""),
        };
        let clean_host = raw_host.strip_suffix('.').unwrap_or(raw_host);
        ensure!(!clean_host.is_empty(), "URL host must not be empty");
        let port = parse_port_opt(port_tail, scheme.default_port())?;

        if let Ok(v4) = clean_host.parse::<Ipv4Addr>() {
            let ip = IpAddr::V4(v4);
            if !options.allow_private_endpoints && !is_public_unicast_ip(ip) {
                bail!("SSRF guard rejected non-public IPv4 target '{v4}'");
            }
            (v4.to_string(), HostKind::Literal(ip), port)
        } else {
            validate_domain_syntax(clean_host)?;
            let lower = clean_host.to_ascii_lowercase();
            if !options.allow_private_endpoints && is_forbidden_private_hostname(&lower) {
                bail!("SSRF guard rejected local/internal hostname '{lower}'");
            }
            (lower.clone(), HostKind::Domain(lower), port)
        }
    };

    Ok(ParsedPublicUrl {
        scheme,
        host_unbracketed,
        host_kind,
        port,
        path_and_query,
    })
}

fn normalize_dot_segments(path: &str) -> String {
    let trailing_slash = path.ends_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        return "/".to_owned();
    }
    let mut out = String::with_capacity(path.len() + 1);
    for seg in stack {
        out.push('/');
        out.push_str(seg);
    }
    if trailing_slash {
        out.push('/');
    }
    out
}

fn resolve_redirect_location(current: &ParsedPublicUrl, location: &str) -> Result<String> {
    let loc = location.trim();
    ensure!(!loc.is_empty(), "redirect Location header is empty");
    ensure!(
        !loc.bytes().any(|b| b.is_ascii_control()),
        "redirect Location header contains control characters"
    );

    if loc.contains("://") {
        return Ok(loc.to_owned());
    }
    if loc.starts_with("//") {
        return Ok(format!("{}:{loc}", current.scheme.as_str()));
    }
    let origin = format!("{}://{}", current.scheme.as_str(), current.host_header());
    if loc.starts_with('/') {
        return Ok(format!("{origin}{loc}"));
    }
    if loc.starts_with('?') {
        return Ok(format!("{origin}{}{loc}", current.path_without_query()));
    }

    let base_path = current.path_without_query();
    let base_dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    let (rel_path, query_tail) = match loc.find('?') {
        Some(q) => (&loc[..q], &loc[q..]),
        None => (loc, ""),
    };
    let combined = normalize_dot_segments(&format!("{base_dir}{rel_path}"));
    Ok(format!("{origin}{combined}{query_tail}"))
}

// ---------------------------------------------------------------------------
// Proxy URL & NO_PROXY Configuration
// ---------------------------------------------------------------------------

/// Parsed HTTP/HTTPS outbound proxy endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyEndpoint {
    tls: bool,
    pub host: String,
    pub port: u16,
    basic_auth_header: Option<String>,
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Parses an outbound proxy URL (`http://`, `https://`, or bare `host:port`).
///
/// Returns `Ok(None)` for empty inputs or `socks*://` URLs (`socks://`, `socks4://`,
/// `socks4a://`, `socks5://`, `socks5h://`) so callers fall back cleanly instead of failing.
pub fn parse_proxy_url(raw: &str) -> Result<Option<ProxyEndpoint>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace()),
        "proxy URL contains disallowed control or whitespace characters"
    );

    let (scheme, rest) = if let Some((s, r)) = trimmed.split_once("://") {
        (s.to_ascii_lowercase(), r)
    } else {
        ("http".to_owned(), trimmed)
    };

    match scheme.as_str() {
        "socks" | "socks4" | "socks4a" | "socks5" | "socks5h" => return Ok(None),
        "http" | "https" => {}
        other => bail!("unsupported proxy scheme '{other}'; expected http:// or https://"),
    }
    let tls = scheme == "https";
    let default_port = if tls { 443 } else { 80 };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    ensure!(!authority.is_empty(), "proxy URL authority is empty");

    let (basic_auth_header, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, hp)) => {
            ensure!(!userinfo.is_empty(), "empty userinfo in proxy URL");
            (
                Some(format!("Basic {}", encode_base64(userinfo.as_bytes()))),
                hp,
            )
        }
        None => (None, authority),
    };

    let (host, port) = if let Some(after) = host_port.strip_prefix('[') {
        let close = after
            .find(']')
            .context("unclosed IPv6 bracket in proxy URL")?;
        let inner = &after[..close];
        let v6: Ipv6Addr = inner.parse().context("invalid IPv6 literal in proxy URL")?;
        let port = parse_port_opt(&after[close + 1..], default_port)?;
        (v6.to_string(), port)
    } else {
        let (h, tail) = match host_port.find(':') {
            Some(idx) => (&host_port[..idx], &host_port[idx..]),
            None => (host_port, ""),
        };
        ensure!(!h.is_empty(), "empty host in proxy URL");
        let port = parse_port_opt(tail, default_port)?;
        (h.to_ascii_lowercase(), port)
    };

    Ok(Some(ProxyEndpoint {
        tls,
        host,
        port,
        basic_auth_header,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NoProxyRule {
    Wildcard,
    CidrV4 {
        net: u32,
        mask: u32,
        port: Option<u16>,
    },
    CidrV6 {
        net: u128,
        mask: u128,
        port: Option<u16>,
    },
    Ip {
        ip: IpAddr,
        port: Option<u16>,
    },
    Domain {
        suffix: String,
        port: Option<u16>,
    },
}

fn split_no_proxy_token(token: &str) -> Option<(&str, Option<u16>)> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(after) = t.strip_prefix('[') {
        let close = after.find(']')?;
        let inner = &after[..close];
        let rest = &after[close + 1..];
        let port = if rest.is_empty() {
            None
        } else {
            let p: u16 = rest.strip_prefix(':')?.parse().ok()?;
            if p == 0 {
                return None;
            }
            Some(p)
        };
        return Some((inner, port));
    }
    // Plain unbracketed IPv6 literal (multiple colons) has no `:port`.
    if t.matches(':').count() > 1 {
        return Some((t, None));
    }
    if let Some((host, port_str)) = t.rsplit_once(':')
        && !host.is_empty()
        && !port_str.is_empty()
        && port_str.bytes().all(|b| b.is_ascii_digit())
    {
        let p: u16 = port_str.parse().ok()?;
        if p == 0 {
            return None;
        }
        return Some((host, Some(p)));
    }
    Some((t, None))
}

fn parse_no_proxy_rules(raw: &str) -> Vec<NoProxyRule> {
    let mut rules = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "*" {
            rules.push(NoProxyRule::Wildcard);
            continue;
        }
        let Some((host_or_cidr, port)) = split_no_proxy_token(trimmed) else {
            continue;
        };
        if let Some((ip_str, prefix_str)) = host_or_cidr.split_once('/') {
            if let (Ok(ip), Ok(prefix)) = (ip_str.parse::<IpAddr>(), prefix_str.parse::<u32>()) {
                match ip {
                    IpAddr::V4(v4) if prefix <= 32 => {
                        let mask = if prefix == 0 {
                            0
                        } else {
                            u32::MAX << (32 - prefix)
                        };
                        rules.push(NoProxyRule::CidrV4 {
                            net: u32::from(v4) & mask,
                            mask,
                            port,
                        });
                        continue;
                    }
                    IpAddr::V6(v6) if prefix <= 128 => {
                        let mask = if prefix == 0 {
                            0
                        } else {
                            u128::MAX << (128 - prefix)
                        };
                        rules.push(NoProxyRule::CidrV6 {
                            net: u128::from(v6) & mask,
                            mask,
                            port,
                        });
                        continue;
                    }
                    _ => {}
                }
            }
            continue;
        }
        if let Ok(ip) = host_or_cidr.parse::<IpAddr>() {
            rules.push(NoProxyRule::Ip { ip, port });
            continue;
        }
        let suffix = host_or_cidr
            .trim_start_matches('.')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if !suffix.is_empty() {
            rules.push(NoProxyRule::Domain { suffix, port });
        }
    }
    rules
}

/// Returns `true` when `host` (unbracketed or bracketed) and `port` match a comma-separated
/// `NO_PROXY` / `no_proxy` specification.
pub fn should_bypass_proxy(host: &str, port: u16, no_proxy: &str) -> bool {
    let rules = parse_no_proxy_rules(no_proxy);
    matches_no_proxy_rules(host, port, &rules)
}

fn matches_no_proxy_rules(host: &str, port: u16, rules: &[NoProxyRule]) -> bool {
    if rules.is_empty() {
        return false;
    }
    let clean_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
        .trim_end_matches('.');
    let parsed_ip = clean_host.parse::<IpAddr>().ok();
    let lower_host = clean_host.to_ascii_lowercase();

    for rule in rules {
        match rule {
            NoProxyRule::Wildcard => return true,
            NoProxyRule::CidrV4 {
                net,
                mask,
                port: rule_port,
            } => {
                if rule_port.is_some_and(|p| p != port) {
                    continue;
                }
                if let Some(IpAddr::V4(v4)) = parsed_ip
                    && (u32::from(v4) & *mask) == *net
                {
                    return true;
                }
            }
            NoProxyRule::CidrV6 {
                net,
                mask,
                port: rule_port,
            } => {
                if rule_port.is_some_and(|p| p != port) {
                    continue;
                }
                if let Some(IpAddr::V6(v6)) = parsed_ip
                    && (u128::from(v6) & *mask) == *net
                {
                    return true;
                }
            }
            NoProxyRule::Ip {
                ip,
                port: rule_port,
            } => {
                if rule_port.is_some_and(|p| p != port) {
                    continue;
                }
                if parsed_ip == Some(*ip) {
                    return true;
                }
            }
            NoProxyRule::Domain {
                suffix,
                port: rule_port,
            } => {
                if rule_port.is_some_and(|p| p != port) {
                    continue;
                }
                if parsed_ip.is_some() {
                    continue;
                }
                if lower_host == *suffix
                    || (lower_host.len() > suffix.len()
                        && lower_host.as_bytes()[lower_host.len() - suffix.len() - 1] == b'.'
                        && lower_host[lower_host.len() - suffix.len()..] == *suffix)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Outbound HTTP/HTTPS proxy configuration resolved from environment variables or explicit rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyConfig {
    pub http_proxy: Option<ProxyEndpoint>,
    pub https_proxy: Option<ProxyEndpoint>,
    no_proxy_rules: Vec<NoProxyRule>,
}

impl ProxyConfig {
    /// Resolves `HTTPS_PROXY`/`https_proxy`, `HTTP_PROXY`/`http_proxy`, `ALL_PROXY`/`all_proxy`,
    /// and `NO_PROXY`/`no_proxy` from the current process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Resolves proxy configuration using a custom environment-variable lookup closure
    /// (deterministic & thread-safe for tests without mutating process globals).
    pub fn from_lookup<F>(mut get_var: F) -> Self
    where
        F: FnMut(&str) -> Option<String>,
    {
        let mut pick_proxy = |keys: &[&str]| -> Option<ProxyEndpoint> {
            for key in keys {
                if let Some(val) = get_var(key) {
                    let trimmed = val.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(Some(ep)) = parse_proxy_url(trimmed) {
                        return Some(ep);
                    }
                }
            }
            None
        };

        let https_proxy = pick_proxy(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]);
        let http_proxy = pick_proxy(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]);
        let no_proxy_raw = get_var("NO_PROXY")
            .filter(|v| !v.trim().is_empty())
            .or_else(|| get_var("no_proxy"))
            .unwrap_or_default();

        Self {
            http_proxy,
            https_proxy,
            no_proxy_rules: parse_no_proxy_rules(&no_proxy_raw),
        }
    }

    /// Builds a proxy configuration routing both `http://` and `https://` through `proxy_url`
    /// with an optional comma-separated `no_proxy` list.
    pub fn fixed(proxy_url: &str, no_proxy: Option<&str>) -> Result<Self> {
        let ep = parse_proxy_url(proxy_url)?
            .context("proxy URL is empty or uses unsupported socks:// scheme")?;
        Ok(Self {
            http_proxy: Some(ep.clone()),
            https_proxy: Some(ep),
            no_proxy_rules: no_proxy.map(parse_no_proxy_rules).unwrap_or_default(),
        })
    }

    fn select(&self, target: &ParsedPublicUrl) -> Option<&ProxyEndpoint> {
        if matches_no_proxy_rules(&target.host_unbracketed, target.port, &self.no_proxy_rules) {
            return None;
        }
        match target.scheme {
            Scheme::Http => self.http_proxy.as_ref(),
            Scheme::Https => self.https_proxy.as_ref(),
        }
    }
}

// ---------------------------------------------------------------------------
// Deadline-Bounded Plain + rustls TLS Transport Stream
// ---------------------------------------------------------------------------

struct TlsConn {
    conn: rustls::ClientConnection,
    tcp: TcpStream,
}

enum NetStream {
    Plain(TcpStream),
    Tls(Box<TlsConn>),
}

enum ReadPoll {
    Bytes(usize),
    Cancelled,
}

fn remaining_timeout(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "public HTTP request deadline elapsed",
        ))
    } else {
        Ok(left)
    }
}

fn write_tcp_all_deadline(
    stream: &mut TcpStream,
    mut data: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    while !data.is_empty() {
        let timeout = remaining_timeout(deadline)?;
        match stream.set_write_timeout(Some(timeout)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            res => res?,
        }
        match stream.write(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "socket write returned 0 bytes",
                ));
            }
            Ok(n) => data = &data[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn read_tcp_poll(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    cancel: &AtomicBool,
) -> io::Result<ReadPoll> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(ReadPoll::Cancelled);
        }
        let left = remaining_timeout(deadline)?;
        let slice = left.min(READ_POLL_SLICE);
        match stream.set_read_timeout(Some(slice)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            res => res?,
        }
        match stream.read(buf) {
            Ok(n) => return Ok(ReadPoll::Bytes(n)),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "public HTTP request deadline elapsed",
                    ));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn flush_tls_writes(
    conn: &mut rustls::ClientConnection,
    tcp: &mut TcpStream,
    deadline: Instant,
) -> io::Result<()> {
    while conn.wants_write() {
        let timeout = remaining_timeout(deadline)?;
        match tcp.set_write_timeout(Some(timeout)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            res => res?,
        }
        match conn.write_tls(tcp) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "TLS socket write returned 0 bytes",
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn read_tls_records_poll(
    conn: &mut rustls::ClientConnection,
    tcp: &mut TcpStream,
    deadline: Instant,
    cancel: &AtomicBool,
) -> io::Result<ReadPoll> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(ReadPoll::Cancelled);
        }
        let left = remaining_timeout(deadline)?;
        let slice = left.min(READ_POLL_SLICE);
        match tcp.set_read_timeout(Some(slice)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            res => res?,
        }
        match conn.read_tls(tcp) {
            Ok(n) => return Ok(ReadPoll::Bytes(n)),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "public HTTPS request deadline elapsed",
                    ));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn wrap_tls_stream(
    tls_config: &Arc<rustls::ClientConfig>,
    mut tcp: TcpStream,
    sni_host: &str,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Box<TlsConn>> {
    let server_name = ServerName::try_from(sni_host.to_owned())
        .map_err(|_| anyhow::anyhow!("invalid TLS server name '{sni_host}'"))?;
    let mut conn = rustls::ClientConnection::new(Arc::clone(tls_config), server_name)
        .context("failed initializing rustls ClientConnection")?;

    while conn.is_handshaking() {
        if cancel.load(Ordering::Acquire) {
            bail!("HTTPS request cancelled during TLS handshake");
        }
        flush_tls_writes(&mut conn, &mut tcp, deadline)
            .context("failed writing TLS handshake bytes")?;
        if conn.is_handshaking() && conn.wants_read() {
            match read_tls_records_poll(&mut conn, &mut tcp, deadline, cancel)
                .context("failed reading TLS handshake bytes")?
            {
                ReadPoll::Cancelled => bail!("HTTPS request cancelled during TLS handshake"),
                ReadPoll::Bytes(0) => {
                    bail!("unexpected EOF during TLS handshake with '{sni_host}'")
                }
                ReadPoll::Bytes(_) => {
                    conn.process_new_packets()
                        .with_context(|| format!("TLS handshake failed with '{sni_host}'"))?;
                }
            }
        }
    }
    flush_tls_writes(&mut conn, &mut tcp, deadline)
        .context("failed flushing final TLS handshake flight")?;
    Ok(Box::new(TlsConn { conn, tcp }))
}

impl NetStream {
    fn write_all_deadline(&mut self, data: &[u8], deadline: Instant) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => write_tcp_all_deadline(tcp, data, deadline),
            Self::Tls(tls) => {
                for piece in data.chunks(16 * 1024) {
                    tls.conn.writer().write_all(piece)?;
                    flush_tls_writes(&mut tls.conn, &mut tls.tcp, deadline)?;
                }
                flush_tls_writes(&mut tls.conn, &mut tls.tcp, deadline)
            }
        }
    }

    fn read_poll(
        &mut self,
        buf: &mut [u8],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> io::Result<ReadPoll> {
        match self {
            Self::Plain(tcp) => read_tcp_poll(tcp, buf, deadline, cancel),
            Self::Tls(tls) => loop {
                match tls.conn.reader().read(buf) {
                    Ok(n) => return Ok(ReadPoll::Bytes(n)),
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    Err(err) => return Err(err),
                }
                flush_tls_writes(&mut tls.conn, &mut tls.tcp, deadline)?;
                match read_tls_records_poll(&mut tls.conn, &mut tls.tcp, deadline, cancel)? {
                    ReadPoll::Cancelled => return Ok(ReadPoll::Cancelled),
                    ReadPoll::Bytes(0) => match tls.conn.reader().read(buf) {
                        Ok(n) => return Ok(ReadPoll::Bytes(n)),
                        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                            return Ok(ReadPoll::Bytes(0));
                        }
                        Err(err) => return Err(err),
                    },
                    ReadPoll::Bytes(_) => {
                        tls.conn
                            .process_new_packets()
                            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    }
                }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// PublicHttpClient Implementation
// ---------------------------------------------------------------------------

type CustomResolver = dyn Fn(&str, u16) -> Result<Vec<SocketAddr>> + Send + Sync;

/// Lightweight SSRF-hardened `rustls` HTTPS/HTTP client honoring standard environment proxies.
pub struct PublicHttpClient {
    tls_config: Arc<rustls::ClientConfig>,
    proxy_override: Option<ProxyConfig>,
    resolver_override: Option<Arc<CustomResolver>>,
}

impl PublicHttpClient {
    /// Creates a new [`PublicHttpClient`] backed by `rustls` (`ring`) and Mozilla WebPKI root CAs,
    /// reading proxy settings dynamically from standard environment variables (`HTTPS_PROXY`,
    /// `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`).
    pub fn new() -> Result<Self> {
        Ok(Self {
            tls_config: build_default_tls_config()?,
            proxy_override: None,
            resolver_override: None,
        })
    }

    /// Creates a [`PublicHttpClient`] pinned to an explicit [`ProxyConfig`].
    pub fn with_proxy_config(proxy: ProxyConfig) -> Result<Self> {
        Ok(Self {
            tls_config: build_default_tls_config()?,
            proxy_override: Some(proxy),
            resolver_override: None,
        })
    }

    #[cfg(test)]
    fn with_custom_tls_and_resolver<F>(
        tls_config: Arc<rustls::ClientConfig>,
        proxy: Option<ProxyConfig>,
        resolver: F,
    ) -> Self
    where
        F: Fn(&str, u16) -> Result<Vec<SocketAddr>> + Send + Sync + 'static,
    {
        Self {
            tls_config,
            proxy_override: proxy,
            resolver_override: Some(Arc::new(resolver)),
        }
    }

    /// Executes a buffered `GET` request enforcing [`PublicFetchOptions`].
    pub fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        options: &PublicFetchOptions,
        cancel: &AtomicBool,
    ) -> Result<PublicHttpResponse> {
        self.fetch(HttpMethod::Get, url, headers, &[], options, cancel)
    }

    /// Executes a buffered HTTP/HTTPS request enforcing [`PublicFetchOptions`].
    pub fn fetch(
        &self,
        method: HttpMethod,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        options: &PublicFetchOptions,
        cancel: &AtomicBool,
    ) -> Result<PublicHttpResponse> {
        let cap = options.max_bytes.min(64 * 1024);
        let mut collected = Vec::with_capacity(cap);
        let outcome =
            self.send_stream(method, url, headers, body, options, cancel, &mut |chunk| {
                collected.extend_from_slice(chunk);
                Ok(true)
            })?;
        if cancel.load(Ordering::Acquire) || outcome.status == 0 {
            bail!("HTTP request cancelled");
        }
        Ok(PublicHttpResponse {
            status: outcome.status,
            final_url: outcome.final_url,
            content_type: outcome.content_type,
            headers: outcome.headers,
            body: collected,
            truncated: outcome.truncated,
            redirect_count: outcome.redirect_count,
        })
    }

    /// Executes a streaming HTTP/HTTPS request with manual hop-by-hop redirect validation,
    /// DNS-rebinding SSRF enforcement, total deadline tracking, and streaming `max_bytes` cap.
    #[allow(clippy::too_many_arguments)]
    pub fn send_stream(
        &self,
        initial_method: HttpMethod,
        initial_url: &str,
        initial_headers: &[(String, String)],
        initial_body: &[u8],
        options: &PublicFetchOptions,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<PublicStreamOutcome> {
        let deadline = Instant::now() + Duration::from_secs(options.timeout_secs.max(1));
        let proxy_cfg = match &self.proxy_override {
            Some(cfg) => cfg.clone(),
            None => ProxyConfig::from_env(),
        };

        let mut current = parse_and_validate_url(initial_url, options)?;
        let mut method = initial_method;
        let mut headers = initial_headers.to_vec();
        let mut body: &[u8] = initial_body;
        let mut hops = 0usize;

        loop {
            if cancel.load(Ordering::Acquire) {
                return Ok(PublicStreamOutcome {
                    status: 0,
                    final_url: current.canonical_url(),
                    content_type: None,
                    headers: Vec::new(),
                    error_body: None,
                    truncated: false,
                    redirect_count: hops,
                });
            }

            let active_proxy = proxy_cfg.select(&current);
            let (mut stream, use_absolute_proxy_target, proxy_auth) = match active_proxy {
                Some(proxy) => self.connect_via_proxy(&current, proxy, deadline, cancel)?,
                None => (
                    self.connect_direct(&current, options, deadline, cancel)?,
                    false,
                    None,
                ),
            };

            let request_target = if use_absolute_proxy_target {
                current.canonical_url()
            } else {
                current.path_and_query.clone()
            };
            let wire = build_http11_wire_request(
                method,
                &request_target,
                &current.host_header(),
                &headers,
                proxy_auth.as_deref(),
                body,
            )?;
            stream
                .write_all_deadline(&wire, deadline)
                .context("failed sending HTTP request")?;

            let parsed_head = match read_response_headers(&mut stream, deadline, cancel)? {
                HeaderReadOutcome::Cancelled => {
                    return Ok(PublicStreamOutcome {
                        status: 0,
                        final_url: current.canonical_url(),
                        content_type: None,
                        headers: Vec::new(),
                        error_body: None,
                        truncated: false,
                        redirect_count: hops,
                    });
                }
                HeaderReadOutcome::Headers(h) => h,
            };

            if matches!(parsed_head.status, 301 | 302 | 303 | 307 | 308) {
                if hops >= options.max_redirects {
                    bail!(
                        "HTTP redirect limit ({}) exceeded at status {}",
                        options.max_redirects,
                        parsed_head.status
                    );
                }
                let location = parsed_head.location.as_deref().with_context(|| {
                    format!(
                        "HTTP {} redirect missing Location header",
                        parsed_head.status
                    )
                })?;
                let next_raw = resolve_redirect_location(&current, location)?;
                let next = parse_and_validate_url(&next_raw, options)?;

                // Strip sensitive headers across origin changes or HTTPS -> HTTP transitions.
                if next.origin_tuple() != current.origin_tuple() {
                    headers.retain(|(k, _)| {
                        !k.eq_ignore_ascii_case("authorization")
                            && !k.eq_ignore_ascii_case("proxy-authorization")
                            && !k.eq_ignore_ascii_case("cookie")
                    });
                }

                // Switch POST -> GET on 303 See Other and drop request body headers.
                if parsed_head.status == 303 && method == HttpMethod::Post {
                    method = HttpMethod::Get;
                    body = &[];
                    headers.retain(|(k, _)| {
                        !k.eq_ignore_ascii_case("content-length")
                            && !k.eq_ignore_ascii_case("content-type")
                    });
                }

                drop(stream);
                current = next;
                hops += 1;
                continue;
            }

            let is_success = (200..300).contains(&parsed_head.status);
            let mut error_raw = Vec::new();
            let mut sink = |chunk: &[u8]| -> Result<bool> {
                if !is_success && error_raw.len() < MAX_ERROR_CAPTURE_BYTES {
                    let take = (MAX_ERROR_CAPTURE_BYTES - error_raw.len()).min(chunk.len());
                    error_raw.extend_from_slice(&chunk[..take]);
                }
                on_chunk(chunk)
            };

            let truncated = stream_response_body(
                &mut stream,
                parsed_head.leftover,
                &parsed_head.framing,
                parsed_head.status,
                options.max_bytes,
                deadline,
                cancel,
                &mut sink,
            )?;

            let error_body = if is_success {
                None
            } else {
                Some(sanitize_error_body(&error_raw))
            };

            return Ok(PublicStreamOutcome {
                status: parsed_head.status,
                final_url: current.canonical_url(),
                content_type: parsed_head.content_type,
                headers: parsed_head.headers,
                error_body,
                truncated,
                redirect_count: hops,
            });
        }
    }

    fn resolve_target_addrs(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>> {
        if let Some(resolver) = &self.resolver_override {
            return resolver(host, port);
        }
        Ok((host, port)
            .to_socket_addrs()
            .with_context(|| format!("failed resolving host '{host}'"))?
            .collect())
    }

    fn connect_direct(
        &self,
        target: &ParsedPublicUrl,
        options: &PublicFetchOptions,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<NetStream> {
        let addrs = match &target.host_kind {
            HostKind::Literal(ip) => {
                if !options.allow_private_endpoints {
                    ensure!(
                        is_public_unicast_ip(*ip),
                        "SSRF guard rejected non-public IP target '{ip}'"
                    );
                }
                vec![SocketAddr::new(*ip, target.port)]
            }
            HostKind::Domain(domain) => {
                let resolved = self.resolve_target_addrs(domain, target.port)?;
                ensure!(
                    !resolved.is_empty(),
                    "DNS resolution returned no addresses for '{domain}'"
                );
                if !options.allow_private_endpoints {
                    for addr in &resolved {
                        ensure!(
                            is_public_unicast_ip(addr.ip()),
                            "SSRF DNS-rebinding guard rejected '{domain}' resolving to non-public IP {}",
                            addr.ip()
                        );
                    }
                }
                resolved
            }
        };

        let tcp = connect_validated_addrs(&addrs, deadline, cancel)?;
        match target.scheme {
            Scheme::Http => Ok(NetStream::Plain(tcp)),
            Scheme::Https => {
                let tls = wrap_tls_stream(
                    &self.tls_config,
                    tcp,
                    &target.host_unbracketed,
                    deadline,
                    cancel,
                )?;
                Ok(NetStream::Tls(tls))
            }
        }
    }

    fn connect_via_proxy(
        &self,
        target: &ParsedPublicUrl,
        proxy: &ProxyEndpoint,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(NetStream, bool, Option<String>)> {
        let proxy_addrs: Vec<SocketAddr> = if let Ok(ip) = proxy.host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, proxy.port)]
        } else {
            (proxy.host.as_str(), proxy.port)
                .to_socket_addrs()
                .with_context(|| format!("failed resolving proxy host '{}'", proxy.host))?
                .collect()
        };
        ensure!(
            !proxy_addrs.is_empty(),
            "proxy host '{}' resolved to no addresses",
            proxy.host
        );

        let tcp = connect_validated_addrs(&proxy_addrs, deadline, cancel)
            .with_context(|| format!("failed connecting to proxy {}:{}", proxy.host, proxy.port))?;

        match target.scheme {
            Scheme::Http => {
                let stream = if proxy.tls {
                    NetStream::Tls(wrap_tls_stream(
                        &self.tls_config,
                        tcp,
                        &proxy.host,
                        deadline,
                        cancel,
                    )?)
                } else {
                    NetStream::Plain(tcp)
                };
                Ok((stream, true, proxy.basic_auth_header.clone()))
            }
            Scheme::Https => {
                if proxy.tls {
                    bail!(
                        "HTTPS-over-HTTPS proxy tunneling is not supported; use an http:// CONNECT proxy URL"
                    );
                }
                let mut tunnel_tcp = tcp;
                let authority = format!("{}:{}", target.authority_host(), target.port);
                let mut connect_req = Vec::with_capacity(256);
                write!(
                    connect_req,
                    "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n"
                )?;
                if let Some(auth) = &proxy.basic_auth_header {
                    write!(connect_req, "Proxy-Authorization: {auth}\r\n")?;
                }
                connect_req.extend_from_slice(b"\r\n");
                write_tcp_all_deadline(&mut tunnel_tcp, &connect_req, deadline)
                    .context("failed sending CONNECT request to HTTP proxy")?;

                read_proxy_connect_response(&mut tunnel_tcp, &authority, deadline, cancel)?;
                let tls = wrap_tls_stream(
                    &self.tls_config,
                    tunnel_tcp,
                    &target.host_unbracketed,
                    deadline,
                    cancel,
                )?;
                Ok((NetStream::Tls(tls), false, None))
            }
        }
    }
}

impl HttpTransport for PublicHttpClient {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let options = PublicFetchOptions {
            max_redirects: 0,
            max_bytes: if req.max_response_bytes > 0 {
                req.max_response_bytes
            } else {
                crate::transport::DEFAULT_MAX_RESPONSE_BYTES
            },
            timeout_secs: req.timeout_secs.max(1),
            https_only: true,
            allow_private_endpoints: false,
        };
        let outcome = self.send_stream(
            req.method,
            &req.url,
            &req.headers,
            &req.body,
            &options,
            cancel,
            on_chunk,
        )?;
        if outcome.truncated {
            bail!(
                "HTTPS response exceeded {} byte body cap",
                options.max_bytes
            );
        }
        Ok(HttpStreamOutcome {
            status: outcome.status,
            content_type: outcome.content_type,
            error_body: outcome.error_body,
        })
    }
}

#[allow(deprecated)]
fn ring_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // Intentionally use `ring` instead of `aws-lc-rs` so macOS/Windows/Linux staticlib
    // builds require zero external CMake/NASM toolchains.
    Arc::new(rustls::crypto::ring::default_provider())
}

fn build_default_tls_config() -> Result<Arc<rustls::ClientConfig>> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = ring_crypto_provider();
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("failed configuring rustls TLS protocol versions")?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

fn connect_validated_addrs(
    addrs: &[SocketAddr],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<TcpStream> {
    let mut last_err = None;
    for addr in addrs {
        if cancel.load(Ordering::Acquire) {
            bail!("HTTP connection cancelled");
        }
        let left = remaining_timeout(deadline)?;
        let step_timeout = left.min(CONNECT_STEP_TIMEOUT);
        match TcpStream::connect_timeout(addr, step_timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("failed to connect to remote HTTP endpoint")))
}

fn read_proxy_connect_response(
    tcp: &mut TcpStream,
    authority: &str,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut raw = Vec::with_capacity(256);
    let mut scratch = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = find_header_end(&raw) {
            break pos;
        }
        ensure!(
            raw.len() < MAX_PROXY_CONNECT_HEADER_BYTES,
            "HTTP proxy CONNECT headers exceeded {MAX_PROXY_CONNECT_HEADER_BYTES} bytes"
        );
        match read_tcp_poll(tcp, &mut scratch, deadline, cancel)? {
            ReadPoll::Cancelled => bail!("HTTP proxy CONNECT cancelled"),
            ReadPoll::Bytes(0) => bail!("unexpected EOF from HTTP proxy during CONNECT"),
            ReadPoll::Bytes(n) => raw.extend_from_slice(&scratch[..n]),
        }
    };
    let head_str =
        std::str::from_utf8(&raw[..header_end]).context("proxy CONNECT response is not UTF-8")?;
    let status_line = head_str
        .split("\r\n")
        .next()
        .context("missing proxy CONNECT status line")?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    ensure!(
        version == "HTTP/1.1" || version == "HTTP/1.0",
        "unsupported proxy HTTP version '{version}'"
    );
    let status: u16 = parts
        .next()
        .context("missing proxy CONNECT status code")?
        .parse()
        .context("invalid proxy CONNECT status code")?;
    ensure!(
        (200..300).contains(&status),
        "HTTP proxy CONNECT to {authority} failed with HTTP {status}"
    );
    ensure!(
        raw.len() == header_end + 4,
        "HTTP proxy sent unexpected trailing bytes before TLS handshake"
    );
    Ok(())
}

fn build_http11_wire_request(
    method: HttpMethod,
    request_target: &str,
    host_header: &str,
    headers: &[(String, String)],
    proxy_auth: Option<&str>,
    body: &[u8],
) -> Result<Vec<u8>> {
    let mut wire = Vec::with_capacity(256 + body.len());
    write!(
        wire,
        "{} {} HTTP/1.1\r\nHost: {}\r\n",
        method.as_str(),
        request_target,
        host_header
    )?;

    let mut has_connection = false;
    let mut has_content_length = false;
    let mut has_user_agent = false;
    let mut has_accept_encoding = false;

    for (k, v) in headers {
        ensure!(
            !k.is_empty()
                && !k.bytes().any(|b| matches!(b, b'\r' | b'\n' | b':'))
                && !v.bytes().any(|b| matches!(b, b'\r' | b'\n')),
            "HTTP header contains disallowed characters"
        );
        if k.eq_ignore_ascii_case("host") {
            continue;
        }
        if k.eq_ignore_ascii_case("connection") {
            has_connection = true;
        } else if k.eq_ignore_ascii_case("content-length") {
            has_content_length = true;
        } else if k.eq_ignore_ascii_case("user-agent") {
            has_user_agent = true;
        } else if k.eq_ignore_ascii_case("accept-encoding") {
            has_accept_encoding = true;
        }
        write!(wire, "{k}: {v}\r\n")?;
    }

    if let Some(auth) = proxy_auth {
        write!(wire, "Proxy-Authorization: {auth}\r\n")?;
    }
    if !has_user_agent {
        write!(wire, "User-Agent: {DEFAULT_USER_AGENT}\r\n")?;
    }
    if !has_accept_encoding {
        wire.extend_from_slice(b"Accept-Encoding: identity\r\n");
    }
    if !has_connection {
        wire.extend_from_slice(b"Connection: close\r\n");
    }
    if !has_content_length && (method == HttpMethod::Post || !body.is_empty()) {
        write!(wire, "Content-Length: {}\r\n", body.len())?;
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(body);
    Ok(wire)
}

enum BodyFraming {
    Chunked,
    Fixed(usize),
    Eof,
}

struct ParsedResponseHead {
    status: u16,
    content_type: Option<String>,
    location: Option<String>,
    headers: Vec<(String, String)>,
    framing: BodyFraming,
    leftover: Vec<u8>,
}

enum HeaderReadOutcome {
    Cancelled,
    Headers(ParsedResponseHead),
}

fn read_response_headers(
    stream: &mut NetStream,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<HeaderReadOutcome> {
    let mut raw = Vec::new();
    let mut scratch = [0u8; 8192];

    for interim in 0..=MAX_INTERIM_RESPONSES {
        let header_end = loop {
            if let Some(pos) = find_header_end(&raw) {
                break pos;
            }
            ensure!(
                raw.len() < MAX_RESPONSE_HEADER_BYTES,
                "HTTP response headers exceeded {MAX_RESPONSE_HEADER_BYTES} byte limit"
            );
            match stream.read_poll(&mut scratch, deadline, cancel)? {
                ReadPoll::Cancelled => return Ok(HeaderReadOutcome::Cancelled),
                ReadPoll::Bytes(0) => bail!("unexpected EOF while reading HTTP response headers"),
                ReadPoll::Bytes(n) => raw.extend_from_slice(&scratch[..n]),
            }
        };

        let header_str = std::str::from_utf8(&raw[..header_end])
            .context("HTTP response headers are not valid UTF-8")?;
        let mut lines = header_str.split("\r\n");
        let status_line = lines.next().context("missing HTTP status line")?;
        let mut status_parts = status_line.split_whitespace();
        let version = status_parts.next().unwrap_or_default();
        ensure!(
            version == "HTTP/1.1" || version == "HTTP/1.0",
            "unsupported HTTP version '{version}'"
        );
        let status: u16 = status_parts
            .next()
            .context("missing HTTP status code")?
            .parse()
            .context("invalid HTTP status code")?;

        if (100..200).contains(&status) && status != 101 {
            ensure!(
                interim < MAX_INTERIM_RESPONSES,
                "server sent too many interim 1xx responses"
            );
            raw = raw.split_off(header_end + 4);
            continue;
        }

        let mut is_chunked = false;
        let mut content_length: Option<usize> = None;
        let mut content_type: Option<String> = None;
        let mut location: Option<String> = None;
        let mut headers = Vec::new();

        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if token.eq_ignore_ascii_case("chunked") {
                        is_chunked = true;
                    } else if !token.eq_ignore_ascii_case("identity") {
                        bail!("unsupported Transfer-Encoding '{token}'");
                    }
                }
            } else if name.eq_ignore_ascii_case("content-length") {
                ensure!(
                    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
                    "invalid Content-Length header '{value}'"
                );
                let parsed: usize = value.parse().context("Content-Length overflow")?;
                if let Some(prev) = content_length
                    && prev != parsed
                {
                    bail!("conflicting Content-Length headers");
                }
                content_length = Some(parsed);
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = Some(value.to_owned());
            } else if name.eq_ignore_ascii_case("location") && location.is_none() {
                location = Some(value.to_owned());
            }
            headers.push((name.to_owned(), value.to_owned()));
        }

        let rest = raw.split_off(header_end + 4);

        let framing = if is_chunked {
            BodyFraming::Chunked
        } else if let Some(len) = content_length {
            BodyFraming::Fixed(len)
        } else {
            BodyFraming::Eof
        };

        return Ok(HeaderReadOutcome::Headers(ParsedResponseHead {
            status,
            content_type,
            location,
            headers,
            framing,
            leftover: rest,
        }));
    }

    bail!("server sent too many interim 1xx responses")
}

#[allow(clippy::too_many_arguments)]
fn stream_response_body(
    stream: &mut NetStream,
    leftover: Vec<u8>,
    framing: &BodyFraming,
    status: u16,
    max_bytes: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    if matches!(status, 101 | 204 | 304) {
        return Ok(false);
    }
    match *framing {
        BodyFraming::Fixed(expected) => stream_fixed_capped(
            stream, leftover, expected, max_bytes, deadline, cancel, on_chunk,
        ),
        BodyFraming::Chunked => {
            stream_chunked_capped(stream, leftover, max_bytes, deadline, cancel, on_chunk)
        }
        BodyFraming::Eof => {
            stream_eof_capped(stream, leftover, max_bytes, deadline, cancel, on_chunk)
        }
    }
}

fn stream_fixed_capped(
    stream: &mut NetStream,
    buf: Vec<u8>,
    expected: usize,
    max_bytes: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    if expected == 0 {
        return Ok(false);
    }
    let target = expected.min(max_bytes);
    let mut delivered = 0usize;

    if !buf.is_empty() {
        let avail = buf.len().min(expected);
        let take = avail.min(target);
        if take > 0 {
            delivered += take;
            if !on_chunk(&buf[..take])? {
                return Ok(false);
            }
        }
        if delivered == target {
            return Ok(expected > max_bytes);
        }
    }

    let mut scratch = [0u8; 8192];
    while delivered < target {
        let want = (target - delivered).min(scratch.len());
        match stream.read_poll(&mut scratch[..want], deadline, cancel)? {
            ReadPoll::Cancelled => return Ok(false),
            ReadPoll::Bytes(0) => bail!("truncated HTTP response body"),
            ReadPoll::Bytes(n) => {
                delivered += n;
                if !on_chunk(&scratch[..n])? {
                    return Ok(false);
                }
            }
        }
    }

    Ok(expected > max_bytes)
}

fn stream_eof_capped(
    stream: &mut NetStream,
    buf: Vec<u8>,
    max_bytes: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    let mut delivered = 0usize;
    if !buf.is_empty() {
        if buf.len() > max_bytes {
            if max_bytes > 0 {
                let _ = on_chunk(&buf[..max_bytes])?;
            }
            return Ok(true);
        }
        delivered = buf.len();
        if !on_chunk(&buf)? {
            return Ok(false);
        }
    }

    let mut scratch = [0u8; 8192];
    loop {
        match stream.read_poll(&mut scratch, deadline, cancel)? {
            ReadPoll::Cancelled | ReadPoll::Bytes(0) => return Ok(false),
            ReadPoll::Bytes(n) => {
                let remaining_cap = max_bytes.saturating_sub(delivered);
                if n > remaining_cap {
                    if remaining_cap > 0 {
                        let _ = on_chunk(&scratch[..remaining_cap])?;
                    }
                    return Ok(true);
                }
                delivered += n;
                if !on_chunk(&scratch[..n])? {
                    return Ok(false);
                }
            }
        }
    }
}

fn stream_chunked_capped(
    stream: &mut NetStream,
    mut buf: Vec<u8>,
    max_bytes: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    let mut cursor = 0usize;
    let mut delivered = 0usize;
    let mut scratch = [0u8; 8192];

    loop {
        let line_end = loop {
            if let Some(rel) = find_crlf(&buf[cursor..]) {
                break cursor + rel;
            }
            ensure!(
                buf.len() - cursor <= MAX_CHUNK_LINE_BYTES,
                "malformed chunked response size line"
            );
            match stream.read_poll(&mut scratch, deadline, cancel)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("unexpected EOF while reading chunk size"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        };

        let line = std::str::from_utf8(&buf[cursor..line_end])
            .context("chunk size line is not valid UTF-8")?;
        let hex = line.split(';').next().unwrap_or("").trim();
        ensure!(
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid chunked transfer size '{hex}'"
        );
        let chunk_size = usize::from_str_radix(hex, 16).context("chunk size overflow")?;
        cursor = line_end + 2;

        if chunk_size == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let trailer_end = loop {
                    if let Some(rel) = find_crlf(&buf[cursor..]) {
                        break Some(cursor + rel);
                    }
                    ensure!(
                        trailer_bytes + (buf.len() - cursor) <= MAX_TRAILER_BYTES,
                        "chunked response trailers exceeded limit"
                    );
                    match stream.read_poll(&mut scratch, deadline, cancel)? {
                        ReadPoll::Cancelled => return Ok(false),
                        ReadPoll::Bytes(0) => break None,
                        ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
                    }
                };
                match trailer_end {
                    None => bail!("truncated chunked response trailer"),
                    Some(end) if end == cursor => return Ok(false),
                    Some(end) => {
                        trailer_bytes += (end - cursor) + 2;
                        ensure!(
                            trailer_bytes <= MAX_TRAILER_BYTES,
                            "chunked response trailers exceeded limit"
                        );
                        cursor = end + 2;
                    }
                }
            }
        }

        // If we already reached `max_bytes` and a non-zero chunk follows, truncate immediately.
        if delivered >= max_bytes {
            return Ok(true);
        }

        let mut remaining = chunk_size;
        while remaining > 0 {
            if cursor < buf.len() {
                let avail = (buf.len() - cursor).min(remaining);
                let slice = &buf[cursor..cursor + avail];
                cursor += avail;
                remaining -= avail;

                let cap_left = max_bytes - delivered;
                if avail > cap_left {
                    if cap_left > 0 {
                        let _ = on_chunk(&slice[..cap_left])?;
                    }
                    return Ok(true);
                }
                delivered += avail;
                if !on_chunk(slice)? {
                    return Ok(false);
                }
                if cursor >= 65_536 || cursor == buf.len() {
                    buf.drain(..cursor);
                    cursor = 0;
                }
                continue;
            }
            match stream.read_poll(&mut scratch, deadline, cancel)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("truncated chunked response body"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        }

        while buf.len() - cursor < 2 {
            match stream.read_poll(&mut scratch, deadline, cancel)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("unexpected EOF waiting for chunk CRLF"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        }
        ensure!(
            &buf[cursor..cursor + 2] == b"\r\n",
            "missing CRLF after chunk payload"
        );
        cursor += 2;
        if cursor >= 65_536 || cursor == buf.len() {
            buf.drain(..cursor);
            cursor = 0;
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn is_public_unicast_ip_exhaustive_ssrf_boundary_matrix() {
        let rejected = [
            // Loopback
            "127.0.0.1",
            "127.255.255.254",
            "::1",
            "::ffff:127.0.0.1",
            // RFC 1918 Private
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.1",
            "192.168.255.255",
            "::ffff:10.0.0.1",
            "::ffff:172.16.0.1",
            "::ffff:192.168.1.1",
            // RFC 6598 CGNAT / Tailscale
            "100.64.0.0",
            "100.64.0.1",
            "100.127.255.255",
            "::ffff:100.64.0.1",
            // Link-local & Cloud IMDS
            "169.254.0.1",
            "169.254.169.254",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "::ffff:169.254.169.254",
            // Unspecified & 0/8
            "0.0.0.0",
            "0.1.2.3",
            "::",
            "::ffff:0.0.0.0",
            // IPv6 ULA & Tailscale ULA
            "fc00::1",
            "fd00::1",
            "fd7a:115c:a1e0::1",
            // Multicast, Class E, Broadcast
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "ff02::1",
            // Documentation, Benchmarking, Protocol Assignments, NAT64/6to4 internal
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "198.18.0.1",
            "198.19.255.254",
            "198.51.100.1",
            "203.0.113.1",
            "100::1",
            "2001::1",
            "2001:2::1",
            "2001:db8::1",
            "3fff::1",
            "64:ff9b::169.254.169.254",
            "64:ff9b::8.8.8.8",
            "64:ff9b:1::1",
            "2002:7f00:0001::1",
        ];
        for raw in rejected {
            let ip: IpAddr = raw.parse().unwrap_or_else(|e| panic!("parse {raw}: {e}"));
            assert!(
                !is_public_unicast_ip(ip),
                "expected non-public IP to be REJECTED: {raw}"
            );
        }

        let accepted = [
            "1.1.1.1",
            "8.8.8.8",
            "9.9.9.9",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.167.255.255",
            "192.169.0.1",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "::ffff:1.1.1.1",
            "::ffff:8.8.8.8",
        ];
        for raw in accepted {
            let ip: IpAddr = raw.parse().unwrap_or_else(|e| panic!("parse {raw}: {e}"));
            assert!(
                is_public_unicast_ip(ip),
                "expected public unicast IP to be ACCEPTED: {raw}"
            );
        }
    }

    #[test]
    fn url_validation_blocks_schemes_userinfo_local_domains_and_numeric_ip_tricks() {
        let opts = PublicFetchOptions::default();
        for bad in [
            "ftp://example.com/file",
            "file:///etc/passwd",
            "gopher://127.0.0.1:70/_",
            "javascript:alert(1)",
            "https://user:pass@example.com/",
            "https://localhost/api",
            "http://sub.localhost:8080/",
            "http://printer.local/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://router.home.arpa/",
            "http://intranet/secret",
            "http://127.0.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]:8080/",
            "http://[::ffff:169.254.169.254]/",
            "http://[fe80::1%en0]/",
            "http://2130706433/",
            "http://0177.0.0.1/",
            "http://127.1/",
            "http://0x7f000001/",
            "http://0x7f.0.0.1/",
            "https://example.com/bad\r\nInjected: 1",
        ] {
            assert!(
                parse_and_validate_url(bad, &opts).is_err(),
                "expected URL to be rejected by SSRF guard: {bad}"
            );
        }

        let https_only = PublicFetchOptions {
            https_only: true,
            ..PublicFetchOptions::default()
        };
        assert!(parse_and_validate_url("http://example.com/page", &https_only).is_err());
        let ok =
            parse_and_validate_url("https://Example.COM/search?q=lumen#top", &https_only).unwrap();
        assert_eq!(ok.canonical_url(), "https://example.com/search?q=lumen");
    }

    #[test]
    fn proxy_url_parsing_env_precedence_socks_fallback_and_no_proxy_matching() {
        // 1. socks*:// is ignored cleanly (`Ok(None)`), allowing fallback to direct or HTTP proxy.
        for socks in [
            "socks://127.0.0.1:1080",
            "socks5://127.0.0.1:7891",
            "socks5h://localhost:9050",
            "socks4a://127.0.0.1:1080",
        ] {
            assert_eq!(parse_proxy_url(socks).unwrap(), None);
        }

        let p = parse_proxy_url("http://alice:secret@127.0.0.1:7890/")
            .unwrap()
            .unwrap();
        assert_eq!(p.host, "127.0.0.1");
        assert_eq!(p.port, 7890);
        assert_eq!(
            p.basic_auth_header.as_deref(),
            Some("Basic YWxpY2U6c2VjcmV0")
        );

        let bare = parse_proxy_url("proxy.corp.example:3128").unwrap().unwrap();
        assert_eq!(bare.host, "proxy.corp.example");
        assert_eq!(bare.port, 3128);
        assert!(!bare.tls);

        // 2. Env lookup: HTTPS_PROXY=socks5://... falls back cleanly to ALL_PROXY=http://...
        let cfg = ProxyConfig::from_lookup(|k| match k {
            "HTTPS_PROXY" => Some("socks5://127.0.0.1:1080".to_owned()),
            "ALL_PROXY" => Some("http://127.0.0.1:7890".to_owned()),
            "NO_PROXY" => Some(
                "localhost,127.0.0.1,.internal.example,api.direct.io:8443,10.0.0.0/8".to_owned(),
            ),
            _ => None,
        });
        let opts = PublicFetchOptions::default();
        let routed = parse_and_validate_url("https://api.openai.com/v1/models", &opts).unwrap();
        assert_eq!(cfg.select(&routed).unwrap().port, 7890);

        let bypassed_sub =
            parse_and_validate_url("https://svc.internal.example/v1", &opts).unwrap();
        assert!(cfg.select(&bypassed_sub).is_none());
        let bypassed_root = parse_and_validate_url("https://internal.example/v1", &opts).unwrap();
        assert!(cfg.select(&bypassed_root).is_none());
        let not_bypassed_partial =
            parse_and_validate_url("https://evilinternal.example/v1", &opts).unwrap();
        assert!(cfg.select(&not_bypassed_partial).is_some());

        let bypassed_port = parse_and_validate_url("https://api.direct.io:8443/v1", &opts).unwrap();
        assert!(cfg.select(&bypassed_port).is_none());
        let diff_port = parse_and_validate_url("https://api.direct.io/v1", &opts).unwrap();
        assert!(cfg.select(&diff_port).is_some());

        assert!(should_bypass_proxy("10.12.34.56", 80, "10.0.0.0/8"));
        assert!(!should_bypass_proxy("11.0.0.1", 80, "10.0.0.0/8"));
        assert!(should_bypass_proxy("anything.example.com", 443, "*"));
    }

    #[test]
    fn redirect_ssrf_guard_rejects_302_to_loopback_and_cloud_imds() {
        // Spin up a local mock origin server returning 302 redirects to internal/IMDS targets,
        // and use a custom resolver mapping `public.example` -> mock loopback socket ONLY while
        // `allow_private_endpoints` remains `false` (Wait: direct mode checks resolved IP too!).
        // Test BOTH:
        // (A) Direct mode DNS-rebinding: `evil.example` resolving to `127.0.0.1` or `169.254.169.254` -> rejected!
        let client_rebind = PublicHttpClient::with_custom_tls_and_resolver(
            build_default_tls_config().unwrap(),
            Some(ProxyConfig::default()),
            |host, port| match host {
                "rebind-loopback.example" => Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))]),
                "rebind-imds.example" => Ok(vec![SocketAddr::from(([169, 254, 169, 254], port))]),
                _ => Ok(vec![]),
            },
        );
        let cancel = AtomicBool::new(false);
        let opts = PublicFetchOptions::default(); // allow_private_endpoints = false!
        for url in [
            "http://rebind-loopback.example/ index.html".replace(' ', ""),
            "http://rebind-imds.example/latest/meta-data".to_owned(),
        ] {
            let err = client_rebind
                .get(&url, &[], &opts, &cancel)
                .expect_err("DNS rebinding to non-public IP must fail");
            assert!(
                err.to_string().contains("SSRF"),
                "expected SSRF rejection for {url}, got: {err}"
            );
        }

        // (B) Live 302 Redirect SSRF via local mock HTTP proxy: hop 0 (`http://public.example/start`)
        // returns `302 Found` -> `Location: http://127.0.0.1:9999/admin` and `http://169.254.169.254/latest/meta-data/`.
        // Verify hop 1 is blocked BEFORE any second socket connection is attempted!
        for evil_location in [
            "http://127.0.0.1:9999/admin",
            "http://169.254.169.254/latest/meta-data/iam/security-credentials/",
            "http://localhost:8080/internal",
            "http://[::ffff:169.254.169.254]/latest",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let proxy_port = listener.local_addr().unwrap().port();
            let loc = evil_location.to_owned();
            let srv = thread::spawn(move || {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 23\r\nConnection: close\r\n\r\n<html>redirecting</html>"
                );
                sock.write_all(resp.as_bytes()).unwrap();
            });

            let proxy =
                ProxyConfig::fixed(&format!("http://127.0.0.1:{proxy_port}"), None).unwrap();
            let client = PublicHttpClient::with_proxy_config(proxy).unwrap();
            let err = client
                .get("http://public.example/start", &[], &opts, &cancel)
                .expect_err("302 redirect to internal/IMDS IP must be rejected");
            assert!(
                err.to_string().contains("SSRF"),
                "expected SSRF error for {evil_location}, got: {err}"
            );
            srv.join().unwrap();
        }
    }

    #[test]
    fn redirects_follow_303_post_to_get_and_streaming_enforces_max_bytes_truncation() {
        // 1. 303 redirect switches POST -> GET and drops body; hop 1 streams oversized payload
        //    capped cleanly at `max_bytes = 64` with `truncated = true` (and does NOT prepend 303 body!).
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            // Hop 0: receives POST, responds 303 -> /final
            {
                let (mut s0, _) = listener.accept().unwrap();
                let mut b = [0u8; 2048];
                let n = s0.read(&mut b).unwrap();
                let req0 = String::from_utf8_lossy(&b[..n]);
                assert!(req0.starts_with("POST /submit HTTP/1.1\r\n"), "got: {req0}");
                s0.write_all(
                    b"HTTP/1.1 303 See Other\r\nLocation: /final?ok=1\r\nContent-Length: 11\r\nConnection: close\r\n\r\nIGNORE_THIS",
                )
                .unwrap();
            }
            // Hop 1: receives GET /final?ok=1, responds with 200 bytes chunked
            {
                let (mut s1, _) = listener.accept().unwrap();
                let mut b = [0u8; 2048];
                let n = s1.read(&mut b).unwrap();
                let req1 = String::from_utf8_lossy(&b[..n]);
                assert!(
                    req1.starts_with("GET /final?ok=1 HTTP/1.1\r\n"),
                    "expected GET after 303, got: {req1}"
                );
                let chunk1 = "A".repeat(40);
                let chunk2 = "B".repeat(60);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                    chunk1.len(),
                    chunk1,
                    chunk2.len(),
                    chunk2
                );
                let _ = s1.write_all(resp.as_bytes());
            }
        });

        let client = PublicHttpClient::with_proxy_config(ProxyConfig::default()).unwrap();
        let cancel = AtomicBool::new(false);
        let opts = PublicFetchOptions {
            max_redirects: 3,
            max_bytes: 64,
            timeout_secs: 5,
            https_only: false,
            allow_private_endpoints: true, // local test listener
        };
        let resp = client
            .fetch(
                HttpMethod::Post,
                &format!("http://127.0.0.1:{port}/submit"),
                &[("Content-Type".into(), "application/json".into())],
                b"{\"hello\":1}",
                &opts,
                &cancel,
            )
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.redirect_count, 1);
        assert_eq!(
            resp.final_url,
            format!("http://127.0.0.1:{port}/final?ok=1")
        );
        assert!(resp.truncated);
        assert_eq!(resp.body.len(), 64);
        assert_eq!(
            &resp.body[..40],
            b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        );
        assert_eq!(&resp.body[40..64], b"BBBBBBBBBBBBBBBBBBBBBBBB");
        srv.join().unwrap();

        // 2. Exact `max_bytes` fit sets `truncated = false`.
        let listener_exact = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_exact = listener_exact.local_addr().unwrap().port();
        let srv_exact = thread::spawn(move || {
            let (mut s, _) = listener_exact.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b);
            s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789",
            )
            .unwrap();
        });
        let opts_exact = PublicFetchOptions {
            max_bytes: 10,
            allow_private_endpoints: true,
            ..PublicFetchOptions::default()
        };
        let resp_exact = client
            .get(
                &format!("http://127.0.0.1:{port_exact}/exact"),
                &[],
                &opts_exact,
                &cancel,
            )
            .unwrap();
        assert!(!resp_exact.truncated);
        assert_eq!(resp_exact.body, b"0123456789");
        srv_exact.join().unwrap();
    }

    #[test]
    fn http_proxy_connect_validates_target_ssrf_before_issuing_connect() {
        // Even when an HTTP proxy is configured on 127.0.0.1, attempting to fetch a private/IMDS
        // target (`https://169.254.169.254/` or `https://localhost/`) MUST fail BEFORE connecting
        // to the proxy or issuing `CONNECT`!
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let proxy = ProxyConfig::fixed(&format!("http://127.0.0.1:{proxy_port}"), None).unwrap();
        let client = PublicHttpClient::with_proxy_config(proxy).unwrap();
        let cancel = AtomicBool::new(false);
        let opts = PublicFetchOptions::default();

        for target in [
            "https://169.254.169.254/latest/meta-data",
            "https://127.0.0.1:8443/v1/models",
            "https://localhost:8443/v1/models",
            "https://vault.internal/v1/secret",
        ] {
            let err = client
                .get(target, &[], &opts, &cancel)
                .expect_err("SSRF target through proxy must be blocked");
            assert!(err.to_string().contains("SSRF"), "unexpected err: {err}");
        }
        // Confirm zero connections reached the proxy listener!
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
            "proxy must NEVER receive a connection when target fails SSRF validation"
        );
    }

    const TEST_CA_DER: &[u8] = &[
        0x30, 0x82, 0x01, 0x55, 0x30, 0x81, 0xfc, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x09, 0x00,
        0xd1, 0x36, 0x26, 0xc6, 0x44, 0x43, 0x44, 0x9c, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48,
        0xce, 0x3d, 0x04, 0x03, 0x02, 0x30, 0x1d, 0x31, 0x1b, 0x30, 0x19, 0x06, 0x03, 0x55, 0x04,
        0x03, 0x0c, 0x12, 0x4c, 0x75, 0x6d, 0x65, 0x6e, 0x20, 0x54, 0x65, 0x73, 0x74, 0x20, 0x52,
        0x6f, 0x6f, 0x74, 0x20, 0x43, 0x41, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x36, 0x31, 0x32, 0x32,
        0x36, 0x31, 0x33, 0x33, 0x30, 0x34, 0x38, 0x5a, 0x18, 0x0f, 0x32, 0x30, 0x35, 0x31, 0x30,
        0x38, 0x31, 0x37, 0x31, 0x33, 0x33, 0x30, 0x34, 0x38, 0x5a, 0x30, 0x1d, 0x31, 0x1b, 0x30,
        0x19, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x12, 0x4c, 0x75, 0x6d, 0x65, 0x6e, 0x20, 0x54,
        0x65, 0x73, 0x74, 0x20, 0x52, 0x6f, 0x6f, 0x74, 0x20, 0x43, 0x41, 0x30, 0x59, 0x30, 0x13,
        0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
        0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0x9c, 0x3f, 0x2e, 0x7b, 0x84, 0x3b, 0xaf,
        0x44, 0xb2, 0x5a, 0xc1, 0x98, 0x0e, 0xa7, 0x42, 0x19, 0x6d, 0x12, 0x4d, 0x3c, 0x03, 0x78,
        0x77, 0x59, 0xc6, 0xee, 0x56, 0x0d, 0xbb, 0xe5, 0x76, 0x05, 0xef, 0xd4, 0xcd, 0xea, 0x1b,
        0x03, 0x12, 0x7c, 0x96, 0xea, 0x87, 0xf1, 0x46, 0x7e, 0x23, 0x69, 0x94, 0xbd, 0x3a, 0x66,
        0xeb, 0xa2, 0xcf, 0x93, 0xd6, 0xda, 0xf0, 0xcc, 0x8d, 0x73, 0x13, 0xa4, 0xa3, 0x23, 0x30,
        0x21, 0x30, 0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x05, 0x30, 0x03,
        0x01, 0x01, 0xff, 0x30, 0x0e, 0x06, 0x03, 0x55, 0x1d, 0x0f, 0x01, 0x01, 0xff, 0x04, 0x04,
        0x03, 0x02, 0x01, 0x06, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03,
        0x02, 0x03, 0x48, 0x00, 0x30, 0x45, 0x02, 0x21, 0x00, 0xee, 0xbb, 0xa3, 0x8e, 0x57, 0x9b,
        0x6c, 0x54, 0xc7, 0xc8, 0x87, 0x44, 0x86, 0x12, 0x1f, 0x2e, 0x71, 0x46, 0x1f, 0xb4, 0xb0,
        0xdd, 0x17, 0xdc, 0x4a, 0x94, 0xb3, 0x55, 0x2c, 0xf9, 0x95, 0x4d, 0x02, 0x20, 0x45, 0xfa,
        0xf8, 0xde, 0xf6, 0x0f, 0x5f, 0x85, 0xa0, 0x62, 0x3c, 0x66, 0xaa, 0x2f, 0xaf, 0x24, 0xb3,
        0x43, 0x42, 0x3e, 0x89, 0xb1, 0xc4, 0xa4, 0x65, 0x6c, 0xdb, 0x28, 0x6f, 0xd2, 0x62, 0x08,
    ];
    const TEST_LEAF_CERT_DER: &[u8] = &[
        0x30, 0x82, 0x01, 0x7c, 0x30, 0x82, 0x01, 0x23, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x09,
        0x00, 0xae, 0x86, 0xd9, 0x1e, 0xfe, 0x6f, 0xf7, 0x82, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86,
        0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x30, 0x1d, 0x31, 0x1b, 0x30, 0x19, 0x06, 0x03, 0x55,
        0x04, 0x03, 0x0c, 0x12, 0x4c, 0x75, 0x6d, 0x65, 0x6e, 0x20, 0x54, 0x65, 0x73, 0x74, 0x20,
        0x52, 0x6f, 0x6f, 0x74, 0x20, 0x43, 0x41, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x36, 0x31, 0x32,
        0x32, 0x36, 0x31, 0x33, 0x33, 0x30, 0x34, 0x38, 0x5a, 0x18, 0x0f, 0x32, 0x30, 0x35, 0x31,
        0x30, 0x38, 0x31, 0x37, 0x31, 0x33, 0x33, 0x30, 0x34, 0x38, 0x5a, 0x30, 0x1b, 0x31, 0x19,
        0x30, 0x17, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x10, 0x61, 0x70, 0x69, 0x2e, 0x65, 0x78,
        0x61, 0x6d, 0x70, 0x6c, 0x65, 0x2e, 0x74, 0x65, 0x73, 0x74, 0x30, 0x59, 0x30, 0x13, 0x06,
        0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d,
        0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0x0c, 0xe4, 0x09, 0x73, 0x0c, 0xae, 0x0a, 0x4a,
        0x25, 0x6a, 0x87, 0x91, 0x9c, 0xeb, 0xcb, 0x1d, 0x21, 0x44, 0xe2, 0x42, 0xeb, 0x48, 0xf7,
        0x72, 0x34, 0x48, 0x02, 0xef, 0x09, 0x53, 0xaf, 0x11, 0x40, 0xf9, 0xec, 0x7b, 0x8c, 0x1d,
        0x24, 0x80, 0xb8, 0x44, 0x81, 0x6c, 0x79, 0x85, 0xd2, 0x1f, 0x3c, 0x05, 0xf6, 0x6f, 0xf9,
        0xab, 0x9a, 0xb1, 0xec, 0xf6, 0x2b, 0x65, 0x81, 0x17, 0x77, 0x29, 0xa3, 0x4c, 0x30, 0x4a,
        0x30, 0x09, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x04, 0x02, 0x30, 0x00, 0x30, 0x1b, 0x06, 0x03,
        0x55, 0x1d, 0x11, 0x04, 0x14, 0x30, 0x12, 0x82, 0x10, 0x61, 0x70, 0x69, 0x2e, 0x65, 0x78,
        0x61, 0x6d, 0x70, 0x6c, 0x65, 0x2e, 0x74, 0x65, 0x73, 0x74, 0x30, 0x0b, 0x06, 0x03, 0x55,
        0x1d, 0x0f, 0x04, 0x04, 0x03, 0x02, 0x07, 0x80, 0x30, 0x13, 0x06, 0x03, 0x55, 0x1d, 0x25,
        0x04, 0x0c, 0x30, 0x0a, 0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01, 0x30,
        0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x47, 0x00, 0x30,
        0x44, 0x02, 0x20, 0x17, 0x76, 0xdf, 0x7f, 0x9b, 0x85, 0x3d, 0x53, 0x11, 0x3a, 0x8c, 0x28,
        0xf0, 0x1b, 0x8c, 0xfc, 0xee, 0x13, 0xf3, 0x85, 0xa9, 0x9f, 0xe1, 0x2f, 0xe4, 0x33, 0x64,
        0x86, 0x32, 0xa4, 0x5e, 0xaf, 0x02, 0x20, 0x55, 0x24, 0x83, 0x58, 0x19, 0xfe, 0x8d, 0x6a,
        0xaf, 0x32, 0x79, 0x6d, 0xa5, 0xd0, 0x32, 0x99, 0x52, 0x13, 0x1c, 0xfe, 0x27, 0x0d, 0xdf,
        0x03, 0xb4, 0x75, 0x92, 0x1c, 0xc7, 0xb1, 0x43, 0xd9,
    ];
    const TEST_LEAF_KEY_PKCS8_DER: &[u8] = &[
        0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
        0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x6d, 0x30,
        0x6b, 0x02, 0x01, 0x01, 0x04, 0x20, 0x2c, 0xb1, 0x9c, 0x88, 0x2b, 0x95, 0x88, 0x18, 0xb9,
        0x7a, 0x38, 0x19, 0x5b, 0x40, 0x08, 0x4a, 0x3d, 0xff, 0x5e, 0x31, 0x68, 0x40, 0xf0, 0x55,
        0xa8, 0x4a, 0x8b, 0xc6, 0xf4, 0xca, 0x71, 0x80, 0xa1, 0x44, 0x03, 0x42, 0x00, 0x04, 0x0c,
        0xe4, 0x09, 0x73, 0x0c, 0xae, 0x0a, 0x4a, 0x25, 0x6a, 0x87, 0x91, 0x9c, 0xeb, 0xcb, 0x1d,
        0x21, 0x44, 0xe2, 0x42, 0xeb, 0x48, 0xf7, 0x72, 0x34, 0x48, 0x02, 0xef, 0x09, 0x53, 0xaf,
        0x11, 0x40, 0xf9, 0xec, 0x7b, 0x8c, 0x1d, 0x24, 0x80, 0xb8, 0x44, 0x81, 0x6c, 0x79, 0x85,
        0xd2, 0x1f, 0x3c, 0x05, 0xf6, 0x6f, 0xf9, 0xab, 0x9a, 0xb1, 0xec, 0xf6, 0x2b, 0x65, 0x81,
        0x17, 0x77, 0x29,
    ];

    #[test]
    fn http_proxy_connect_tunnels_real_rustls_tls13_and_hybrid_transport_streams_sse() {
        use crate::transport::HybridHttpTransport;
        use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

        let provider = ring_crypto_provider();
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(TEST_LEAF_CERT_DER.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                        TEST_LEAF_KEY_PKCS8_DER.to_vec(),
                    )),
                )
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = tcp.read(&mut buf).unwrap();
            let connect_req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                connect_req.starts_with("CONNECT api.example.test:443 HTTP/1.1\r\n"),
                "unexpected CONNECT request: {connect_req}"
            );
            assert!(connect_req.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            tcp.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .unwrap();

            let tls_srv = rustls::ServerConnection::new(server_cfg).unwrap();
            let mut tls_stream = rustls::StreamOwned::new(tls_srv, tcp);
            let mut inner_req = [0u8; 2048];
            let rn = tls_stream.read(&mut inner_req).unwrap();
            let inner_str = String::from_utf8_lossy(&inner_req[..rn]);
            assert!(
                inner_str.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"),
                "unexpected tunneled request: {inner_str}"
            );
            assert!(!inner_str.contains("Proxy-Authorization"));

            let sse =
                "data: {\"choices\":[{\"delta\":{\"content\":\"TLS ok\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                sse.len(),
                sse
            );
            tls_stream.write_all(resp.as_bytes()).unwrap();
            tls_stream.flush().unwrap();
            tls_stream.conn.send_close_notify();
            let _ = tls_stream.flush();
        });

        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CA_DER.to_vec()))
            .unwrap();
        let client_tls = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let proxy =
            ProxyConfig::fixed(&format!("http://user:pass@127.0.0.1:{proxy_port}"), None).unwrap();
        let public_client = PublicHttpClient::with_custom_tls_and_resolver(
            client_tls,
            Some(proxy),
            |_host, _port| bail!("DNS must not run locally when HTTP CONNECT proxy is active"),
        );

        let hybrid = HybridHttpTransport::new(Some(Arc::new(public_client)));
        let cancel = AtomicBool::new(false);
        let mut received = Vec::new();
        let req = HttpStreamRequest::post(
            "https://api.example.test/v1/chat/completions",
            vec![("Authorization".into(), "Bearer sk-test".into())],
            b"{\"model\":\"gpt-test\",\"stream\":true}".to_vec(),
        );
        let outcome = hybrid
            .post_stream(&req, &cancel, &mut |chunk| {
                received.extend_from_slice(chunk);
                Ok(true)
            })
            .unwrap();
        assert_eq!(outcome.status, 200);
        assert_eq!(outcome.content_type.as_deref(), Some("text/event-stream"));
        assert!(String::from_utf8_lossy(&received).contains("TLS ok"));
        srv.join().unwrap();
    }
}
