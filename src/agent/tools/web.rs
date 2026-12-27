//! Opt-in `web_search` and `web_fetch` L0 tools for Lumen's embedded Rust agent.
//!
//! Security & privacy invariants:
//! - Both tools are disabled by default (`WebSearchConfig::default()`).
//! - `web_fetch` ALWAYS uses [`lumen_net::PublicHttpClient`] with `allow_private_endpoints: false`,
//!   `max_redirects: 5`, `max_bytes: 2 MiB`, and `timeout_secs: 20` — strictly blocking loopback,
//!   RFC 1918 LANs, CGNAT `100.64/10`, IPv6 ULA `fc00::/7`, link-local & cloud IMDS
//!   `169.254.169.254` / `fe80::/10`, `.local`/`.internal` hostnames, and redirect hops to any
//!   non-public IP.
//! - `web_search` enforces `PublicHttpClient` (`https_only: true`, `allow_private_endpoints: false`)
//!   for all `https://` endpoints, while permitting `http://` endpoints ONLY when validated against
//!   `LocalHttpPolicy::from_allow_lan(cfg.allow_lan_http)` (so self-hosted loopback or opted-in
//!   LAN/Tailscale SearXNG works without ever leaking API keys over public plaintext HTTP).
//! - All returned web content is wrapped inside `<untrusted_web_content ...>` with closing-tag
//!   neutralization so untrusted web pages cannot break out of the anti-prompt-injection envelope.

use crate::agent::types::WebSearchConfig;
use anyhow::{Context, Result, bail, ensure};
use lumen_net::{
    HttpMethod, LocalHttpPolicy, LoopbackHttpPool, ProxyConfig, PublicFetchOptions,
    PublicHttpClient, ResponseLimits, parse_local_http_with_policy, sanitize_error_body,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const WEB_FETCH_MAX_REDIRECTS: usize = 5;
pub const WEB_FETCH_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const WEB_FETCH_TIMEOUT_SECS: u64 = 20;
pub const WEB_FETCH_DEFAULT_MAX_CHARS: usize = 12_000;
pub const WEB_FETCH_MIN_MAX_CHARS: usize = 500;
pub const WEB_FETCH_MAX_MAX_CHARS: usize = 40_000;

const WEB_SEARCH_MAX_BYTES: usize = 2 * 1024 * 1024;
const WEB_SEARCH_TIMEOUT_SECS: u64 = 20;
const WEB_SEARCH_DEFAULT_RESULTS: usize = 5;
const WEB_SEARCH_MAX_RESULTS: usize = 15;
const MAX_INCLUDE_DOMAINS: usize = 20;
const MAX_SNIPPET_CHARS: usize = 600;

const DEEPSEEK_DEFAULT_URL: &str = "https://api.deepseek.com/v1/tools/search";
const TAVILY_DEFAULT_URL: &str = "https://api.tavily.com/search";
const EXA_DEFAULT_URL: &str = "https://api.exa.ai/search";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearchTimeRange {
    Day,
    Week,
    Month,
    Year,
}

impl WebSearchTimeRange {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "day" => Ok(Self::Day),
            "week" => Ok(Self::Week),
            "month" => Ok(Self::Month),
            "year" => Ok(Self::Year),
            _ => bail!(
                "invalid web_search 'time_range' value '{trimmed}'; expected 'day', 'week', 'month', or 'year'"
            ),
        }
    }

    const fn lookback_days(self) -> u64 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Year => 365,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchRequest {
    pub query: String,
    pub max_results: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range: Option<WebSearchTimeRange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    pub provider: String,
}

pub trait WebSearchProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, req: &WebSearchRequest, cancel: &AtomicBool) -> Result<Vec<WebSearchResult>>;
}

pub struct WebSearchToolOutput {
    pub text: String,
    pub results: Vec<WebSearchResult>,
    pub provider: String,
}

pub struct WebFetchToolOutput {
    pub text: String,
    pub final_url: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedWebPage {
    pub title: Option<String>,
    pub markdown: String,
}

pub fn web_search_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Search query for public web information, documentation, release notes, or current events."
            },
            "max_results": {
                "type": "integer",
                "minimum": 1,
                "maximum": 15,
                "description": "Maximum number of search results to return (default 5)."
            },
            "include_domains": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional bare public domain filter(s) such as ['docs.rs', 'rust-lang.org'] (no scheme, path, port, or wildcard)."
            },
            "time_range": {
                "type": "string",
                "enum": ["day", "week", "month", "year"],
                "description": "Optional recency filter ('day', 'week', 'month', 'year'). Providers that do not support time filtering fail explicitly rather than silently dropping it."
            }
        },
        "required": ["query"]
    })
}

pub fn web_fetch_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "url": {
                "type": "string",
                "description": "Public http:// or https:// URL to fetch and convert into clean readable Markdown/text (private LAN, loopback, and cloud metadata IPs are blocked)."
            },
            "max_chars": {
                "type": "integer",
                "minimum": 500,
                "maximum": 40000,
                "description": "Maximum characters of extracted text to return (default 12000, clamped 500..=40000)."
            }
        },
        "required": ["url"]
    })
}

/// Validates and normalizes `include_domains` entries into lowercase bare public domain names.
///
/// Rejects empty entries, URLs with schemes (`https://`), paths (`/`), ports (`:`), wildcards (`*`),
/// IP literals, single-label intranet names (`localhost`), and local/internal TLDs (`.local`, `.internal`).
pub fn validate_include_domains(raw_domains: &[String]) -> Result<Vec<String>> {
    ensure!(
        raw_domains.len() <= MAX_INCLUDE_DOMAINS,
        "include_domains exceeds maximum of {MAX_INCLUDE_DOMAINS} domains"
    );
    let mut normalized = Vec::with_capacity(raw_domains.len());
    for raw in raw_domains {
        let trimmed = raw.trim().trim_end_matches('.');
        ensure!(
            !trimmed.is_empty(),
            "invalid include_domains entry: domain must not be empty"
        );
        ensure!(
            trimmed.len() <= 253,
            "invalid include_domains entry '{trimmed}': exceeds 253 characters"
        );
        ensure!(
            !trimmed.contains("://")
                && !trimmed.contains('/')
                && !trimmed.contains(':')
                && !trimmed.contains('?')
                && !trimmed.contains('#')
                && !trimmed.contains('*')
                && !trimmed.chars().any(char::is_whitespace),
            "invalid include_domains entry '{trimmed}': expected bare domain name like 'docs.rs' (no scheme, path, port, query, or wildcard)"
        );
        ensure!(
            trimmed.parse::<IpAddr>().is_err(),
            "invalid include_domains entry '{trimmed}': IP literals are not allowed in domain filters"
        );

        let lower = trimmed.to_ascii_lowercase();
        let labels: Vec<&str> = lower.split('.').collect();
        ensure!(
            labels.len() >= 2,
            "invalid include_domains entry '{trimmed}': expected multi-label public domain"
        );
        for label in &labels {
            ensure!(
                !label.is_empty() && label.len() <= 63,
                "invalid include_domains entry '{trimmed}': empty or oversized label"
            );
            let bytes = label.as_bytes();
            ensure!(
                bytes[0] != b'-'
                    && bytes[bytes.len() - 1] != b'-'
                    && bytes
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || *b == b'-'),
                "invalid include_domains entry '{trimmed}': labels must be ASCII letters, digits, or internal hyphens"
            );
        }
        let tld = *labels.last().unwrap_or(&"");
        ensure!(
            !tld.bytes().all(|b| b.is_ascii_digit()),
            "invalid include_domains entry '{trimmed}': numeric TLD is not valid"
        );
        ensure!(
            !matches!(tld, "local" | "internal" | "localhost" | "lan" | "arpa"),
            "invalid include_domains entry '{trimmed}': local/internal domain suffix '.{tld}' is not allowed"
        );

        if !normalized.contains(&lower) {
            normalized.push(lower);
        }
    }
    Ok(normalized)
}

fn apply_single_domain_site_query(
    provider_id: &str,
    query: &str,
    validated_domains: &[String],
) -> Result<String> {
    match validated_domains {
        [] => Ok(query.to_owned()),
        [single] => Ok(format!("site:{single} {query}")),
        _ => bail!(
            "web_search provider '{provider_id}' supports at most 1 domain in include_domains; pass a single domain or use 'tavily' / 'exa' for multi-domain filters"
        ),
    }
}

fn url_matches_any_domain(raw_url: &str, domains: &[String]) -> bool {
    if domains.is_empty() {
        return true;
    }
    let Some((_, rest)) = raw_url.trim().split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    domains.iter().any(|dom| {
        host == *dom
            || (host.len() > dom.len()
                && host.ends_with(dom.as_str())
                && host.as_bytes()[host.len() - dom.len() - 1] == b'.')
    })
}

#[derive(Clone)]
struct SearchHttpTransport {
    public_client: Arc<PublicHttpClient>,
    local_pool: Arc<LoopbackHttpPool>,
    allow_lan_http: bool,
}

impl SearchHttpTransport {
    fn new(allow_lan_http: bool) -> Result<Self> {
        let policy = LocalHttpPolicy::from_allow_lan(allow_lan_http);
        let local_pool = LoopbackHttpPool::new_with_policy(
            2,
            ResponseLimits {
                label: "web search",
                max_headers: 32 * 1024,
                max_body: WEB_SEARCH_MAX_BYTES,
                max_chunk_line: 4 * 1024,
                max_trailers: 8 * 1024,
                reject_redirects: true,
            },
            policy,
        );
        Ok(Self {
            public_client: Arc::new(PublicHttpClient::new()?),
            local_pool: Arc::new(local_pool),
            allow_lan_http,
        })
    }

    fn policy(&self) -> LocalHttpPolicy {
        LocalHttpPolicy::from_allow_lan(self.allow_lan_http)
    }

    fn post_json(
        &self,
        provider_id: &str,
        url: &str,
        headers: &[(String, String)],
        payload: &Value,
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let body = serde_json::to_vec(payload)?;

        let (status, resp_body) = if lower.starts_with("https://") {
            let opts = PublicFetchOptions {
                max_redirects: 2,
                max_bytes: WEB_SEARCH_MAX_BYTES,
                timeout_secs: WEB_SEARCH_TIMEOUT_SECS,
                https_only: true,
                allow_private_endpoints: false,
            };
            let resp = self.public_client.fetch(
                HttpMethod::Post,
                trimmed,
                headers,
                &body,
                &opts,
                cancel,
            )?;
            if resp.truncated {
                bail!(
                    "{provider_id} search response exceeded {} byte limit",
                    WEB_SEARCH_MAX_BYTES
                );
            }
            (resp.status, resp.body)
        } else if lower.starts_with("http://") {
            let policy = self.policy();
            let mut req = lumen_net::HttpStreamRequest::post(trimmed, headers.to_vec(), body)
                .with_timeout_secs(WEB_SEARCH_TIMEOUT_SECS)
                .with_max_response_bytes(WEB_SEARCH_MAX_BYTES)
                .with_local_http_policy(policy);
            req.local_http_policy = policy;
            let resp = self
                .local_pool
                .send_request_with_policy(&req, policy, cancel)?;
            ensure!(resp.status != 0, "{provider_id} search cancelled");
            (resp.status, resp.body)
        } else {
            bail!(
                "unsupported {provider_id} search URL scheme in '{trimmed}'; expected https:// or local http://"
            );
        };

        if !(200..300).contains(&status) {
            let detail = sanitize_error_body(&resp_body);
            if detail.is_empty() {
                bail!("{provider_id} search returned HTTP {status}");
            }
            bail!("{provider_id} search returned HTTP {status}: {detail}");
        }

        serde_json::from_slice(&resp_body)
            .with_context(|| format!("invalid JSON response from {provider_id} search endpoint"))
    }

    fn get_json_with_query(
        &self,
        provider_id: &str,
        endpoint_without_query: &str,
        query_string: &str,
        headers: &[(String, String)],
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let base_trimmed = endpoint_without_query.trim();
        let lower = base_trimmed.to_ascii_lowercase();
        let full_url = format!("{base_trimmed}?{query_string}");

        let (status, resp_body) = if lower.starts_with("https://") {
            let opts = PublicFetchOptions {
                max_redirects: 2,
                max_bytes: WEB_SEARCH_MAX_BYTES,
                timeout_secs: WEB_SEARCH_TIMEOUT_SECS,
                https_only: true,
                allow_private_endpoints: false,
            };
            let resp = self.public_client.fetch(
                HttpMethod::Get,
                &full_url,
                headers,
                &[],
                &opts,
                cancel,
            )?;
            if resp.truncated {
                bail!(
                    "{provider_id} search response exceeded {} byte limit",
                    WEB_SEARCH_MAX_BYTES
                );
            }
            (resp.status, resp.body)
        } else if lower.starts_with("http://") {
            // Axiomatic boundary: validate host + resolved IP(s) strictly against LocalHttpPolicy
            // first, then execute directly with proxies disabled and redirects refused!
            let policy = self.policy();
            let _ = parse_local_http_with_policy(base_trimmed, policy).with_context(|| {
                format!("invalid {provider_id} local HTTP endpoint '{base_trimmed}'")
            })?;
            let direct_client = PublicHttpClient::with_proxy_config(ProxyConfig::default())?;
            let opts = PublicFetchOptions {
                max_redirects: 0,
                max_bytes: WEB_SEARCH_MAX_BYTES,
                timeout_secs: WEB_SEARCH_TIMEOUT_SECS,
                https_only: false,
                allow_private_endpoints: true,
            };
            let resp =
                direct_client.fetch(HttpMethod::Get, &full_url, headers, &[], &opts, cancel)?;
            if resp.truncated {
                bail!(
                    "{provider_id} search response exceeded {} byte limit",
                    WEB_SEARCH_MAX_BYTES
                );
            }
            (resp.status, resp.body)
        } else {
            bail!(
                "unsupported {provider_id} search URL scheme in '{base_trimmed}'; expected https:// or local http://"
            );
        };

        if !(200..300).contains(&status) {
            let detail = sanitize_error_body(&resp_body);
            if detail.is_empty() {
                bail!("{provider_id} search returned HTTP {status}");
            }
            bail!("{provider_id} search returned HTTP {status}: {detail}");
        }

        serde_json::from_slice(&resp_body)
            .with_context(|| format!("invalid JSON response from {provider_id} search endpoint"))
    }
}

fn percent_encode_query_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(
                    char::from_digit((b >> 4) as u32, 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
                out.push(
                    char::from_digit((b & 0x0f) as u32, 16)
                        .unwrap()
                        .to_ascii_uppercase(),
                );
            }
        }
    }
    out
}

fn normalize_deepseek_endpoint(base_url: Option<&str>) -> String {
    let Some(raw) = base_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEEPSEEK_DEFAULT_URL.to_owned();
    };
    let trimmed = raw.trim_end_matches('/');
    if trimmed.ends_with("/tools/search") {
        trimmed.to_owned()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/tools/search")
    } else {
        format!("{trimmed}/v1/tools/search")
    }
}

fn normalize_leaf_search_endpoint(base_url: Option<&str>, default_url: &str) -> String {
    let Some(raw) = base_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_url.to_owned();
    };
    let trimmed = raw.trim_end_matches('/');
    if trimmed.ends_with("/search") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/search")
    }
}

fn utc_civil_from_days(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    // Proleptic Gregorian civil calendar conversion (Howard Hinnant's `civil_from_days`).
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u32, d as u32)
}

fn exa_start_published_date_at(now: SystemTime, time_range: WebSearchTimeRange) -> String {
    const SECS_PER_DAY: u64 = 86_400;
    let lookback = Duration::from_secs(time_range.lookback_days() * SECS_PER_DAY);
    let target = now.checked_sub(lookback).unwrap_or(UNIX_EPOCH);
    let days_since_epoch = match target.duration_since(UNIX_EPOCH) {
        Ok(dur) => (dur.as_secs() / SECS_PER_DAY) as i64,
        Err(err) => -((err.duration().as_secs().div_ceil(SECS_PER_DAY)) as i64),
    };
    let (year, month, day) = utc_civil_from_days(days_since_epoch);
    format!("{year:04}-{month:02}-{day:02}T00:00:00Z")
}

fn compact_snippet(raw: &str, max_chars: usize) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_at_char_boundary(&collapsed, max_chars)
        .0
        .to_owned()
}

fn pick_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s);
        }
    }
    None
}

fn is_http_or_https_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn parse_generic_result_items(
    items: &[Value],
    provider_id: &str,
    max_results: usize,
    domain_filter: &[String],
) -> Vec<WebSearchResult> {
    let mut out = Vec::with_capacity(items.len().min(max_results));
    for item in items {
        if out.len() >= max_results {
            break;
        }
        let Some(url_raw) = pick_str(item, &["url", "link", "href"]) else {
            continue;
        };
        if !is_http_or_https_url(url_raw) || !url_matches_any_domain(url_raw, domain_filter) {
            continue;
        }
        let title = pick_str(item, &["title", "name"])
            .map(|t| compact_snippet(t, 200))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| url_raw.to_owned());

        let snippet = if let Some(highlights) = item.get("highlights").and_then(Value::as_array) {
            let joined: Vec<String> = highlights
                .iter()
                .filter_map(Value::as_str)
                .map(|s| compact_snippet(s, 280))
                .filter(|s| !s.is_empty())
                .collect();
            if !joined.is_empty() {
                compact_snippet(&joined.join(" … "), MAX_SNIPPET_CHARS)
            } else {
                pick_str(
                    item,
                    &["snippet", "content", "summary", "text", "description"],
                )
                .map(|s| compact_snippet(s, MAX_SNIPPET_CHARS))
                .unwrap_or_default()
            }
        } else {
            pick_str(
                item,
                &["snippet", "content", "summary", "text", "description"],
            )
            .map(|s| compact_snippet(s, MAX_SNIPPET_CHARS))
            .unwrap_or_default()
        };

        let published_at = pick_str(
            item,
            &[
                "published_at",
                "published_date",
                "publishedDate",
                "datePublished",
                "date",
            ],
        )
        .map(str::to_owned);

        out.push(WebSearchResult {
            title,
            url: url_raw.to_owned(),
            snippet,
            published_at,
            provider: provider_id.to_owned(),
        });
    }
    out
}

fn extract_result_array(val: &Value) -> Option<&[Value]> {
    if let Some(arr) = val.get("results").and_then(Value::as_array) {
        return Some(arr.as_slice());
    }
    if let Some(arr) = val.get("data").and_then(Value::as_array) {
        return Some(arr.as_slice());
    }
    if let Some(arr) = val
        .get("data")
        .and_then(|d| d.get("results"))
        .and_then(Value::as_array)
    {
        return Some(arr.as_slice());
    }
    if let Some(arr) = val
        .get("web_pages")
        .and_then(|w| w.get("value"))
        .and_then(Value::as_array)
    {
        return Some(arr.as_slice());
    }
    val.as_array().map(Vec::as_slice)
}

// ---------------------------------------------------------------------------
// 4 Built-In JSON Search Providers
// ---------------------------------------------------------------------------

pub struct DeepSeekSearchProvider {
    endpoint: String,
    api_key: String,
    http: SearchHttpTransport,
}

impl DeepSeekSearchProvider {
    pub fn new(cfg: &WebSearchConfig) -> Result<Self> {
        let api_key = cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("deepseek web_search requires a non-empty api_key")?
            .to_owned();
        Ok(Self {
            endpoint: normalize_deepseek_endpoint(cfg.base_url.as_deref()),
            api_key,
            http: SearchHttpTransport::new(cfg.allow_lan_http)?,
        })
    }
}

impl WebSearchProvider for DeepSeekSearchProvider {
    fn id(&self) -> &'static str {
        "deepseek"
    }

    fn search(&self, req: &WebSearchRequest, cancel: &AtomicBool) -> Result<Vec<WebSearchResult>> {
        let query = req.query.trim();
        ensure!(!query.is_empty(), "web_search query must not be empty");
        if req.time_range.is_some() {
            bail!(
                "web_search provider 'deepseek' does not support time_range filtering; omit time_range or use 'tavily', 'exa', or 'searxng'"
            );
        }
        let domains = validate_include_domains(&req.include_domains)?;
        let effective_query = apply_single_domain_site_query(self.id(), query, &domains)?;
        let max_results = req.max_results.clamp(1, WEB_SEARCH_MAX_RESULTS);
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
            (
                "Authorization".to_owned(),
                format!("Bearer {}", self.api_key),
            ),
        ];
        let payload = json!({
            "query": effective_query,
            "max_results": max_results,
        });
        let val = self
            .http
            .post_json(self.id(), &self.endpoint, &headers, &payload, cancel)?;
        let items = extract_result_array(&val).unwrap_or(&[]);
        Ok(parse_generic_result_items(
            items,
            self.id(),
            max_results,
            &domains,
        ))
    }
}

pub struct TavilySearchProvider {
    endpoint: String,
    api_key: String,
    http: SearchHttpTransport,
}

impl TavilySearchProvider {
    pub fn new(cfg: &WebSearchConfig) -> Result<Self> {
        let api_key = cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("tavily web_search requires a non-empty api_key")?
            .to_owned();
        Ok(Self {
            endpoint: normalize_leaf_search_endpoint(cfg.base_url.as_deref(), TAVILY_DEFAULT_URL),
            api_key,
            http: SearchHttpTransport::new(cfg.allow_lan_http)?,
        })
    }
}

impl WebSearchProvider for TavilySearchProvider {
    fn id(&self) -> &'static str {
        "tavily"
    }

    fn search(&self, req: &WebSearchRequest, cancel: &AtomicBool) -> Result<Vec<WebSearchResult>> {
        let query = req.query.trim();
        ensure!(!query.is_empty(), "web_search query must not be empty");
        let domains = validate_include_domains(&req.include_domains)?;
        let max_results = req.max_results.clamp(1, WEB_SEARCH_MAX_RESULTS);
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let mut payload = json!({
            "api_key": self.api_key,
            "query": query,
            "max_results": max_results,
            "include_domains": domains,
        });
        if let Some(tr) = req.time_range {
            payload["time_range"] = json!(tr.as_str());
        }
        let val = self
            .http
            .post_json(self.id(), &self.endpoint, &headers, &payload, cancel)?;
        let items = extract_result_array(&val).unwrap_or(&[]);
        Ok(parse_generic_result_items(
            items,
            self.id(),
            max_results,
            &domains,
        ))
    }
}

pub struct ExaSearchProvider {
    endpoint: String,
    api_key: String,
    http: SearchHttpTransport,
}

impl ExaSearchProvider {
    pub fn new(cfg: &WebSearchConfig) -> Result<Self> {
        let api_key = cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("exa web_search requires a non-empty api_key")?
            .to_owned();
        Ok(Self {
            endpoint: normalize_leaf_search_endpoint(cfg.base_url.as_deref(), EXA_DEFAULT_URL),
            api_key,
            http: SearchHttpTransport::new(cfg.allow_lan_http)?,
        })
    }
}

impl WebSearchProvider for ExaSearchProvider {
    fn id(&self) -> &'static str {
        "exa"
    }

    fn search(&self, req: &WebSearchRequest, cancel: &AtomicBool) -> Result<Vec<WebSearchResult>> {
        let query = req.query.trim();
        ensure!(!query.is_empty(), "web_search query must not be empty");
        let domains = validate_include_domains(&req.include_domains)?;
        let max_results = req.max_results.clamp(1, WEB_SEARCH_MAX_RESULTS);
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
            ("x-api-key".to_owned(), self.api_key.clone()),
        ];
        let mut payload = json!({
            "query": query,
            "numResults": max_results,
            "contents": { "highlights": true },
        });
        if !domains.is_empty() {
            payload["includeDomains"] = json!(domains);
        }
        if let Some(tr) = req.time_range {
            payload["startPublishedDate"] =
                json!(exa_start_published_date_at(SystemTime::now(), tr));
        }
        let val = self
            .http
            .post_json(self.id(), &self.endpoint, &headers, &payload, cancel)?;
        let items = extract_result_array(&val).unwrap_or(&[]);
        Ok(parse_generic_result_items(
            items,
            self.id(),
            max_results,
            &domains,
        ))
    }
}

pub struct SearxngSearchProvider {
    search_endpoint: String,
    api_key: Option<String>,
    http: SearchHttpTransport,
}

impl SearxngSearchProvider {
    pub fn new(cfg: &WebSearchConfig) -> Result<Self> {
        let raw_base = cfg
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("searxng web_search requires a non-empty base_url (e.g. http://127.0.0.1:8080 or https://searx.example.org)")?;
        ensure!(
            !raw_base.contains('?') && !raw_base.contains('#'),
            "searxng base_url must not include query or fragment parameters"
        );
        let trimmed = raw_base.trim_end_matches('/');
        let search_endpoint = if trimmed.ends_with("/search") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/search")
        };
        let api_key = cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(Self {
            search_endpoint,
            api_key,
            http: SearchHttpTransport::new(cfg.allow_lan_http)?,
        })
    }
}

impl WebSearchProvider for SearxngSearchProvider {
    fn id(&self) -> &'static str {
        "searxng"
    }

    fn search(&self, req: &WebSearchRequest, cancel: &AtomicBool) -> Result<Vec<WebSearchResult>> {
        let query = req.query.trim();
        ensure!(!query.is_empty(), "web_search query must not be empty");
        let domains = validate_include_domains(&req.include_domains)?;
        let effective_query = apply_single_domain_site_query(self.id(), query, &domains)?;
        let max_results = req.max_results.clamp(1, WEB_SEARCH_MAX_RESULTS);

        let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
        if let Some(ref key) = self.api_key {
            headers.push(("Authorization".to_owned(), format!("Bearer {key}")));
        }

        let mut qs = format!(
            "q={}&format=json",
            percent_encode_query_value(&effective_query)
        );
        if let Some(tr) = req.time_range {
            qs.push_str("&time_range=");
            qs.push_str(tr.as_str());
        }
        let val = self.http.get_json_with_query(
            self.id(),
            &self.search_endpoint,
            &qs,
            &headers,
            cancel,
        )?;
        let items = extract_result_array(&val).unwrap_or(&[]);
        Ok(parse_generic_result_items(
            items,
            self.id(),
            max_results,
            &domains,
        ))
    }
}

pub fn build_web_search_provider(cfg: &WebSearchConfig) -> Result<Box<dyn WebSearchProvider>> {
    ensure!(
        cfg.enabled,
        "web_search is disabled; enable web search in settings or CLI flags"
    );
    let provider = cfg.provider.trim().to_ascii_lowercase();
    match provider.as_str() {
        "deepseek" => Ok(Box::new(DeepSeekSearchProvider::new(cfg)?)),
        "tavily" => Ok(Box::new(TavilySearchProvider::new(cfg)?)),
        "exa" => Ok(Box::new(ExaSearchProvider::new(cfg)?)),
        "searxng" => Ok(Box::new(SearxngSearchProvider::new(cfg)?)),
        "" => bail!("web_search provider is not configured"),
        other => bail!(
            "unsupported web_search provider '{other}'; expected 'deepseek', 'tavily', 'exa', or 'searxng'"
        ),
    }
}

pub fn execute_web_search(
    cfg: &WebSearchConfig,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<WebSearchToolOutput> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("web_search requires a non-empty 'query' string")?
        .to_owned();
    let max_results = args
        .get("max_results")
        .and_then(Value::as_u64)
        .map_or(WEB_SEARCH_DEFAULT_RESULTS, |v| {
            (v as usize).clamp(1, WEB_SEARCH_MAX_RESULTS)
        });
    let include_domains: Vec<String> = match args.get("include_domains") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let s = v
                    .as_str()
                    .context("web_search 'include_domains' must be an array of strings")?;
                out.push(s.to_owned());
            }
            out
        }
        Some(_) => bail!("web_search 'include_domains' must be an array of strings"),
    };
    let time_range = match args.get("time_range") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => Some(WebSearchTimeRange::parse(raw)?),
        Some(_) => {
            bail!("web_search 'time_range' must be a string ('day', 'week', 'month', or 'year')")
        }
    };

    let provider = build_web_search_provider(cfg)?;
    let provider_id = provider.id().to_owned();
    let req = WebSearchRequest {
        query: query.clone(),
        max_results,
        include_domains,
        time_range,
    };
    let results = provider.search(&req, cancel)?;

    let body = if results.is_empty() {
        format!("No web search results found for '{query}' (provider={provider_id}).")
    } else {
        let mut lines = Vec::with_capacity(results.len() + 1);
        lines.push(format!(
            "Found {} web result(s) for '{query}' (provider={provider_id}):",
            results.len()
        ));
        for (idx, r) in results.iter().enumerate() {
            let date_part = r
                .published_at
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let snippet_part = if r.snippet.is_empty() {
                String::new()
            } else {
                format!("\n    snippet: {}", r.snippet)
            };
            lines.push(format!(
                "[{}] {}{}\n    url: {}{}",
                idx + 1,
                r.title,
                date_part,
                r.url,
                snippet_part
            ));
        }
        lines.join("\n")
    };

    let safe_body = neutralize_closing_web_tag(&body);
    let text = format!(
        "<untrusted_web_content url=\"web_search://{provider_id}\">\n{safe_body}\n</untrusted_web_content>"
    );
    Ok(WebSearchToolOutput {
        text,
        results,
        provider: provider_id,
    })
}

// ---------------------------------------------------------------------------
// SSRF-Hardened `web_fetch` + HTML -> Markdown Extraction
// ---------------------------------------------------------------------------

pub fn execute_web_fetch(args: &Value, cancel: &AtomicBool) -> Result<WebFetchToolOutput> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("web_fetch requires a non-empty 'url' string")?;
    let max_chars = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let client = PublicHttpClient::new()?;
    web_fetch_with_client(&client, url, max_chars, cancel)
}

pub fn web_fetch_with_client(
    client: &PublicHttpClient,
    url: &str,
    max_chars: Option<usize>,
    cancel: &AtomicBool,
) -> Result<WebFetchToolOutput> {
    let clamped_chars = max_chars
        .unwrap_or(WEB_FETCH_DEFAULT_MAX_CHARS)
        .clamp(WEB_FETCH_MIN_MAX_CHARS, WEB_FETCH_MAX_MAX_CHARS);
    // Security invariant: `allow_private_endpoints` is ALWAYS `false` for `web_fetch`.
    let opts = PublicFetchOptions {
        max_redirects: WEB_FETCH_MAX_REDIRECTS,
        max_bytes: WEB_FETCH_MAX_BYTES,
        timeout_secs: WEB_FETCH_TIMEOUT_SECS,
        https_only: false,
        allow_private_endpoints: false,
    };
    let headers = vec![
        (
            "Accept".to_owned(),
            "text/markdown, text/html, application/xhtml+xml, text/plain, application/json, application/xml;q=0.9, */*;q=0.5".to_owned(),
        ),
        (
            "Accept-Language".to_owned(),
            "en-US,en;q=0.9,zh-CN;q=0.8".to_owned(),
        ),
    ];

    let resp = client.fetch(HttpMethod::Get, url.trim(), &headers, &[], &opts, cancel)?;
    if !(200..300).contains(&resp.status) {
        let detail = sanitize_error_body(&resp.body);
        if detail.is_empty() {
            bail!(
                "web_fetch returned HTTP {} for '{}'",
                resp.status,
                resp.final_url
            );
        }
        bail!(
            "web_fetch returned HTTP {} for '{}': {detail}",
            resp.status,
            resp.final_url
        );
    }

    let (text, summary) = render_fetched_web_response(
        &resp.final_url,
        resp.content_type.as_deref(),
        &resp.body,
        resp.truncated,
        clamped_chars,
    );
    Ok(WebFetchToolOutput {
        text,
        final_url: resp.final_url,
        summary,
    })
}

pub fn render_fetched_web_response(
    final_url: &str,
    content_type: Option<&str>,
    body: &[u8],
    truncated_by_transport: bool,
    max_chars: usize,
) -> (String, String) {
    let clamped_chars = max_chars.clamp(WEB_FETCH_MIN_MAX_CHARS, WEB_FETCH_MAX_MAX_CHARS);
    let media_type = content_type
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if let Some(detected_kind) = detect_binary_or_unsupported_media(&media_type, body) {
        let msg = format!(
            "[Non-text or binary resource detected (type: {detected_kind}, fetched_bytes: {}). web_fetch extracts readable web pages and text/Markdown/JSON/XML documents only; do not parse raw binary bytes.]",
            body.len()
        );
        return (
            wrap_untrusted_web_content(final_url, &msg),
            format!("Skipped binary resource ({detected_kind})"),
        );
    }

    let raw_text = String::from_utf8_lossy(body);
    let is_html = media_type.is_empty()
        || media_type == "text/html"
        || media_type == "application/xhtml+xml"
        || looks_like_html_document(&raw_text);

    let (rendered, summary_title) = if is_html {
        let extracted = html_to_markdown(&raw_text);
        let non_ws_chars = extracted
            .markdown
            .chars()
            .filter(|c| !c.is_whitespace())
            .count();
        if non_ws_chars == 0 || (non_ws_chars < 20 && looks_like_client_js_shell(&raw_text)) {
            let title_note = extracted
                .title
                .as_deref()
                .map(|t| format!(" (title: \"{t}\")"))
                .unwrap_or_default();
            let msg = format!(
                "[Page appears to be an empty or client-rendered JavaScript shell with no readable server-rendered content{title_note}. Try querying documentation search or fetching a static docs/Markdown/API URL instead.]"
            );
            return (
                wrap_untrusted_web_content(final_url, &msg),
                "Empty/JS-shell page".to_owned(),
            );
        }
        let mut combined = String::new();
        if let Some(ref title) = extracted.title {
            combined.push_str("Title: ");
            combined.push_str(title);
            combined.push_str("\n\n");
        }
        combined.push_str(&extracted.markdown);
        (combined, extracted.title)
    } else {
        let cleaned = normalize_plain_text(&raw_text);
        (cleaned, None)
    };

    let (sliced, char_truncated) = truncate_at_char_boundary(&rendered, clamped_chars);
    let mut final_body = sliced.to_owned();
    if char_truncated || truncated_by_transport {
        final_body.push_str(&format!("\n\n[… truncated at {clamped_chars} chars]"));
    }

    let char_count = sliced.chars().count();
    let summary = match summary_title {
        Some(t) => format!("Fetched '{t}' ({char_count} chars)"),
        None => format!("Fetched {final_url} ({char_count} chars)"),
    };
    (wrap_untrusted_web_content(final_url, &final_body), summary)
}

pub fn wrap_untrusted_web_content(url: &str, content: &str) -> String {
    let safe_url: String = url
        .chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match c {
            '"' => "&quot;".chars().collect::<Vec<_>>(),
            '<' => "&lt;".chars().collect::<Vec<_>>(),
            '>' => "&gt;".chars().collect::<Vec<_>>(),
            '&' => "&amp;".chars().collect::<Vec<_>>(),
            other => vec![other],
        })
        .collect();
    let safe_body = neutralize_closing_web_tag(content);
    format!("<untrusted_web_content url=\"{safe_url}\">\n{safe_body}\n</untrusted_web_content>")
}

/// Prevents untrusted remote text from prematurely closing `<untrusted_web_content>`.
fn neutralize_closing_web_tag(content: &str) -> String {
    const NEEDLE: &str = "untrusted_web_content";
    if !content.to_ascii_lowercase().contains(NEEDLE) {
        return content.to_owned();
    }
    let lower = content.to_ascii_lowercase();
    let mut out = String::with_capacity(content.len() + 16);
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("</untrusted_web_content") {
        let pos = cursor + rel;
        out.push_str(&content[cursor..pos]);
        out.push_str("<\\/untrusted_web_content");
        cursor = pos + "</untrusted_web_content".len();
    }
    out.push_str(&content[cursor..]);
    out
}

/// Truncates `s` at at most `max_chars` Unicode scalar values, strictly on a UTF-8 char boundary.
pub fn truncate_at_char_boundary(s: &str, max_chars: usize) -> (&str, bool) {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => (&s[..byte_idx], true),
        None => (s, false),
    }
}

fn detect_binary_or_unsupported_media(media_type: &str, body: &[u8]) -> Option<String> {
    if body.starts_with(b"%PDF-") || media_type == "application/pdf" {
        return Some("application/pdf".to_owned());
    }
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png".to_owned());
    }
    if body.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg".to_owned());
    }
    if body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a") {
        return Some("image/gif".to_owned());
    }
    if body.starts_with(b"PK\x03\x04") {
        return Some(if media_type.is_empty() {
            "application/zip".to_owned()
        } else {
            media_type.to_owned()
        });
    }
    if body.starts_with(b"\x1f\x8b") {
        return Some("application/gzip".to_owned());
    }
    if body.starts_with(b"\x00asm") {
        return Some("application/wasm".to_owned());
    }
    if media_type.starts_with("image/")
        || media_type.starts_with("audio/")
        || media_type.starts_with("video/")
        || media_type.starts_with("font/")
        || matches!(
            media_type,
            "application/octet-stream"
                | "application/zip"
                | "application/gzip"
                | "application/x-tar"
                | "application/x-7z-compressed"
                | "application/wasm"
        )
    {
        return Some(media_type.to_owned());
    }

    let sample = &body[..body.len().min(4096)];
    if !sample.is_empty() {
        let nul_count = sample.iter().filter(|&&b| b == 0).count();
        if nul_count > 0 {
            return Some(if media_type.is_empty() {
                "binary/octet-stream".to_owned()
            } else {
                media_type.to_owned()
            });
        }
    }
    None
}

fn looks_like_html_document(raw: &str) -> bool {
    let head = raw.trim_start();
    let sample = &head[..head.floor_char_boundary(head.len().min(512))].to_ascii_lowercase();
    sample.starts_with("<!doctype html")
        || sample.starts_with("<html")
        || sample.contains("<body")
        || sample.contains("<head")
        || sample.contains("<article")
        || sample.contains("<main")
}

fn looks_like_client_js_shell(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("<script")
        || lower.contains("id=\"root\"")
        || lower.contains("id=\"app\"")
        || lower.contains("id=\"__next\"")
        || lower.contains("enable javascript")
}

fn normalize_plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

// ---------------------------------------------------------------------------
// Pure-Rust HTML -> Clean Compact Markdown Extractor
// ---------------------------------------------------------------------------

pub fn html_to_markdown(html: &str) -> ExtractedWebPage {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let mut out = String::with_capacity(html.len() / 2);
    let mut title_buf = String::new();
    let mut in_title = false;
    let mut pre_depth = 0usize;
    let mut code_inline = false;
    let mut list_depth = 0usize;
    let mut blockquote_depth = 0usize;
    let mut skip_stack: Vec<&'static str> = Vec::new();
    let mut active_link_href: Option<String> = None;
    let mut active_link_text = String::new();

    while i < len {
        if bytes[i] == b'<' {
            // HTML comment `<!-- ... -->`
            if html[i..].starts_with("<!--") {
                if let Some(rel) = html[i + 4..].find("-->") {
                    i += 4 + rel + 3;
                } else {
                    break;
                }
                continue;
            }
            // CDATA `<![CDATA[ ... ]]>`
            if bytes[i..].len() >= 9 && bytes[i..i + 9].eq_ignore_ascii_case(b"<![cdata[") {
                if let Some(rel) = html[i + 9..].find("]]>") {
                    let cdata = &html[i + 9..i + 9 + rel];
                    if skip_stack.is_empty() {
                        push_text_segment(
                            cdata,
                            pre_depth > 0,
                            &mut active_link_href,
                            &mut active_link_text,
                            &mut out,
                        );
                    }
                    i += 9 + rel + 3;
                } else {
                    break;
                }
                continue;
            }
            // Declaration `<!DOCTYPE ...>` or `<?xml ...?>`
            if i + 1 < len && (bytes[i + 1] == b'!' || bytes[i + 1] == b'?') {
                if let Some(rel) = html[i + 2..].find('>') {
                    i += 2 + rel + 1;
                } else {
                    break;
                }
                continue;
            }

            // When inside `<script>` or `<style>`, scan strictly until matching `</script>` / `</style>`
            // so `<` comparisons in JavaScript (`for (let i = 0; i < n; i++)`) don't confuse tag parsing.
            if let Some(&raw_skip) = skip_stack.last()
                && matches!(raw_skip, "script" | "style")
            {
                if let Some((is_close, tag_lower, end_pos)) = parse_tag_head(html, i)
                    && is_close
                    && tag_lower == raw_skip
                {
                    skip_stack.pop();
                    i = end_pos;
                    continue;
                }
                i += 1;
                continue;
            }

            if let Some((is_close, tag_lower, attr_slice, self_closing, end_pos)) =
                parse_full_tag(html, i)
            {
                i = end_pos;

                if tag_lower == "title" {
                    if !is_close && !self_closing && title_buf.is_empty() {
                        in_title = true;
                    } else if is_close {
                        in_title = false;
                    }
                    continue;
                }

                if let Some(skipped_kind) = skipped_container_tag(&tag_lower) {
                    if is_close {
                        if let Some(pos) = skip_stack.iter().rposition(|&t| t == skipped_kind) {
                            skip_stack.truncate(pos);
                        }
                    } else if !self_closing {
                        skip_stack.push(skipped_kind);
                    }
                    continue;
                }

                if !skip_stack.is_empty() {
                    continue;
                }

                // Flush active link before block transitions or closing `</a>`.
                if (tag_lower == "a" && is_close) || is_block_tag(&tag_lower) {
                    flush_active_link(&mut active_link_href, &mut active_link_text, &mut out);
                }

                match tag_lower.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if is_close {
                            ensure_blank_line(&mut out);
                        } else {
                            ensure_blank_line(&mut out);
                            let level = (tag_lower.as_bytes()[1] - b'0') as usize;
                            for _ in 0..level {
                                out.push('#');
                            }
                            out.push(' ');
                        }
                    }
                    "p" | "div" | "article" | "section" | "main" | "header" | "aside"
                    | "figure" | "figcaption" | "details" | "summary" | "table" => {
                        ensure_blank_line(&mut out);
                    }
                    "blockquote" => {
                        ensure_blank_line(&mut out);
                        if is_close {
                            blockquote_depth = blockquote_depth.saturating_sub(1);
                        } else if !self_closing {
                            blockquote_depth += 1;
                            out.push_str("> ");
                        }
                    }
                    "br" => {
                        ensure_newline(&mut out);
                        if blockquote_depth > 0 {
                            out.push_str("> ");
                        }
                    }
                    "hr" => {
                        ensure_blank_line(&mut out);
                        out.push_str("---");
                        ensure_blank_line(&mut out);
                    }
                    "ul" | "ol" => {
                        if is_close {
                            list_depth = list_depth.saturating_sub(1);
                            if list_depth == 0 {
                                ensure_blank_line(&mut out);
                            }
                        } else if !self_closing {
                            if list_depth == 0 {
                                ensure_blank_line(&mut out);
                            } else {
                                ensure_newline(&mut out);
                            }
                            list_depth += 1;
                        }
                    }
                    "li" => {
                        if !is_close {
                            ensure_newline(&mut out);
                            let indent = list_depth.saturating_sub(1).min(4);
                            for _ in 0..indent {
                                out.push_str("  ");
                            }
                            out.push_str("- ");
                        }
                    }
                    "tr" => {
                        ensure_newline(&mut out);
                    }
                    "th" | "td" => {
                        if !is_close
                            && !out.is_empty()
                            && !out.ends_with('\n')
                            && !out.ends_with("| ")
                        {
                            out.push_str(" | ");
                        }
                    }
                    "pre" => {
                        if is_close {
                            pre_depth = pre_depth.saturating_sub(1);
                            if pre_depth == 0 {
                                ensure_newline(&mut out);
                                out.push_str("```");
                                ensure_blank_line(&mut out);
                            }
                        } else if !self_closing {
                            if pre_depth == 0 {
                                ensure_blank_line(&mut out);
                                out.push_str("```\n");
                            }
                            pre_depth += 1;
                        }
                    }
                    "code" => {
                        if pre_depth == 0 {
                            if is_close {
                                if code_inline {
                                    push_raw_target(
                                        "`",
                                        &mut active_link_href,
                                        &mut active_link_text,
                                        &mut out,
                                    );
                                    code_inline = false;
                                }
                            } else if !self_closing {
                                push_raw_target(
                                    "`",
                                    &mut active_link_href,
                                    &mut active_link_text,
                                    &mut out,
                                );
                                code_inline = true;
                            }
                        }
                    }
                    "a" => {
                        if !is_close
                            && !self_closing
                            && let Some(href) = extract_safe_href(attr_slice)
                        {
                            flush_active_link(
                                &mut active_link_href,
                                &mut active_link_text,
                                &mut out,
                            );
                            active_link_href = Some(href);
                        }
                    }
                    _ => {}
                }
                continue;
            }

            // Bare `<` that does not form a valid HTML tag (e.g. `a < b` in prose):
            // consume the single ASCII `<` byte so the plain-text scanner always makes progress.
            if in_title {
                title_buf.push('<');
            }
            if skip_stack.is_empty() {
                push_text_segment(
                    "<",
                    pre_depth > 0,
                    &mut active_link_href,
                    &mut active_link_text,
                    &mut out,
                );
            }
            i += 1;
            continue;
        }

        // Plain text run until next `<`
        let next_lt = html[i..].find('<').map_or(len, |rel| i + rel);
        let raw_chunk = &html[i..next_lt];
        i = next_lt;

        if in_title {
            let decoded = decode_html_entities(raw_chunk);
            title_buf.push_str(&decoded);
        }
        if !skip_stack.is_empty() {
            continue;
        }
        let decoded = decode_html_entities(raw_chunk);
        push_text_segment(
            &decoded,
            pre_depth > 0,
            &mut active_link_href,
            &mut active_link_text,
            &mut out,
        );
    }

    flush_active_link(&mut active_link_href, &mut active_link_text, &mut out);

    let title = {
        let collapsed: String = title_buf.split_whitespace().collect::<Vec<_>>().join(" ");
        (!collapsed.is_empty()).then_some(collapsed)
    };
    let markdown = finalize_markdown_whitespace(&out);
    ExtractedWebPage { title, markdown }
}

fn skipped_container_tag(tag_lower: &str) -> Option<&'static str> {
    match tag_lower {
        "script" => Some("script"),
        "style" => Some("style"),
        "noscript" => Some("noscript"),
        "svg" => Some("svg"),
        "nav" => Some("nav"),
        "footer" => Some("footer"),
        "head" => Some("head"),
        "template" => Some("template"),
        "iframe" => Some("iframe"),
        "canvas" => Some("canvas"),
        _ => None,
    }
}

fn is_block_tag(tag_lower: &str) -> bool {
    matches!(
        tag_lower,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "div"
            | "article"
            | "section"
            | "main"
            | "header"
            | "aside"
            | "blockquote"
            | "ul"
            | "ol"
            | "li"
            | "pre"
            | "hr"
            | "table"
            | "tr"
    )
}

fn parse_tag_head(html: &str, start: usize) -> Option<(bool, String, usize)> {
    let (is_close, name, _, _, end_pos) = parse_full_tag(html, start)?;
    Some((is_close, name, end_pos))
}

fn parse_full_tag(html: &str, start: usize) -> Option<(bool, String, &str, bool, usize)> {
    let bytes = html.as_bytes();
    if start + 1 >= bytes.len() || bytes[start] != b'<' {
        return None;
    }
    let mut p = start + 1;
    let is_close = if bytes[p] == b'/' {
        p += 1;
        true
    } else {
        false
    };
    if p >= bytes.len() || !bytes[p].is_ascii_alphabetic() {
        return None;
    }
    let name_start = p;
    while p < bytes.len()
        && (bytes[p].is_ascii_alphanumeric() || matches!(bytes[p], b'-' | b':' | b'_'))
    {
        p += 1;
    }
    let tag_lower = html[name_start..p].to_ascii_lowercase();

    let attr_start = p;
    let mut in_quote: Option<u8> = None;
    while p < bytes.len() {
        let b = bytes[p];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            p += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            p += 1;
            continue;
        }
        if b == b'>' {
            let attr_raw = html[attr_start..p].trim();
            let self_closing = !is_close && attr_raw.ends_with('/');
            let attr_clean = attr_raw.strip_suffix('/').unwrap_or(attr_raw).trim();
            return Some((is_close, tag_lower, attr_clean, self_closing, p + 1));
        }
        p += 1;
    }
    None
}

fn extract_safe_href(attrs: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("href") {
        let idx = search_from + rel;
        let preceded_ok = idx == 0
            || attrs.as_bytes()[idx - 1].is_ascii_whitespace()
            || matches!(attrs.as_bytes()[idx - 1], b'"' | b'\'');
        let mut after = attrs[idx + 4..].trim_start();
        if !preceded_ok || !after.starts_with('=') {
            search_from = idx + 4;
            continue;
        }
        after = after[1..].trim_start();
        let raw_val = if let Some(rest) = after.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else if let Some(rest) = after.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("")
        } else {
            after.split_whitespace().next().unwrap_or("")
        };
        let decoded = decode_html_entities(raw_val);
        let trimmed = decoded.trim();
        if trimmed.is_empty() || trimmed.len() > 512 || trimmed.starts_with('#') {
            return None;
        }
        let scheme_check = trimmed.to_ascii_lowercase();
        if scheme_check.starts_with("javascript:")
            || scheme_check.starts_with("data:")
            || scheme_check.starts_with("vbscript:")
        {
            return None;
        }
        return Some(trimmed.to_owned());
    }
    None
}

fn flush_active_link(active_href: &mut Option<String>, active_text: &mut String, out: &mut String) {
    if let Some(href) = active_href.take() {
        let label: String = active_text.split_whitespace().collect::<Vec<_>>().join(" ");
        active_text.clear();
        if label.is_empty() {
            return;
        }
        if label == href {
            out.push_str(&label);
        } else {
            out.push('[');
            out.push_str(&label);
            out.push_str("](");
            out.push_str(&href);
            out.push(')');
        }
    }
}

fn push_raw_target(
    text: &str,
    active_href: &mut Option<String>,
    active_text: &mut String,
    out: &mut String,
) {
    if active_href.is_some() {
        active_text.push_str(text);
    } else {
        out.push_str(text);
    }
}

fn push_text_segment(
    text: &str,
    in_pre: bool,
    active_href: &mut Option<String>,
    active_text: &mut String,
    out: &mut String,
) {
    if text.is_empty() {
        return;
    }
    if in_pre {
        for ch in text.chars() {
            if ch != '\r' && (ch == '\n' || ch == '\t' || !ch.is_control()) {
                push_raw_target(ch.encode_utf8(&mut [0; 4]), active_href, active_text, out);
            }
        }
        return;
    }

    let target = if active_href.is_some() {
        active_text
    } else {
        out
    };
    for ch in text.chars() {
        if ch.is_whitespace() || ch == '\u{00a0}' {
            if !target.is_empty() && !target.ends_with(' ') && !target.ends_with('\n') {
                target.push(' ');
            }
        } else if !ch.is_control() {
            target.push(ch);
        }
    }
}

fn ensure_newline(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn ensure_blank_line(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() || out.ends_with("\n\n") {
        return;
    }
    if out.ends_with('\n') {
        out.push('\n');
    } else {
        out.push_str("\n\n");
    }
}

fn finalize_markdown_whitespace(raw: &str) -> String {
    let mut lines_out: Vec<&str> = Vec::new();
    let mut blank_run = 0usize;
    let mut in_fence = false;
    for line in raw.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            blank_run = 0;
            lines_out.push(line.trim_end());
            continue;
        }
        if in_fence {
            lines_out.push(line);
            continue;
        }
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines_out.is_empty() {
                lines_out.push("");
            }
        } else {
            blank_run = 0;
            lines_out.push(trimmed);
        }
    }
    while lines_out.last().is_some_and(|l| l.is_empty()) {
        lines_out.pop();
    }
    lines_out.join("\n")
}

pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = input[i + 1..].find(';')
            && semi_rel <= 12
        {
            let entity = &input[i + 1..i + 1 + semi_rel];
            if let Some(decoded) = resolve_html_entity(entity) {
                out.push_str(&decoded);
                i += 1 + semi_rel + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn resolve_html_entity(entity: &str) -> Option<String> {
    if let Some(num) = entity.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        if code == 0 {
            return Some(String::new());
        }
        return char::from_u32(code).map(|c| c.to_string());
    }
    let s = match entity {
        "amp" | "AMP" => "&",
        "lt" | "LT" => "<",
        "gt" | "GT" => ">",
        "quot" | "QUOT" => "\"",
        "apos" | "#39" => "'",
        "nbsp" | "NBSP" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "bull" => "•",
        "middot" => "·",
        "rarr" => "→",
        "larr" => "←",
        "times" => "×",
        "le" => "≤",
        "ge" => "≥",
        "ne" => "≠",
        "plusmn" => "±",
        _ => return None,
    };
    Some(s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::thread;

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        method: String,
        target: String,
        body: Vec<u8>,
    }

    impl RecordedRequest {
        fn json_body(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    fn spawn_single_shot_json_server(reply: Value) -> (String, Arc<Mutex<Vec<RecordedRequest>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local_addr").port();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_bg = Arc::clone(&recorded);
        let reply_bytes = reply.to_string().into_bytes();

        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                return;
            }
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("").to_owned();
            let target = parts.next().unwrap_or("").to_owned();

            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_len];
            if content_len > 0 {
                let _ = reader.read_exact(&mut body);
            }
            recorded_bg
                .lock()
                .expect("lock recorded")
                .push(RecordedRequest {
                    method,
                    target,
                    body,
                });

            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply_bytes.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&reply_bytes);
            let _ = stream.flush();
        });

        (format!("http://127.0.0.1:{port}"), recorded)
    }

    #[test]
    fn time_range_parse_serde_and_schema_contract() {
        for (raw, expected, canonical) in [
            ("day", WebSearchTimeRange::Day, "day"),
            (" WEEK ", WebSearchTimeRange::Week, "week"),
            ("Month", WebSearchTimeRange::Month, "month"),
            ("YEAR", WebSearchTimeRange::Year, "year"),
        ] {
            let parsed = WebSearchTimeRange::parse(raw).expect("valid time_range");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.as_str(), canonical);
            let ser = serde_json::to_value(parsed).expect("serialize");
            assert_eq!(ser, json!(canonical));
            let de: WebSearchTimeRange = serde_json::from_value(ser).expect("deserialize");
            assert_eq!(de, expected);
        }

        for invalid in ["", "   ", "hour", "7d", "30d", "decade", "all"] {
            let err = WebSearchTimeRange::parse(invalid).expect_err("must reject invalid value");
            assert!(
                err.to_string().contains("invalid web_search 'time_range'"),
                "unexpected error for '{invalid}': {err}"
            );
        }

        let req_without = WebSearchRequest {
            query: "rust".to_owned(),
            max_results: 5,
            include_domains: Vec::new(),
            time_range: None,
        };
        assert_eq!(
            serde_json::to_value(&req_without).unwrap(),
            json!({ "query": "rust", "max_results": 5 })
        );

        let req_with = WebSearchRequest {
            query: "rust".to_owned(),
            max_results: 5,
            include_domains: Vec::new(),
            time_range: Some(WebSearchTimeRange::Week),
        };
        assert_eq!(
            serde_json::to_value(&req_with).unwrap(),
            json!({ "query": "rust", "max_results": 5, "time_range": "week" })
        );

        let schema = web_search_schema();
        assert_eq!(
            schema["properties"]["time_range"]["enum"],
            json!(["day", "week", "month", "year"])
        );
    }

    #[test]
    fn exa_start_published_date_math_and_iso_utc_format() {
        const DAY_SECS: u64 = 86_400;

        // 2024-03-01 15:30:00 UTC -> leap year check: 2024-03-01 is day 19783 since 1970-01-01.
        assert_eq!(utc_civil_from_days(0), (1970, 1, 1));
        assert_eq!(utc_civil_from_days(19_783), (2024, 3, 1));
        let mar_1_2024 = UNIX_EPOCH + Duration::from_secs(19_783 * DAY_SECS + 15 * 3600 + 1800);
        assert_eq!(
            exa_start_published_date_at(mar_1_2024, WebSearchTimeRange::Day),
            "2024-02-29T00:00:00Z"
        );
        assert_eq!(
            exa_start_published_date_at(mar_1_2024, WebSearchTimeRange::Week),
            "2024-02-23T00:00:00Z"
        );
        assert_eq!(
            exa_start_published_date_at(mar_1_2024, WebSearchTimeRange::Month),
            "2024-01-31T00:00:00Z"
        );
        assert_eq!(
            exa_start_published_date_at(mar_1_2024, WebSearchTimeRange::Year),
            "2023-03-02T00:00:00Z"
        );

        // Non-leap year 2025-03-01 (day 20148): -1d -> 2025-02-28.
        assert_eq!(utc_civil_from_days(20_148), (2025, 3, 1));
        let mar_1_2025 = UNIX_EPOCH + Duration::from_secs(20_148 * DAY_SECS + 42);
        assert_eq!(
            exa_start_published_date_at(mar_1_2025, WebSearchTimeRange::Day),
            "2025-02-28T00:00:00Z"
        );

        // Year boundary 2026-01-03 (day 20456): -7d -> 2025-12-27.
        assert_eq!(utc_civil_from_days(20_456), (2026, 1, 3));
        let jan_3_2026 = UNIX_EPOCH + Duration::from_secs(20_456 * DAY_SECS);
        assert_eq!(
            exa_start_published_date_at(jan_3_2026, WebSearchTimeRange::Week),
            "2025-12-27T00:00:00Z"
        );
    }

    #[test]
    fn tavily_searxng_exa_and_deepseek_handle_time_range_explicitly() {
        let cancel = AtomicBool::new(false);
        let mock_results = json!({
            "results": [{
                "title": "Release Notes",
                "url": "https://doc.rust-lang.org/releases.html",
                "content": "Recent release details."
            }]
        });

        // 1. Tavily forwards `"time_range": "week"` in JSON payload.
        let (tv_url, tv_reqs) = spawn_single_shot_json_server(mock_results.clone());
        let tv_cfg = WebSearchConfig {
            enabled: true,
            provider: "tavily".to_owned(),
            api_key: Some("tv-key".to_owned()),
            base_url: Some(tv_url),
            allow_lan_http: false,
            allow_web_fetch: false,
        };
        execute_web_search(
            &tv_cfg,
            &json!({ "query": "rust release", "max_results": 3, "time_range": "Week" }),
            &cancel,
        )
        .expect("tavily search with time_range");
        let tv_captured = tv_reqs.lock().unwrap();
        assert_eq!(tv_captured.len(), 1);
        assert_eq!(tv_captured[0].method, "POST");
        assert_eq!(tv_captured[0].json_body()["time_range"], json!("week"));

        // 2. SearXNG appends `&time_range=month` to query string.
        let (sx_url, sx_reqs) = spawn_single_shot_json_server(mock_results.clone());
        let sx_cfg = WebSearchConfig {
            enabled: true,
            provider: "searxng".to_owned(),
            api_key: None,
            base_url: Some(sx_url),
            allow_lan_http: false,
            allow_web_fetch: false,
        };
        execute_web_search(
            &sx_cfg,
            &json!({ "query": "rust release", "time_range": "month" }),
            &cancel,
        )
        .expect("searxng search with time_range");
        let sx_captured = sx_reqs.lock().unwrap();
        assert_eq!(sx_captured.len(), 1);
        assert_eq!(sx_captured[0].method, "GET");
        assert_eq!(
            sx_captured[0].target,
            "/search?q=rust+release&format=json&time_range=month"
        );

        // 3. Exa sets `"startPublishedDate": "<YYYY-MM-DD>T00:00:00Z"` in JSON payload.
        let (exa_url, exa_reqs) = spawn_single_shot_json_server(mock_results);
        let exa_cfg = WebSearchConfig {
            enabled: true,
            provider: "exa".to_owned(),
            api_key: Some("exa-key".to_owned()),
            base_url: Some(exa_url),
            allow_lan_http: false,
            allow_web_fetch: false,
        };
        let before = exa_start_published_date_at(SystemTime::now(), WebSearchTimeRange::Year);
        execute_web_search(
            &exa_cfg,
            &json!({ "query": "rust release", "time_range": "year" }),
            &cancel,
        )
        .expect("exa search with time_range");
        let after = exa_start_published_date_at(SystemTime::now(), WebSearchTimeRange::Year);
        let exa_captured = exa_reqs.lock().unwrap();
        assert_eq!(exa_captured.len(), 1);
        let start_pub = exa_captured[0].json_body()["startPublishedDate"]
            .as_str()
            .expect("startPublishedDate string")
            .to_owned();
        assert_eq!(start_pub.len(), 20);
        assert!(start_pub.ends_with("T00:00:00Z"), "got {start_pub}");
        assert!(
            start_pub == before || start_pub == after,
            "expected {before} or {after}, got {start_pub}"
        );

        // 4. DeepSeek explicitly rejects `time_range` rather than silently dropping it.
        let ds_cfg = WebSearchConfig {
            enabled: true,
            provider: "deepseek".to_owned(),
            api_key: Some("ds-key".to_owned()),
            base_url: Some("http://127.0.0.1:9".to_owned()),
            allow_lan_http: false,
            allow_web_fetch: false,
        };
        let ds_err = execute_web_search(
            &ds_cfg,
            &json!({ "query": "rust release", "time_range": "day" }),
            &cancel,
        )
        .err()
        .expect("deepseek must reject time_range");
        assert_eq!(
            ds_err.to_string(),
            "web_search provider 'deepseek' does not support time_range filtering; omit time_range or use 'tavily', 'exa', or 'searxng'"
        );

        // 5. `execute_web_search` rejects invalid `time_range` values and wrong JSON types.
        let bad_val_err = execute_web_search(
            &tv_cfg,
            &json!({ "query": "rust release", "time_range": "fortnight" }),
            &cancel,
        )
        .err()
        .expect("must reject unknown time_range");
        assert!(bad_val_err.to_string().contains("fortnight"));

        let bad_type_err = execute_web_search(
            &tv_cfg,
            &json!({ "query": "rust release", "time_range": 7 }),
            &cancel,
        )
        .err()
        .expect("must reject non-string time_range");
        assert!(bad_type_err.to_string().contains("time_range"));
    }
}
