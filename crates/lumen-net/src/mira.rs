//! Auto-discovery probe for local and private-LAN Mira personal AI hubs
//! (`GET /.well-known/mira.json`) with bounded timeouts, redirect refusal,
//! and strict host-parity anti-phishing validation.

use crate::endpoint::{
    LocalHttpPolicy, ProviderApiFormat, normalize_provider_endpoint_with_policy,
    parse_local_http_with_policy,
};
use crate::loopback::{LoopbackHttpPool, ResponseLimits};
use crate::sse::sanitize_error_body;
use crate::transport::HttpStreamRequest;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Default local Mira base URL probed when `base_url` is `None` or empty.
pub const DEFAULT_MIRA_BASE_URL: &str = "http://127.0.0.1:8003";
/// Well-known discovery path served by Mira (`v0.5.0+`).
pub const MIRA_WELL_KNOWN_PATH: &str = "/.well-known/mira.json";
/// Default discovery timeout (`1500ms`).
pub const DEFAULT_MIRA_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1500);
/// Hard upper cap on discovery timeout (`5000ms`).
pub const MAX_MIRA_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(5000);
/// Maximum accepted discovery JSON payload size (`64 KiB`).
pub const MAX_MIRA_DISCOVERY_BYTES: usize = 64 * 1024;

/// Validated Mira hub discovery document returned from `/.well-known/mira.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiraDiscovery {
    pub service: String,
    pub version: String,
    pub openai_base_url: String,
    pub auth_required: bool,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub local_models: usize,
    #[serde(default)]
    pub cloud_providers: usize,
    #[serde(default)]
    pub bonjour_service: Option<String>,
}

fn is_loopback_display_host(host: &str) -> bool {
    host == "127.0.0.1" || host == "[::1]" || host.eq_ignore_ascii_case("localhost")
}

/// Enforces host parity between the probed authority host and the advertised
/// `openai_base_url` host so a malicious or misconfigured server cannot redirect
/// subsequent Bearer API keys to a different host.
fn hosts_match_for_mira_discovery(probed_host: &str, advertised_host: &str) -> bool {
    if is_loopback_display_host(probed_host) || is_loopback_display_host(advertised_host) {
        return is_loopback_display_host(probed_host) && is_loopback_display_host(advertised_host);
    }
    probed_host.eq_ignore_ascii_case(advertised_host)
}

/// Probes `GET /.well-known/mira.json` on `base_url` (defaulting to [`DEFAULT_MIRA_BASE_URL`])
/// under `policy`, enforcing redirect refusal, `<= 64 KiB` body bound, `<= 5000ms` timeout,
/// `service == "mira"`, and anti-phishing host parity on `openai_base_url`.
pub fn discover_mira(
    base_url: Option<&str>,
    policy: LocalHttpPolicy,
    timeout: Duration,
) -> Result<MiraDiscovery> {
    discover_mira_with_cancel(base_url, policy, timeout, &AtomicBool::new(false))
}

/// Cancellable variant of [`discover_mira`].
pub fn discover_mira_with_cancel(
    base_url: Option<&str>,
    policy: LocalHttpPolicy,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<MiraDiscovery> {
    let raw_base = match base_url.map(str::trim) {
        Some(s) if !s.is_empty() => s,
        _ => DEFAULT_MIRA_BASE_URL,
    };

    let probed = parse_local_http_with_policy(raw_base, policy)
        .context("invalid Mira base URL for current local HTTP policy")?;
    let probe_url = format!("http://{}{MIRA_WELL_KNOWN_PATH}", probed.host_header);

    let bounded_timeout = if timeout.is_zero() {
        DEFAULT_MIRA_DISCOVERY_TIMEOUT
    } else {
        timeout.min(MAX_MIRA_DISCOVERY_TIMEOUT)
    };

    let pool = LoopbackHttpPool::new_with_policy(
        1,
        ResponseLimits {
            label: "Mira discovery",
            max_headers: 16 * 1024,
            max_body: MAX_MIRA_DISCOVERY_BYTES,
            max_chunk_line: 4 * 1024,
            max_trailers: 8 * 1024,
            reject_redirects: true,
        },
        policy,
    );

    let req = HttpStreamRequest::get(
        probe_url,
        vec![
            ("Accept".to_owned(), "application/json".to_owned()),
            ("Connection".to_owned(), "close".to_owned()),
        ],
    )
    .with_timeout(bounded_timeout)
    .with_max_response_bytes(MAX_MIRA_DISCOVERY_BYTES)
    .with_local_http_policy(policy);

    let resp = pool.send_request_with_policy(&req, policy, cancel)?;
    ensure!(resp.status != 0, "Mira discovery cancelled");
    if !(200..300).contains(&resp.status) {
        let detail = sanitize_error_body(&resp.body);
        if detail.is_empty() {
            bail!("Mira discovery endpoint returned HTTP {}", resp.status);
        }
        bail!(
            "Mira discovery endpoint returned HTTP {}: {detail}",
            resp.status
        );
    }

    let discovery: MiraDiscovery =
        serde_json::from_slice(&resp.body).context("invalid Mira discovery JSON payload")?;
    ensure!(
        discovery.service == "mira",
        "unexpected discovery service '{}' (expected 'mira')",
        discovery.service
    );
    ensure!(
        !discovery.version.trim().is_empty(),
        "Mira discovery payload missing version"
    );

    let advertised = parse_local_http_with_policy(&discovery.openai_base_url, policy)
        .context("Mira discovery advertised invalid openai_base_url")?;
    ensure!(
        hosts_match_for_mira_discovery(probed.display_host(), advertised.display_host()),
        "Mira discovery openai_base_url host '{}' does not match probed host '{}'",
        advertised.display_host(),
        probed.display_host()
    );
    let _ = normalize_provider_endpoint_with_policy(
        &discovery.openai_base_url,
        ProviderApiFormat::OpenAiChat,
        policy,
    )
    .context("Mira discovery openai_base_url cannot be normalized as an OpenAI provider")?;

    Ok(discovery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(status_line: &'static str, headers: &'static str, body: String) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 2048];
            let n = sock.read(&mut req_buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            assert!(
                req_text.starts_with("GET /.well-known/mira.json HTTP/1.1\r\n"),
                "unexpected request line: {req_text}"
            );
            let resp = format!(
                "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
        });
        port
    }

    #[test]
    fn discover_mira_accepts_valid_v050_payload_and_loopback_host_parity() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 2048];
                let n = sock.read(&mut req_buf).unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                assert!(req_text.starts_with("GET /.well-known/mira.json HTTP/1.1\r\n"));
                let body = serde_json::json!({
                    "service": "mira",
                    "version": "0.5.0",
                    "openai_base_url": format!("http://127.0.0.1:{port}/v1"),
                    "auth_required": false,
                    "capabilities": ["chat", "embeddings", "tts", "asr"],
                    "local_models": 4,
                    "cloud_providers": 2,
                    "bonjour_service": "_mira._tcp.local."
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });

        let disc = discover_mira(
            Some(&format!("http://127.0.0.1:{port}")),
            LocalHttpPolicy::LoopbackOnly,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .unwrap();
        assert_eq!(disc.service, "mira");
        assert_eq!(disc.version, "0.5.0");
        assert_eq!(disc.openai_base_url, format!("http://127.0.0.1:{port}/v1"));
        assert!(!disc.auth_required);
        assert_eq!(disc.capabilities, vec!["chat", "embeddings", "tts", "asr"]);
        assert_eq!(disc.local_models, 4);
        assert_eq!(disc.cloud_providers, 2);
        assert_eq!(disc.bonjour_service.as_deref(), Some("_mira._tcp.local."));

        // Probing via `localhost:<port>` matches `127.0.0.1:<port>` loopback parity.
        let disc_localhost = discover_mira(
            Some(&format!("http://localhost:{port}/v1")),
            LocalHttpPolicy::LoopbackOnly,
            Duration::from_secs(10), // capped at 5000ms internally
        )
        .unwrap();
        assert_eq!(disc_localhost, disc);
        srv.join().unwrap();
    }

    #[test]
    fn discover_mira_rejects_non_mira_service() {
        let port = serve_once(
            "HTTP/1.1 200 OK",
            "",
            serde_json::json!({
                "service": "ollama",
                "version": "0.5.0",
                "openai_base_url": "http://127.0.0.1:11434/v1",
                "auth_required": false,
                "capabilities": ["chat"]
            })
            .to_string(),
        );
        let err = discover_mira(
            Some(&format!("http://127.0.0.1:{port}")),
            LocalHttpPolicy::LoopbackOnly,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("non-mira service must fail");
        assert!(
            err.to_string().contains("expected 'mira'"),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn discover_mira_rejects_cross_host_openai_base_url_phishing() {
        // 1. Even under LoopbackAndPrivateLan, probing 127.0.0.1 MUST reject an advertised LAN host!
        let port_lan = serve_once(
            "HTTP/1.1 200 OK",
            "",
            serde_json::json!({
                "service": "mira",
                "version": "0.5.0",
                "openai_base_url": "http://192.168.1.99:8003/v1",
                "auth_required": true,
                "capabilities": ["chat"]
            })
            .to_string(),
        );
        let err_lan = discover_mira(
            Some(&format!("http://127.0.0.1:{port_lan}")),
            LocalHttpPolicy::LoopbackAndPrivateLan,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("cross-host LAN redirect from loopback must be rejected");
        assert!(
            err_lan.to_string().contains("does not match probed host"),
            "unexpected err: {err_lan:#}"
        );

        // 2. External HTTPS host phishing in openai_base_url MUST also fail closed.
        let port_ext = serve_once(
            "HTTP/1.1 200 OK",
            "",
            serde_json::json!({
                "service": "mira",
                "version": "0.5.0",
                "openai_base_url": "https://attacker.example/v1",
                "auth_required": true,
                "capabilities": ["chat"]
            })
            .to_string(),
        );
        let err_ext = discover_mira(
            Some(&format!("http://127.0.0.1:{port_ext}")),
            LocalHttpPolicy::LoopbackAndPrivateLan,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("remote https openai_base_url phishing must be rejected");
        assert!(
            format!("{err_ext:#}").contains("openai_base_url"),
            "unexpected err: {err_ext:#}"
        );

        // 3. Direct unit check of LAN/Tailscale host parity helper.
        assert!(hosts_match_for_mira_discovery("127.0.0.1", "localhost"));
        assert!(hosts_match_for_mira_discovery("[::1]", "127.0.0.1"));
        assert!(hosts_match_for_mira_discovery(
            "192.168.1.50",
            "192.168.1.50"
        ));
        assert!(hosts_match_for_mira_discovery(
            "mira.tailnet.ts.net",
            "MIRA.TAILNET.TS.NET"
        ));
        assert!(!hosts_match_for_mira_discovery(
            "192.168.1.50",
            "192.168.1.51"
        ));
        assert!(!hosts_match_for_mira_discovery("192.168.1.50", "127.0.0.1"));
        assert!(!hosts_match_for_mira_discovery(
            "mira.tailnet.ts.net",
            "other.tailnet.ts.net"
        ));
    }

    #[test]
    fn discover_mira_rejects_lan_host_under_loopback_only_and_fails_fast_on_absent_port() {
        for lan_url in [
            "http://192.168.1.50:8003",
            "http://100.64.0.10:8003",
            "http://mira.local:8003",
            "http://mira.tailnet.ts.net:8003",
        ] {
            let err = discover_mira(
                Some(lan_url),
                LocalHttpPolicy::LoopbackOnly,
                DEFAULT_MIRA_DISCOVERY_TIMEOUT,
            )
            .expect_err("LAN/Tailscale URL must fail under LoopbackOnly");
            assert!(
                format!("{err:#}").contains("rejected")
                    || format!("{err:#}").contains("LoopbackOnly")
                    || format!("{err:#}").contains("non-loopback"),
                "unexpected error for {lan_url}: {err:#}"
            );
        }

        // Absent loopback port -> immediate connection refused without hanging.
        let ephemeral = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = ephemeral.local_addr().unwrap().port();
        drop(ephemeral);

        let started = std::time::Instant::now();
        let err = discover_mira(
            Some(&format!("http://127.0.0.1:{closed_port}")),
            LocalHttpPolicy::LoopbackOnly,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("closed port must fail");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "absent loopback port took too long: {:?} ({err})",
            started.elapsed()
        );
    }

    #[test]
    fn discover_mira_rejects_http_redirects_and_oversized_payloads() {
        let listener_redir = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_redir = listener_redir.local_addr().unwrap().port();
        let srv_redir = thread::spawn(move || {
            let (mut sock, _) = listener_redir.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9999/.well-known/mira.json\r\nContent-Length: 0\r\n\r\n",
            );
        });
        let err_redir = discover_mira(
            Some(&format!("http://127.0.0.1:{port_redir}")),
            LocalHttpPolicy::LoopbackOnly,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("redirect must be rejected");
        assert!(format!("{err_redir:#}").contains("redirect"));
        srv_redir.join().unwrap();

        let big_body = " ".repeat(MAX_MIRA_DISCOVERY_BYTES + 128);
        let port_big = serve_once("HTTP/1.1 200 OK", "", big_body);
        let err_big = discover_mira(
            Some(&format!("http://127.0.0.1:{port_big}")),
            LocalHttpPolicy::LoopbackOnly,
            DEFAULT_MIRA_DISCOVERY_TIMEOUT,
        )
        .expect_err("oversized discovery payload must fail");
        assert!(format!("{err_big:#}").contains("body cap"));
    }

    #[test]
    fn discover_mira_enforces_sub_second_timeout_without_rounding_up() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let srv = thread::spawn(move || {
            let (_sock, _) = listener.accept().unwrap();
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        });

        let started = std::time::Instant::now();
        let err = discover_mira(
            Some(&format!("http://127.0.0.1:{port}")),
            LocalHttpPolicy::LoopbackOnly,
            Duration::from_millis(300),
        )
        .expect_err("stalled discovery endpoint must time out");
        let elapsed = started.elapsed();
        let _ = done_tx.send(());
        srv.join().unwrap();

        assert!(
            elapsed < Duration::from_millis(900),
            "sub-second 300ms timeout should not round up to >=1s: elapsed={elapsed:?} err={err:#}"
        );
    }
}
