//! Integration, invariant (`INV-48`), and regression tests for `lumen-net`.

use lumen_net::{
    HttpStreamRequest, HttpTransport, LoopbackHttpPool, ProviderApiFormat, ProviderSseEvent,
    ResponseLimits, SseParser, StreamFormat, StreamSniffer, ThinkDelta, ThinkTagSplitter,
    decode_anthropic_sse_frame, decode_openai_sse_frame, is_loopback_base_url,
    normalize_models_endpoint, normalize_provider_endpoint, parse_loopback_http,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

#[test]
fn normalize_provider_endpoint_preserves_versioned_suffixes_without_mangling() {
    // Standard OpenAI / local loopback
    assert_eq!(
        normalize_provider_endpoint("https://api.openai.com", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint("https://api.openai.com/v1/", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint("http://127.0.0.1:8000", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "http://127.0.0.1:8000/v1/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint("http://[::1]:11434/v1", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "http://[::1]:11434/v1/chat/completions"
    );

    // Versioned prefixes that MUST NOT get an extra `/v1` inserted:
    // Volcengine Ark (`/api/v3`), Zhipu GLM (`/api/paas/v4`), Gemini OpenAI compat (`/v1beta/openai`), OpenRouter (`/api/v1`)
    assert_eq!(
        normalize_provider_endpoint(
            "https://ark.cn-beijing.volces.com/api/v3",
            ProviderApiFormat::OpenAiChat
        )
        .unwrap(),
        "https://ark.cn-beijing.volces.com/api/v3/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint(
            "https://open.bigmodel.cn/api/paas/v4/",
            ProviderApiFormat::OpenAiChat
        )
        .unwrap(),
        "https://open.bigmodel.cn/api/paas/v4/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            ProviderApiFormat::OpenAiChat
        )
        .unwrap(),
        "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint(
            "https://openrouter.ai/api/v1/chat/completions",
            ProviderApiFormat::OpenAiChat
        )
        .unwrap(),
        "https://openrouter.ai/api/v1/chat/completions"
    );

    // Anthropic Messages
    assert_eq!(
        normalize_provider_endpoint(
            "https://api.anthropic.com",
            ProviderApiFormat::AnthropicMessages
        )
        .unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        normalize_provider_endpoint(
            "https://proxy.example.com/api/v3",
            ProviderApiFormat::AnthropicMessages
        )
        .unwrap(),
        "https://proxy.example.com/api/v3/messages"
    );
    assert_eq!(
        normalize_models_endpoint("https://open.bigmodel.cn/api/paas/v4").unwrap(),
        "https://open.bigmodel.cn/api/paas/v4/models"
    );

    // Reject insecure remote HTTP, userinfo, query/fragment, and path traversal
    assert!(
        normalize_provider_endpoint("http://example.com/v1", ProviderApiFormat::OpenAiChat)
            .is_err()
    );
    assert!(
        normalize_provider_endpoint(
            "https://user:pass@api.openai.com/v1",
            ProviderApiFormat::OpenAiChat
        )
        .is_err()
    );
    assert!(
        normalize_provider_endpoint(
            "https://api.openai.com/v1?x=1",
            ProviderApiFormat::OpenAiChat
        )
        .is_err()
    );
    assert!(
        normalize_provider_endpoint(
            "https://api.openai.com/v1/../etc",
            ProviderApiFormat::OpenAiChat
        )
        .is_err()
    );
    assert!(is_loopback_base_url("http://127.0.0.1:8000/v1"));
    assert!(is_loopback_base_url("http://[::1]:8000/v1"));
    assert!(is_loopback_base_url("http://localhost:8000/v1"));
    assert!(!is_loopback_base_url("http://192.168.1.10:8000/v1"));
    assert!(parse_loopback_http("http://192.168.1.10:8000/v1").is_err());
}

#[test]
fn sse_parser_handles_bom_crlf_done_openai_error_and_anthropic_thinking_signature() {
    let mut parser = SseParser::new(true);
    let raw = concat!(
        "\u{FEFF}: keep-alive comment\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
        "data: {\"error\":{\"message\":\"rate limit exceeded\",\"type\":\"rate_limit\",\"code\":\"429\"}}\r\n\r\n",
        "data: [DONE]\n\n"
    );
    // Feed in tiny odd-sized slices to stress CRLF & BOM boundary splits.
    let mut frames = Vec::new();
    for chunk in raw.as_bytes().chunks(3) {
        frames.extend(parser.push(chunk).unwrap());
    }
    if let Some(tail) = parser.finish().unwrap() {
        frames.push(tail);
    }
    assert_eq!(frames.len(), 4);

    assert_eq!(
        decode_openai_sse_frame(&frames[0]).unwrap(),
        vec![ProviderSseEvent::TextDelta("Hel".into())]
    );
    assert_eq!(
        decode_openai_sse_frame(&frames[1]).unwrap(),
        vec![ProviderSseEvent::TextDelta("lo".into())]
    );
    assert_eq!(
        decode_openai_sse_frame(&frames[2]).unwrap(),
        vec![ProviderSseEvent::ProviderError {
            message: "rate limit exceeded".into(),
            kind: Some("rate_limit".into()),
            code: Some("429".into()),
        }]
    );
    assert_eq!(
        decode_openai_sse_frame(&frames[3]).unwrap(),
        vec![ProviderSseEvent::Done]
    );

    // Anthropic thinking + signature_delta + text_delta + message_stop
    let mut anth = SseParser::new(true);
    let anth_raw = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"step 1\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\" -> step 2\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"EqQBCgIYAhIM...\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Final answer\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let anth_frames = anth.push(anth_raw.as_bytes()).unwrap();
    assert_eq!(anth_frames.len(), 5);
    assert_eq!(
        decode_anthropic_sse_frame(&anth_frames[0]).unwrap(),
        vec![ProviderSseEvent::ThinkingDelta("step 1".into())]
    );
    assert_eq!(
        decode_anthropic_sse_frame(&anth_frames[1]).unwrap(),
        vec![ProviderSseEvent::ThinkingDelta(" -> step 2".into())]
    );
    assert_eq!(
        decode_anthropic_sse_frame(&anth_frames[2]).unwrap(),
        vec![ProviderSseEvent::SignatureDelta("EqQBCgIYAhIM...".into())]
    );
    assert_eq!(
        decode_anthropic_sse_frame(&anth_frames[3]).unwrap(),
        vec![ProviderSseEvent::TextDelta("Final answer".into())]
    );
    assert_eq!(
        decode_anthropic_sse_frame(&anth_frames[4]).unwrap(),
        vec![ProviderSseEvent::Done]
    );
}

#[test]
fn stream_sniffer_captures_html_errors_and_think_splitter_handles_split_tags() {
    let mut sniffer = StreamSniffer::default();
    let frames = sniffer
        .push(b"<html><body><h1>502 Bad Gateway</h1></body></html>")
        .unwrap();
    assert!(frames.is_empty());
    assert_eq!(sniffer.detected_format(), Some(StreamFormat::RawText));
    assert!(
        std::str::from_utf8(sniffer.raw_bytes())
            .unwrap()
            .contains("502 Bad Gateway")
    );

    let mut splitter = ThinkTagSplitter::new();
    let mut deltas = Vec::new();
    for piece in ["<thi", "nk>plan", "ning</th", "ink>\n\nHello"] {
        deltas.extend(splitter.push(piece));
    }
    if let Some(tail) = splitter.finish() {
        deltas.push(tail);
    }
    let thinking: String = deltas
        .iter()
        .filter_map(|d| match d {
            ThinkDelta::Thinking(s) => Some(s.as_str()),
            ThinkDelta::Text(_) => None,
        })
        .collect();
    let text: String = deltas
        .iter()
        .filter_map(|d| match d {
            ThinkDelta::Text(s) => Some(s.as_str()),
            ThinkDelta::Thinking(_) => None,
        })
        .collect();
    assert_eq!(thinking, "planning");
    assert_eq!(text, "Hello");
}

#[test]
fn inv48_loopback_pool_rejects_truncated_chunked_trailer_and_accepts_valid_trailers() {
    // 1. Truncated chunked response: ends right after `0\r\n` WITHOUT terminating `\r\n`.
    let listener_bad = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_bad = listener_bad.local_addr().unwrap().port();
    let server_bad = thread::spawn(move || {
        let (mut sock, _) = listener_bad.accept().unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = sock.read(&mut req_buf);
        let resp = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n";
        sock.write_all(resp).unwrap();
        // Close immediately without final CRLF!
    });

    let pool = LoopbackHttpPool::default();
    let cancel = AtomicBool::new(false);
    let req = HttpStreamRequest::get(format!("http://127.0.0.1:{port_bad}/v1/models"), vec![]);
    let err = pool
        .send_request(&req, &cancel)
        .expect_err("INV-48: must reject truncated chunked trailer");
    assert!(
        err.to_string()
            .contains("truncated chunked response trailer"),
        "unexpected error: {err}"
    );
    server_bad.join().unwrap();

    // 2. Valid chunked response with trailer header + terminating `\r\n`.
    let listener_ok = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_ok = listener_ok.local_addr().unwrap().port();
    let server_ok = thread::spawn(move || {
        let (mut sock, _) = listener_ok.accept().unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = sock.read(&mut req_buf);
        let resp = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\nX-Checksum: abc\r\n\r\n";
        sock.write_all(resp).unwrap();
    });

    let req_ok = HttpStreamRequest::get(format!("http://127.0.0.1:{port_ok}/v1/models"), vec![]);
    let resp = pool.send_request(&req_ok, &cancel).unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body, b"hello world");
    server_ok.join().unwrap();
}

#[test]
fn loopback_pool_reuses_keep_alive_connection_rejects_redirects_and_captures_html_502() {
    // 1. Keep-alive reuse: server counts accepted TCP connections (must be 1 for 2 requests).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);
    let server = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut buf = [0u8; 2048];
        for i in 0..2 {
            let n = sock.read(&mut buf).unwrap();
            assert!(n > 0);
            let body = format!("{{\"req\":{i}}}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).unwrap();
        }
    });

    let pool = LoopbackHttpPool::default();
    let cancel = AtomicBool::new(false);
    let req = HttpStreamRequest::get(format!("http://127.0.0.1:{port}/v1/models"), vec![]);
    let r1 = pool.send_request(&req, &cancel).unwrap();
    assert_eq!(r1.body, br#"{"req":0}"#);
    assert_eq!(pool.idle_count_for(&format!("127.0.0.1:{port}")), 1);

    let r2 = pool.send_request(&req, &cancel).unwrap();
    assert_eq!(r2.body, br#"{"req":1}"#);
    assert_eq!(accepts.load(Ordering::SeqCst), 1);
    server.join().unwrap();

    // 2. Redirect refusal (HTTP 302 rejected).
    let listener_redir = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_redir = listener_redir.local_addr().unwrap().port();
    let srv_redir = thread::spawn(move || {
        let (mut sock, _) = listener_redir.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf);
        sock.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/\r\nContent-Length: 0\r\n\r\n",
        )
        .unwrap();
    });
    let err = pool
        .send_request(
            &HttpStreamRequest::get(format!("http://127.0.0.1:{port_redir}/v1/models"), vec![]),
            &cancel,
        )
        .expect_err("redirect must be rejected");
    assert!(err.to_string().contains("redirect"));
    srv_redir.join().unwrap();

    // 3. Non-2xx HTML error capture & bounded response size cap.
    let listener_502 = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_502 = listener_502.local_addr().unwrap().port();
    let srv_502 = thread::spawn(move || {
        let (mut sock, _) = listener_502.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf);
        let html = "<html><body>502 Bad Gateway\nnginx</body></html>";
        let resp = format!(
            "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        sock.write_all(resp.as_bytes()).unwrap();
    });
    let outcome = pool
        .post_stream(
            &HttpStreamRequest::post(
                format!("http://127.0.0.1:{port_502}/v1/chat/completions"),
                vec![],
                b"{}".to_vec(),
            ),
            &cancel,
            &mut |_| Ok(true),
        )
        .unwrap();
    assert_eq!(outcome.status, 502);
    assert!(
        outcome
            .error_body
            .as_deref()
            .unwrap_or("")
            .contains("502 Bad Gateway")
    );
    srv_502.join().unwrap();

    // 4. Bounded response size enforcement.
    let listener_big = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_big = listener_big.local_addr().unwrap().port();
    let srv_big = thread::spawn(move || {
        let (mut sock, _) = listener_big.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf);
        let body = vec![b'A'; 4096];
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(resp.as_bytes());
        let _ = sock.write_all(&body);
    });
    let small_pool = LoopbackHttpPool::new(
        2,
        ResponseLimits {
            max_body: 1024,
            ..ResponseLimits::default()
        },
    );
    let mut req_big =
        HttpStreamRequest::get(format!("http://127.0.0.1:{port_big}/v1/models"), vec![]);
    req_big.max_response_bytes = 1024;
    let err_big = small_pool
        .send_request(&req_big, &cancel)
        .expect_err("oversized body must be rejected");
    assert!(err_big.to_string().contains("body cap"));
    srv_big.join().unwrap();
}

#[test]
fn loopback_pool_retries_stale_keepalive_and_rejects_malformed_chunks_and_honors_cancel() {
    use lumen_net::HybridHttpTransport;

    // 1. Stale keep-alive retry: first socket serves req 1 with keep-alive then immediately closes;
    //    req 2 pulls stale socket, hits EOF before any response bytes, retries transparently on conn 2.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        // Conn 1: respond once, then drop immediately (simulating idle server close).
        {
            let (mut s1, _) = listener.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s1.read(&mut b);
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok",
            )
            .unwrap();
        }
        // Conn 2: fresh retry succeeds.
        {
            let (mut s2, _) = listener.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s2.read(&mut b);
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nretry")
                .unwrap();
        }
    });

    let pool = LoopbackHttpPool::default();
    let cancel = AtomicBool::new(false);
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let r1 = pool
        .send_request(&HttpStreamRequest::get(&url, vec![]), &cancel)
        .unwrap();
    assert_eq!(r1.body, b"ok");
    // Give server thread a brief moment to drop s1 so s1 is stale in pool.
    thread::sleep(std::time::Duration::from_millis(20));
    let r2 = pool
        .send_request(&HttpStreamRequest::get(&url, vec![]), &cancel)
        .unwrap();
    assert_eq!(r2.body, b"retry");
    srv.join().unwrap();

    // 2. Missing CRLF after chunk payload is rejected.
    let listener_crlf = TcpListener::bind("127.0.0.1:0").unwrap();
    let port_crlf = listener_crlf.local_addr().unwrap().port();
    let srv_crlf = thread::spawn(move || {
        let (mut sock, _) = listener_crlf.accept().unwrap();
        let mut b = [0u8; 1024];
        let _ = sock.read(&mut b);
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX0\r\n\r\n",
        )
        .unwrap();
    });
    let err_crlf = pool
        .send_request(
            &HttpStreamRequest::get(format!("http://127.0.0.1:{port_crlf}/v1/models"), vec![]),
            &cancel,
        )
        .expect_err("missing chunk CRLF must fail");
    assert!(err_crlf.to_string().contains("CRLF"));
    srv_crlf.join().unwrap();

    // 3. HybridHttpTransport rejects remote https:// when no native host transport is attached.
    let hybrid = HybridHttpTransport::new(None);
    let https_err = hybrid
        .post_stream(
            &HttpStreamRequest::post("https://api.openai.com/v1/chat/completions", vec![], vec![]),
            &cancel,
            &mut |_| Ok(true),
        )
        .expect_err("https without remote transport must fail");
    assert!(https_err.to_string().contains("HTTPS"));

    // 4. SseParser multi-line data + event + id framing.
    let mut sse = SseParser::new(true);
    let frames = sse
        .push(b"id: 42\nevent: update\ndata: line1\ndata: line2\n\n")
        .unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].id.as_deref(), Some("42"));
    assert_eq!(frames[0].event.as_deref(), Some("update"));
    assert_eq!(frames[0].data, b"line1\nline2");
}

#[test]
fn crate_root_reexports_mira_discovery_and_public_http_ssrf_contracts() {
    use lumen_net::{
        DEFAULT_MIRA_DISCOVERY_TIMEOUT, HybridHttpTransport, LocalHttpPolicy, MiraDiscovery,
        ProxyConfig, PublicFetchOptions, PublicHttpClient, discover_mira, is_public_unicast_ip,
    };

    assert!(is_public_unicast_ip("1.1.1.1".parse().unwrap()));
    assert!(!is_public_unicast_ip("169.254.169.254".parse().unwrap()));
    assert!(!is_public_unicast_ip(
        "::ffff:169.254.169.254".parse().unwrap()
    ));

    // Verify `HybridHttpTransport::new(Some(Arc::new(PublicHttpClient::new()?)))` constructs
    // cleanly and enforces SSRF + max_redirects=0 on remote HTTPS requests.
    let public_client = PublicHttpClient::with_proxy_config(ProxyConfig::default()).unwrap();
    let hybrid = HybridHttpTransport::new(Some(Arc::new(public_client)));
    let cancel = AtomicBool::new(false);
    let ssrf_err = hybrid
        .post_stream(
            &HttpStreamRequest::post(
                "https://169.254.169.254/v1/chat/completions",
                vec![],
                vec![],
            ),
            &cancel,
            &mut |_| Ok(true),
        )
        .expect_err("SSRF guard must block IMDS over HTTPS HttpTransport");
    assert!(ssrf_err.to_string().contains("SSRF"));

    // Verify `discover_mira` re-export round-trips a valid MiraDiscovery over local HTTP.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = sock.read(&mut req_buf);
        let payload = serde_json::to_string(&MiraDiscovery {
            service: "mira".into(),
            version: "0.5.0".into(),
            openai_base_url: format!("http://127.0.0.1:{port}/v1"),
            auth_required: true,
            capabilities: vec!["chat".into(), "embeddings".into()],
            local_models: 3,
            cloud_providers: 1,
            bonjour_service: None,
        })
        .unwrap();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        sock.write_all(resp.as_bytes()).unwrap();
    });

    let found = discover_mira(
        Some(&format!("http://127.0.0.1:{port}")),
        LocalHttpPolicy::LoopbackOnly,
        DEFAULT_MIRA_DISCOVERY_TIMEOUT,
    )
    .unwrap();
    assert_eq!(found.service, "mira");
    assert!(found.auth_required);
    assert_eq!(found.local_models, 3);
    let _ = PublicFetchOptions::default();
    srv.join().unwrap();
}
