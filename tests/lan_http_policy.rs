//! Regression & security-boundary tests for opt-in private LAN & Tailscale HTTP endpoints (#93, #157).

use lumen::{
    LocalHttpPolicy, LocalOpenAiConfig, LocalOpenAiWorker, ValidatedEndpoint,
    agent::{
        compaction::ModelMessage,
        loop_engine::validate_request_basics,
        provider::{
            HttpTransport as ProviderHttpTransport, HybridHttpTransport,
            normalize_provider_endpoint, normalize_provider_endpoint_with_policy,
            stream_model_turn,
        },
        types::{
            AgentProviderConfig, AgentRunMode, ApprovalPolicy, ContextAttachment,
            ProviderApiFormat, RunRequest, ThinkingLevel,
        },
    },
    is_allowed_http_base_url, is_allowed_local_http_host, is_local_or_private_lan_ip,
    is_private_lan_ip,
    local_openai::list_models_for_url_with_policy,
    net::{
        HttpStreamRequest, LoopbackHttpPool, ProviderApiFormat as NetApiFormat, ResponseLimits,
        endpoint::{is_tailscale_ip, is_valid_tailscale_magicdns_host},
        is_loopback_base_url, normalize_models_endpoint, normalize_models_endpoint_with_policy,
        parse_local_http_with_policy, parse_loopback_http,
    },
    validate_local_http_url, validate_local_http_url_syntax, validate_loopback_url,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener},
    sync::atomic::AtomicBool,
    thread,
};

#[test]
fn loopback_endpoints_allowed_under_both_policies() {
    for url in [
        "http://127.0.0.1:11434/v1",
        "http://127.0.0.1:8000",
        "http://localhost:8080/v1",
        "http://LOCALHOST:11434/api/v1",
        "http://[::1]:11434/v1",
    ] {
        assert!(is_loopback_base_url(url), "expected loopback: {url}");
        for policy in [
            LocalHttpPolicy::LoopbackOnly,
            LocalHttpPolicy::LoopbackAndPrivateLan,
        ] {
            assert!(
                is_allowed_http_base_url(url, policy),
                "expected allowed under {policy:?}: {url}"
            );
            assert!(
                validate_local_http_url_syntax(url, policy).is_ok(),
                "expected syntax ok under {policy:?}: {url}"
            );
            assert!(
                validate_local_http_url(url, policy).is_ok(),
                "expected validated endpoint ok under {policy:?}: {url}"
            );
            assert!(
                parse_local_http_with_policy(url, policy).is_ok(),
                "expected parsed endpoint ok under {policy:?}: {url}"
            );
            assert!(
                normalize_provider_endpoint_with_policy(url, ProviderApiFormat::OpenAiChat, policy)
                    .is_ok(),
                "expected provider normalize ok under {policy:?}: {url}"
            );
            assert!(
                normalize_models_endpoint_with_policy(url, policy).is_ok(),
                "expected models normalize ok under {policy:?}: {url}"
            );
        }
    }

    for ip_str in ["127.0.0.1", "::1"] {
        let ip: IpAddr = ip_str.parse().unwrap();
        assert!(!is_private_lan_ip(ip));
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
fn private_lan_rfc1918_tailscale_ula_mdns_and_magicdns_require_opt_in() {
    let lan_ip_urls = [
        ("http://10.0.0.5:11434/v1", "10.0.0.5", false),
        ("http://100.64.0.0:11434/v1", "100.64.0.0", true),
        ("http://100.64.0.1:11434/v1", "100.64.0.1", true),
        ("http://100.127.255.254:8000/v1", "100.127.255.254", true),
        ("http://172.16.0.1:8000/v1", "172.16.0.1", false),
        ("http://172.31.255.254:8000/v1", "172.31.255.254", false),
        ("http://192.168.1.100:11434/v1", "192.168.1.100", false),
        ("http://[fd12:3456::1]:11434/v1", "[fd12:3456::1]", false),
        (
            "http://[fd7a:115c:a1e0::1]:11434/v1",
            "[fd7a:115c:a1e0::1]",
            true,
        ),
        ("http://[fc00::1]:8000", "[fc00::1]", false),
        (
            "http://[::ffff:100.64.0.1]:8000/v1",
            "[::ffff:100.64.0.1]",
            true,
        ),
        (
            "http://[::ffff:192.168.1.100]:8000/v1",
            "[::ffff:192.168.1.100]",
            false,
        ),
    ];

    for (url, host, expect_tailscale) in lan_ip_urls {
        // Strictly rejected under default LoopbackOnly policy.
        assert!(
            !is_loopback_base_url(url),
            "LAN URL must not match LoopbackOnly: {url}"
        );
        assert!(
            !is_allowed_local_http_host(host, LocalHttpPolicy::LoopbackOnly),
            "LAN host must fail LoopbackOnly: {host}"
        );
        assert!(validate_loopback_url(url).is_err());
        assert!(parse_loopback_http(url).is_err());
        assert!(normalize_provider_endpoint(url, ProviderApiFormat::OpenAiChat).is_err());
        assert!(normalize_models_endpoint(url).is_err());
        assert!(validate_local_http_url_syntax(url, LocalHttpPolicy::LoopbackOnly).is_err());

        // Accepted when LoopbackAndPrivateLan is explicitly enabled.
        assert!(
            is_allowed_local_http_host(host, LocalHttpPolicy::LoopbackAndPrivateLan),
            "LAN host must pass LoopbackAndPrivateLan: {host}"
        );
        assert!(
            is_allowed_http_base_url(url, LocalHttpPolicy::LoopbackAndPrivateLan),
            "LAN URL must pass syntax check under LoopbackAndPrivateLan: {url}"
        );
        assert!(
            validate_local_http_url_syntax(url, LocalHttpPolicy::LoopbackAndPrivateLan).is_ok(),
            "LAN URL syntax validation must pass: {url}"
        );
        let parsed =
            parse_local_http_with_policy(url, LocalHttpPolicy::LoopbackAndPrivateLan).unwrap();
        assert_eq!(parsed.addrs.len(), 1);
        assert!(is_private_lan_ip(parsed.addrs[0].ip()));
        assert_eq!(
            is_tailscale_ip(parsed.addrs[0].ip()),
            expect_tailscale,
            "unexpected is_tailscale_ip for {url}"
        );

        let validated =
            validate_local_http_url(url, LocalHttpPolicy::LoopbackAndPrivateLan).unwrap();
        assert!(matches!(validated, ValidatedEndpoint::Http { .. }));

        assert!(
            normalize_provider_endpoint_with_policy(
                url,
                ProviderApiFormat::OpenAiChat,
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .is_ok()
        );
        assert!(
            normalize_models_endpoint_with_policy(url, LocalHttpPolicy::LoopbackAndPrivateLan)
                .is_ok()
        );
    }

    // mDNS `.local` and Tailscale MagicDNS `*.ts.net` hostnames:
    // rejected under LoopbackOnly, accepted syntactically under LoopbackAndPrivateLan.
    for (host_url, host_only, is_magicdns) in [
        ("http://ollama.local:11434/v1", "ollama.local", false),
        ("http://mac-studio.local:8000", "mac-studio.local", false),
        (
            "http://ollama.home.local:11434/v1/",
            "ollama.home.local",
            false,
        ),
        (
            "http://home.tailnet.ts.net:11434/v1",
            "home.tailnet.ts.net",
            true,
        ),
        ("http://box.ts.net:8000", "box.ts.net", true),
        (
            "http://GPU-1.TAILNET.TS.NET:11434/v1/",
            "GPU-1.TAILNET.TS.NET",
            true,
        ),
    ] {
        assert_eq!(
            is_valid_tailscale_magicdns_host(host_only),
            is_magicdns,
            "unexpected MagicDNS classification for {host_only}"
        );
        assert!(!is_allowed_local_http_host(
            host_only,
            LocalHttpPolicy::LoopbackOnly
        ));
        assert!(is_allowed_local_http_host(
            host_only,
            LocalHttpPolicy::LoopbackAndPrivateLan
        ));
        assert!(!is_allowed_http_base_url(
            host_url,
            LocalHttpPolicy::LoopbackOnly
        ));
        assert!(validate_local_http_url_syntax(host_url, LocalHttpPolicy::LoopbackOnly).is_err());
        assert!(normalize_provider_endpoint(host_url, ProviderApiFormat::OpenAiChat).is_err());

        assert!(is_allowed_http_base_url(
            host_url,
            LocalHttpPolicy::LoopbackAndPrivateLan
        ));
        assert!(
            validate_local_http_url_syntax(host_url, LocalHttpPolicy::LoopbackAndPrivateLan)
                .is_ok()
        );
        assert!(
            normalize_provider_endpoint_with_policy(
                host_url,
                ProviderApiFormat::OpenAiChat,
                LocalHttpPolicy::LoopbackAndPrivateLan
            )
            .is_ok()
        );
        assert!(
            normalize_models_endpoint_with_policy(host_url, LocalHttpPolicy::LoopbackAndPrivateLan)
                .is_ok()
        );
    }
}

#[test]
fn public_link_local_imds_unspecified_and_malformed_urls_always_rejected() {
    let always_rejected = [
        // Public IPv4 & RFC1918 boundary neighbors
        "http://8.8.8.8:8000/v1",
        "http://1.1.1.1:8000/v1",
        "http://172.15.0.1:8000/v1",
        "http://172.32.0.1:8000/v1",
        "http://192.169.1.1:8000/v1",
        // Public IPv6
        "http://[2001:4860:4860::8888]:8000/v1",
        // Cloud IMDS & link-local (IPv4, IPv6, IPv4-mapped)
        "http://169.254.169.254/latest/meta-data",
        "http://169.254.0.1:8000/v1",
        "http://[fe80::1]:8000/v1",
        "http://[::ffff:169.254.169.254]:8000/v1",
        "http://[::ffff:8.8.8.8]:8000/v1",
        // CGNAT boundary neighbors, unspecified, multicast, broadcast, documentation
        "http://100.63.255.255:8000/v1",
        "http://100.128.0.0:8000/v1",
        "http://[::ffff:100.63.255.255]:8000/v1",
        "http://[::ffff:100.128.0.0]:8000/v1",
        "http://0.0.0.0:8000/v1",
        "http://[::]:8000/v1",
        "http://224.0.0.1:8000/v1",
        "http://255.255.255.255:8000/v1",
        "http://[ff02::1]:8000/v1",
        "http://192.0.2.1:8000/v1",
        // Public domains, malformed mDNS, & malformed Tailscale MagicDNS
        "http://example.com/v1",
        "http://ollama.local.evil.com/v1",
        "http://localhost.evil.com/v1",
        "http://ts.net:8000/v1",
        "http://.ts.net:8000/v1",
        "http://evil.ts.net.com:8000/v1",
        "http://foo.ts.net.evil.com:8000/v1",
        "http://home..ts.net:8000/v1",
        "http://home.tailnet.ts.net.:8000/v1",
        "http://-bad.ts.net:8000/v1",
        "http://bad-.ts.net:8000/v1",
        "http://bad_name.ts.net:8000/v1",
        "http://.local:8000/v1",
        "http://local:8000/v1",
        "http://ollama..local:8000/v1",
        "http://ollama.local.:8000/v1",
        "http://-bad.local:8000/v1",
        "http://bad-.local:8000/v1",
        // Userinfo, query, fragment, traversal, control/backslash, port 0
        "http://user:pass@192.168.1.2/v1",
        "http://user:pass@100.64.0.1:8000/v1",
        "http://user:pass@home.tailnet.ts.net:8000/v1",
        "http://user@127.0.0.1:8000/v1",
        "http://192.168.1.2:8000/v1?x=1",
        "http://192.168.1.2:8000/v1#frag",
        "http://192.168.1.2:8000/v1/../secret",
        "http://192.168.1.2:0/v1",
        "http://192.168.1.2:8000/v1\r\nX-Injected: 1",
        "http://192.168.1.2:8000/v1\\evil",
    ];

    for url in always_rejected {
        for policy in [
            LocalHttpPolicy::LoopbackOnly,
            LocalHttpPolicy::LoopbackAndPrivateLan,
        ] {
            assert!(
                !is_allowed_http_base_url(url, policy),
                "URL must ALWAYS be rejected under {policy:?}: {url}"
            );
            assert!(
                validate_local_http_url_syntax(url, policy).is_err(),
                "syntax check must reject under {policy:?}: {url}"
            );
            assert!(
                validate_local_http_url(url, policy).is_err(),
                "validate_local_http_url must reject under {policy:?}: {url}"
            );
            assert!(
                parse_local_http_with_policy(url, policy).is_err(),
                "parse_local_http_with_policy must reject under {policy:?}: {url}"
            );
            assert!(
                normalize_provider_endpoint_with_policy(url, ProviderApiFormat::OpenAiChat, policy)
                    .is_err(),
                "normalize_provider_endpoint_with_policy must reject under {policy:?}: {url}"
            );
            assert!(
                lumen::net::normalize_provider_endpoint_with_policy(
                    url,
                    NetApiFormat::AnthropicMessages,
                    policy
                )
                .is_err(),
                "lumen_net normalize must reject under {policy:?}: {url}"
            );
        }
    }
}

fn read_http_request(stream: &mut impl Read) -> (String, Vec<String>, Vec<u8>) {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    reader.read_line(&mut req_line).unwrap();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap();
        }
        headers.push(trimmed.to_owned());
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).unwrap();
    }
    (req_line.trim().to_owned(), headers, body)
}

#[test]
fn loopback_http_pool_and_worker_work_under_lan_policy_and_refuse_redirects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        // 1) Pool keep-alive GET /v1/models (200) + GET /redirect (302) on same or next conn.
        // 2) LocalOpenAiWorker GET /v1/models (200) + POST /v1/embeddings (200).
        // 3) LocalOpenAiWorker GET /redir/v1/models (302 redirect -> refused).
        // 4) Agent HybridHttpTransport POST /v1/chat/completions (200 SSE).
        // 5) Agent HybridHttpTransport POST /redir/v1/chat/completions (302 redirect -> refused).
        let mut handled = 0usize;
        while handled < 6 {
            let (mut stream, _) = listener.accept().unwrap();
            let (req_line, _headers, body) = read_http_request(&mut stream);
            handled += 1;
            let reply = if req_line.contains("/redir") {
                "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
            } else if req_line.starts_with("GET /v1/models ") {
                let payload = r#"{"data":[{"id":"qwen3-embed"}]}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                )
            } else if req_line.starts_with("POST /v1/embeddings ") {
                let v = [1.0_f32; 8];
                let payload =
                    serde_json::to_string(&serde_json::json!({"data":[{"index":0,"embedding":v}]}))
                        .unwrap();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                )
            } else if req_line.starts_with("POST /v1/chat/completions ") {
                let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(
                    body_json["chat_template_kwargs"]["enable_thinking"],
                    serde_json::json!(false)
                );
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"LAN OK\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                )
            } else {
                panic!("unexpected request line: {req_line}");
            };
            stream.write_all(reply.as_bytes()).unwrap();
            let _ = stream.flush();
        }
    });

    let cancel = AtomicBool::new(false);

    // 1. LoopbackHttpPool with LoopbackAndPrivateLan handles live TCP & rejects 302 redirect.
    let lan_pool = LoopbackHttpPool::new_with_policy(
        4,
        ResponseLimits::default(),
        LocalHttpPolicy::LoopbackAndPrivateLan,
    );
    assert_eq!(lan_pool.policy(), LocalHttpPolicy::LoopbackAndPrivateLan);
    let resp = lan_pool
        .send_request(
            &HttpStreamRequest::get(format!("http://127.0.0.1:{port}/v1/models"), vec![]),
            &cancel,
        )
        .unwrap();
    assert_eq!(resp.status, 200);
    assert!(String::from_utf8_lossy(&resp.body).contains("qwen3-embed"));

    let redir_err = lan_pool
        .send_request(
            &HttpStreamRequest::get(format!("http://127.0.0.1:{port}/redir"), vec![]),
            &cancel,
        )
        .unwrap_err();
    assert!(
        redir_err.to_string().contains("redirect"),
        "expected redirect refusal, got: {redir_err:#}"
    );

    // Default LoopbackOnly pool refuses private LAN URLs before connecting.
    let strict_pool = LoopbackHttpPool::default();
    assert!(
        strict_pool
            .send_request(
                &HttpStreamRequest::get("http://192.168.1.100:11434/v1/models", vec![]),
                &cancel
            )
            .is_err()
    );
    // Even LAN pool refuses IMDS / public IPs before connecting.
    assert!(
        lan_pool
            .send_request(
                &HttpStreamRequest::get("http://169.254.169.254/latest/meta-data", vec![]),
                &cancel
            )
            .is_err()
    );

    // 2. LocalOpenAiWorker + list_models_for_url_with_policy under LoopbackAndPrivateLan.
    let models = list_models_for_url_with_policy(
        &format!("http://127.0.0.1:{port}/v1"),
        LocalHttpPolicy::LoopbackAndPrivateLan,
    )
    .unwrap();
    assert_eq!(models, vec!["qwen3-embed"]);

    let cfg = LocalOpenAiConfig::new(format!("http://127.0.0.1:{port}/v1"), "qwen3-embed")
        .with_allow_lan_http(true);
    let worker = LocalOpenAiWorker::new(&cfg).unwrap();
    let (sig, dims) = worker.probe().unwrap();
    assert_eq!(sig, "openai-local:qwen3-embed@8");
    assert_eq!(dims, 8);

    // Redirect refusal in LocalOpenAiWorker even with allow_lan_http = true.
    let redir_worker = LocalOpenAiWorker::new(
        &LocalOpenAiConfig::new(format!("http://127.0.0.1:{port}/redir/v1"), "qwen3-embed")
            .with_allow_lan_http(true),
    )
    .unwrap();
    let err = redir_worker.list_models().unwrap_err();
    assert!(
        err.to_string().to_ascii_lowercase().contains("redirect"),
        "expected redirect refusal, got: {err:#}"
    );

    // 3. Agent HybridHttpTransport + stream_model_turn with allow_lan_http = true.
    let transport = HybridHttpTransport::new(None);
    let provider = AgentProviderConfig {
        id: "lan-ollama".into(),
        name: "LAN Ollama".into(),
        base_url: format!("http://127.0.0.1:{port}/v1"),
        model: "qwen3".into(),
        api_key: None,
        api_format: ProviderApiFormat::OpenAiChat,
        allow_lan_http: true,
    };
    let mut streamed = String::new();
    let turn = stream_model_turn(
        &transport,
        &provider,
        "system",
        &[ModelMessage::text("user", "ping")],
        &[],
        ThinkingLevel::Off,
        &cancel,
        &mut |delta| {
            if let lumen::agent::provider::StreamDelta::Text(t) = delta {
                streamed.push_str(t);
            }
        },
    )
    .unwrap();
    assert_eq!(turn.text, "LAN OK");
    assert_eq!(streamed, "LAN OK");

    // Verify HybridHttpTransport enforces per-request policy on raw HttpStreamRequest too.
    let bad_req = lumen::agent::provider::HttpStreamRequest {
        url: "http://192.168.1.50:11434/v1/chat/completions".into(),
        headers: vec![],
        body: vec![],
        timeout_secs: 5,
        local_http_policy: LocalHttpPolicy::LoopbackOnly,
    };
    assert!(
        ProviderHttpTransport::post_stream(&transport, &bad_req, &cancel, &mut |_| Ok(true))
            .is_err()
    );

    server.join().unwrap();
}

#[test]
fn agent_provider_config_serde_and_validate_request_basics_respect_allow_lan_http() {
    // Omitted `allow_lan_http` deserializes to false (100% backward compatible).
    let legacy: AgentProviderConfig = serde_json::from_str(
        r#"{"id":"p1","name":"LAN","base_url":"http://192.168.1.100:11434/v1","model":"qwen3"}"#,
    )
    .unwrap();
    assert!(!legacy.allow_lan_http);
    assert_eq!(legacy.local_http_policy(), LocalHttpPolicy::LoopbackOnly);

    let req_blocked = RunRequest {
        session_id: None,
        prompt: "hello".into(),
        mode: AgentRunMode::LauncherQuick,
        approval_policy: ApprovalPolicy::Ask,
        thinking_level: ThinkingLevel::Auto,
        workspace_dir: None,
        provider: legacy.clone(),
        context: ContextAttachment::default(),
        max_steps: None,
        locale: None,
        web_search: None,
    };
    assert!(validate_request_basics(&req_blocked).is_err());

    // Opt-in `allow_lan_http: true` passes request validation for RFC1918 & `.local`.
    let opt_in: AgentProviderConfig = serde_json::from_str(
        r#"{"id":"p1","name":"LAN","base_url":"http://192.168.1.100:11434/v1","model":"qwen3","allow_lan_http":true}"#,
    )
    .unwrap();
    assert!(opt_in.allow_lan_http);
    assert_eq!(
        opt_in.local_http_policy(),
        LocalHttpPolicy::LoopbackAndPrivateLan
    );
    let req_ok = RunRequest {
        provider: opt_in,
        ..req_blocked.clone()
    };
    assert!(validate_request_basics(&req_ok).is_ok());

    let mut mdns_req = req_blocked.clone();
    mdns_req.provider.base_url = "http://mac-studio.local:11434/v1".into();
    mdns_req.provider.allow_lan_http = true;
    assert!(validate_request_basics(&mdns_req).is_ok());

    for ts_url in [
        "http://100.64.0.1:11434/v1",
        "http://[fd7a:115c:a1e0::1]:11434/v1",
        "http://home.tailnet.ts.net:11434/v1",
    ] {
        let mut ts_blocked = req_blocked.clone();
        ts_blocked.provider.base_url = ts_url.into();
        ts_blocked.provider.allow_lan_http = false;
        assert!(
            validate_request_basics(&ts_blocked).is_err(),
            "Tailscale HTTP URL must be rejected when allow_lan_http is false: {ts_url}"
        );

        let mut ts_opt_in = ts_blocked;
        ts_opt_in.provider.allow_lan_http = true;
        assert!(
            validate_request_basics(&ts_opt_in).is_ok(),
            "Tailscale HTTP URL must pass validate_request_basics when allow_lan_http is true: {ts_url}"
        );
    }

    // Public IP, CGNAT boundaries, malformed MagicDNS, & IMDS still fail request validation even when allow_lan_http is true.
    for forbidden in [
        "http://169.254.169.254/v1",
        "http://100.63.255.255:11434/v1",
        "http://100.128.0.0:11434/v1",
        "http://ts.net:11434/v1",
        "http://evil.ts.net.com:11434/v1",
        "http://8.8.8.8:8000/v1",
        "http://0.0.0.0:8000/v1",
        "http://example.com/v1",
    ] {
        let mut bad = req_blocked.clone();
        bad.provider.base_url = forbidden.into();
        bad.provider.allow_lan_http = true;
        assert!(
            validate_request_basics(&bad).is_err(),
            "forbidden URL must fail validate_request_basics: {forbidden}"
        );
    }

    // LocalOpenAiConfig serde backward compatibility.
    let legacy_embed: LocalOpenAiConfig =
        serde_json::from_str(r#"{"url":"http://127.0.0.1:8000/v1","model":"bge-m3"}"#).unwrap();
    assert!(!legacy_embed.allow_lan_http);
    let opt_in_embed: LocalOpenAiConfig = serde_json::from_str(
        r#"{"url":"http://192.168.1.100:8000/v1","model":"bge-m3","allow_lan_http":true}"#,
    )
    .unwrap();
    assert!(opt_in_embed.allow_lan_http);
}
