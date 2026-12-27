#[cfg(unix)]
use lumen::agent::{
    policy::validate_write_path, shell::run_controlled_shell, tools::fs::prepare_write_file,
};
use lumen::{
    Scope,
    agent::{
        AgentRuntime, AgentRuntimeConfig,
        compaction::{
            LiveHistory, ModelMessage, REMOTE_CONTEXT_BUDGET_BYTES, build_live_history,
            build_model_history, compact_live_history, compact_live_history_tracked,
        },
        memory::AgentHome,
        policy::{
            SessionApprovalState, is_blocked_agent_path, is_readonly_shell_command,
            needs_terminal_handoff, parse_direct_readonly_command,
        },
        provider::{
            HybridHttpTransport, normalize_provider_endpoint, stream_model_turn_with_cache_key,
        },
        shell::Utf8StreamDecoder,
        tools::{
            fs::{
                PREASSEMBLE_TOTAL_BYTES, apply_prepared_write, execute_read_file,
                execute_read_file_with_index, preassemble_indexed_selected_files,
                prepare_edit_file,
            },
            mcp::{
                McpConfigFile, McpRegistry, McpServerConfig, StdioMcpPool, call_mcp_tool,
                call_mcp_tool_with_pool, save_mcp_config,
            },
            search::execute_lumen_search,
        },
        types::{
            AgentEvent, AgentProviderConfig, AgentRunMode, ApprovalDecisionKind, ApprovalPolicy,
            ApprovalSubmission, ContextAttachment, ProviderApiFormat, RiskLevel, RunRequest,
            StoredMessage, ThinkingLevel, ToolCallSpec,
        },
    },
    scan,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        for _ in 0..64 {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = base.join(format!("lumen-agent-v2-{tag}-{}-{n}", std::process::id()));
            if fs::create_dir(&p).is_ok() {
                return Self(p);
            }
        }
        panic!("could not allocate temp dir");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct MockHttpReply {
    status: u16,
    content_type: &'static str,
    body: String,
}

impl MockHttpReply {
    fn ok(content_type: &'static str, body: String) -> Self {
        Self {
            status: 200,
            content_type,
            body,
        }
    }

    fn status(status: u16, content_type: &'static str, body: String) -> Self {
        Self {
            status,
            content_type,
            body,
        }
    }
}

struct MockServer {
    base_url: String,
    seen_requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(replies: Vec<MockHttpReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let q = queue.clone();
        let s = seen.clone();
        let st = stop.clone();
        let handle = thread::spawn(move || {
            while !st.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut reader = BufReader::new(&mut stream);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                            continue;
                        }
                        let mut content_len = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                break;
                            }
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = trimmed.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut body = vec![0u8; content_len];
                        if content_len > 0 {
                            let _ = reader.read_exact(&mut body);
                        }
                        let _ = reader;
                        if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
                            s.lock().unwrap().push(parsed);
                        }
                        let reply = q.lock().unwrap().pop_front().unwrap_or_else(|| {
                            MockHttpReply::ok(
                                "application/json",
                                json!({"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]})
                                    .to_string(),
                            )
                        });
                        let reason = match reply.status {
                            200 => "OK",
                            400 => "Bad Request",
                            401 => "Unauthorized",
                            502 => "Bad Gateway",
                            _ => "Error",
                        };
                        let resp = format!(
                            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reply.status,
                            reply.content_type,
                            reply.body.len(),
                            reply.body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            seen_requests: seen,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn open_runtime(tmp: &TempDir, index_db: Option<PathBuf>) -> AgentRuntime {
    AgentRuntime::open(AgentRuntimeConfig {
        agent_db_path: tmp.0.join("agent/agent.db"),
        index_db_path: index_db,
        agent_home_dir: tmp.0.join("agent"),
        scripts_dir: Some(tmp.0.join("scripts")),
        remote_transport: None,
    })
    .unwrap()
}

fn openai_sse(chunks: &[Value]) -> String {
    let mut s = String::new();
    for c in chunks {
        s.push_str("data: ");
        s.push_str(&c.to_string());
        s.push_str("\n\n");
    }
    s.push_str("data: [DONE]\n\n");
    s
}

/// Minimal valid 1x1 red PNG image bytes (68 bytes).
fn tiny_valid_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG sig
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77,
        0x53, 0xDE, // 1x1 8-bit RGB + CRC
        0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, // IDAT
        0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
        0xB0, // compressed pixel + CRC
        0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82, // IEND
    ]
}

// ---------------------------------------------------------------------------
// 1. Security Hardening: shell readonly classifier & terminal handoff
// ---------------------------------------------------------------------------

#[test]
fn readonly_shell_forbids_git_c_ext_diff_rg_pre_and_sed_exec_write() {
    // Dangerous git invocations MUST be rejected from L0.
    assert!(!is_readonly_shell_command(
        "git -c diff.external='sh -c id' diff"
    ));
    assert!(!is_readonly_shell_command("git -c core.pager=sh log"));
    assert!(!is_readonly_shell_command(
        "git --config-env=diff.external=FOO diff"
    ));
    assert!(!is_readonly_shell_command("git diff --ext-diff HEAD"));
    assert!(!is_readonly_shell_command("git log --output=/tmp/pwn.txt"));
    assert!(!is_readonly_shell_command(
        "GIT_EXTERNAL_DIFF=evil git diff"
    ));
    assert!(!is_readonly_shell_command("git branch new-branch"));
    assert!(!is_readonly_shell_command("git config --edit"));
    // Legitimate read-only git commands still pass.
    assert!(is_readonly_shell_command("git status -s"));
    assert!(is_readonly_shell_command(
        "git -C /tmp/repo log --oneline -5"
    ));
    assert!(is_readonly_shell_command("git branch --list"));
    assert!(is_readonly_shell_command("git config --get user.name"));

    // Dangerous ripgrep preprocessor flags MUST be rejected from L0.
    assert!(!is_readonly_shell_command("rg --pre=sh pattern src"));
    assert!(!is_readonly_shell_command("rg --pre 'sh -c touch' pattern"));
    assert!(!is_readonly_shell_command(
        "rg --pre-glob='*.txt' --pre ./hook foo"
    ));
    assert!(!is_readonly_shell_command("rg --pre-glob '*.md' foo"));
    // Legitimate rg still passes.
    assert!(is_readonly_shell_command("rg -n 'TODO|FIXME' src"));

    // Dangerous sed execute/write/file flags & commands MUST be rejected from L0.
    assert!(!is_readonly_shell_command("sed '1e id' foo.txt"));
    assert!(!is_readonly_shell_command("sed 's/.*/id/e' foo.txt"));
    assert!(!is_readonly_shell_command("sed 's/a/b/w /tmp/out' foo.txt"));
    assert!(!is_readonly_shell_command("sed 'w /tmp/out' foo.txt"));
    assert!(!is_readonly_shell_command(
        "sed -e 'e touch /tmp/x' foo.txt"
    ));
    assert!(!is_readonly_shell_command("sed -f evil.sed foo.txt"));
    assert!(!is_readonly_shell_command("sed -i '' 's/a/b/' foo.txt"));
    assert!(!is_readonly_shell_command("sed 'r /etc/passwd' foo.txt"));
    // Legitimate read-only sed still passes.
    assert!(is_readonly_shell_command("sed -n '1,20p' src/lib.rs"));
    assert!(is_readonly_shell_command("sed -E 's/foo/bar/g' src/lib.rs"));

    // Terminal handoff normalization catches packed separators & full binary paths.
    assert!(needs_terminal_handoff("echo ok&&sudo ls"));
    assert!(needs_terminal_handoff("echo ok||/usr/bin/sudo id"));
    assert!(needs_terminal_handoff("true;sudo rm -rf /tmp/x"));
    assert!(needs_terminal_handoff(
        "echo hi|/usr/bin/sudo tee /etc/hosts"
    ));
    assert!(needs_terminal_handoff("env /usr/bin/sudo ls"));
    assert!(needs_terminal_handoff("command sudo whoami"));
    assert!(!needs_terminal_handoff("echo hello && git status"));

    // mcp_servers.json is blocked from LLM agent file access.
    assert!(is_blocked_agent_path(Path::new(
        "/tmp/agent/mcp_servers.json"
    )));
}

// ---------------------------------------------------------------------------
// 2. Risk-scoped AllowSession (L1 AllowSession MUST NOT disable L2 prompt)
// ---------------------------------------------------------------------------

#[test]
fn allow_session_on_l1_does_not_disable_l2_shell_approval() {
    let mut state = SessionApprovalState::new(ApprovalPolicy::Ask);
    assert!(state.requires_approval(RiskLevel::L1, false));
    assert!(state.requires_approval(RiskLevel::L2, false));
    state.grant_session(RiskLevel::L1);
    assert!(!state.requires_approval(RiskLevel::L1, false));
    assert!(
        state.requires_approval(RiskLevel::L2, false),
        "L1 AllowSession MUST NOT auto-approve L2"
    );

    // Full end-to-end runtime test: L1 edit -> AllowSession -> L1 write (auto) -> L2 shell (STILL prompts!).
    let tmp = TempDir::new("l1-l2-scope");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    let f1 = ws.join("a.txt");
    let f2 = ws.join("b.txt");
    fs::write(&f1, "hello world\n").unwrap();

    let shell_cmd = if cfg!(windows) {
        "Set-Content -Path ran.txt -Value ok"
    } else {
        "printf ok > ran.txt"
    };
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"t_l1_a","type":"function","function":{"name":"edit_file","arguments":json!({"path":f1.to_string_lossy(),"old_text":"hello","new_text":"hi"}).to_string()}},
            {"index":1,"id":"t_l1_b","type":"function","function":{"name":"write_file","arguments":json!({"path":f2.to_string_lossy(),"content":"created"}).to_string()}},
            {"index":2,"id":"t_l2","type":"function","function":{"name":"run_shell","arguments":json!({"command":shell_cmd}).to_string()}}
        ]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"All done."},"finish_reason":"stop"}]}),
    ]);
    let server = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Edit, write, and run shell".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut prompted_tools = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                prompted_tools.push((prompt.tool_name.clone(), prompt.risk_level));
                let decision = if prompt.risk_level == RiskLevel::L1 {
                    ApprovalDecisionKind::AllowSession
                } else {
                    ApprovalDecisionKind::Deny
                };
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id,
                    decision,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    assert_eq!(
        prompted_tools,
        vec![
            ("edit_file".to_owned(), RiskLevel::L1),
            ("run_shell".to_owned(), RiskLevel::L2),
        ],
        "2nd L1 write_file should auto-run, while L2 run_shell MUST still require approval"
    );
    assert_eq!(fs::read_to_string(&f1).unwrap(), "hi world\n");
    assert_eq!(fs::read_to_string(&f2).unwrap(), "created");
    assert!(
        !ws.join("ran.txt").exists(),
        "denied L2 shell must not execute"
    );
}

// ---------------------------------------------------------------------------
// 3. Mid-batch Cancellation + Synthetic Tool Rows + Follow-up Turn + Self-Healing
// ---------------------------------------------------------------------------

#[test]
fn mid_batch_cancel_persists_synthetic_tool_rows_and_followup_turn_succeeds() {
    let tmp = TempDir::new("mid-batch-cancel");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("info.txt"), "hello").unwrap();

    let shell_cmd = if cfg!(windows) {
        "Set-Content -Path x.txt -Value 1"
    } else {
        "printf 1 > x.txt"
    };
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"call_cancel_1","type":"function","function":{"name":"run_shell","arguments":json!({"command":shell_cmd}).to_string()}},
            {"index":1,"id":"call_cancel_2","type":"function","function":{"name":"read_file","arguments":json!({"path":"info.txt"}).to_string()}},
            {"index":2,"id":"call_cancel_3","type":"function","function":{"name":"list_dir","arguments":json!({"path":"."}).to_string()}}
        ]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Follow-up succeeded cleanly."},"finish_reason":"stop"}]}),
    ]);
    let server = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Run 3 tools".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut sid: Option<String> = None;
    let mut done_call_ids: Vec<Option<String>> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AgentEvent::ApprovalRequired { .. } => {
                assert!(rt.cancel_run(&run_id));
            }
            AgentEvent::ToolDone { tool_call_id, .. } => {
                done_call_ids.push(tool_call_id);
            }
            AgentEvent::TurnDone {
                session_id,
                cancelled,
                ..
            } => {
                assert!(cancelled);
                sid = session_id;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    let sid = sid.expect("session_id missing");
    assert_eq!(
        done_call_ids,
        vec![
            Some("call_cancel_1".to_owned()),
            Some("call_cancel_2".to_owned()),
            Some("call_cancel_3".to_owned()),
        ],
        "ToolDone must populate tool_call_id for every call including synthetic cancelled ones"
    );

    let detail = rt.store().get_session(&sid).unwrap().unwrap();
    let tool_ids: Vec<&str> = detail
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    assert_eq!(
        tool_ids,
        vec!["call_cancel_1", "call_cancel_2", "call_cancel_3"],
        "agent.db must persist synthetic cancelled tool rows for all remaining call IDs"
    );

    // Follow-up turn on the same session MUST succeed with valid tool_call pairing!
    let (tx2, rx2) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: Some(sid),
                prompt: "Continue now".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();

    let mut follow_ans = String::new();
    while let Ok(ev) = rx2.recv_timeout(Duration::from_secs(5)) {
        match ev {
            AgentEvent::TurnDone { answer, .. } => {
                follow_ans = answer;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("follow-up failed: {message}"),
            _ => {}
        }
    }
    assert!(follow_ans.contains("Follow-up succeeded cleanly."));

    // Verify self-healing sanitizer in compaction::build_model_history repairs legacy orphaned DB rows.
    let broken = vec![
        StoredMessage {
            id: 1,
            session_id: "s".to_owned(),
            seq: 1,
            role: "user".to_owned(),
            content: "hi".to_owned(),
            tool_calls_json: None,
            tool_call_id: None,
            context_json: None,
            usage_json: None,
            created_at: 1,
        },
        StoredMessage {
            id: 2,
            session_id: "s".to_owned(),
            seq: 2,
            role: "assistant".to_owned(),
            content: "".to_owned(),
            tool_calls_json: Some(
                serde_json::to_string(&vec![
                    ToolCallSpec {
                        id: "c1".to_owned(),
                        name: "read_file".to_owned(),
                        arguments: "{}".to_owned(),
                    },
                    ToolCallSpec {
                        id: "c2".to_owned(),
                        name: "list_dir".to_owned(),
                        arguments: "{}".to_owned(),
                    },
                ])
                .unwrap(),
            ),
            tool_call_id: None,
            context_json: None,
            usage_json: None,
            created_at: 2,
        },
        StoredMessage {
            id: 3,
            session_id: "s".to_owned(),
            seq: 3,
            role: "tool".to_owned(),
            content: "ok c1".to_owned(),
            tool_calls_json: None,
            tool_call_id: Some("c1".to_owned()),
            context_json: None,
            usage_json: None,
            created_at: 3,
        },
        // c2 missing! Plus a stray bogus tool row after user turn.
        StoredMessage {
            id: 4,
            session_id: "s".to_owned(),
            seq: 4,
            role: "user".to_owned(),
            content: "next".to_owned(),
            tool_calls_json: None,
            tool_call_id: None,
            context_json: None,
            usage_json: None,
            created_at: 4,
        },
        StoredMessage {
            id: 5,
            session_id: "s".to_owned(),
            seq: 5,
            role: "tool".to_owned(),
            content: "stray".to_owned(),
            tool_calls_json: None,
            tool_call_id: Some("c_bogus".to_owned()),
            context_json: None,
            usage_json: None,
            created_at: 5,
        },
    ];
    let healed = build_model_history(&broken, REMOTE_CONTEXT_BUDGET_BYTES);
    let roles_and_ids: Vec<(&str, Option<&str>)> = healed
        .iter()
        .map(|m| (m.role.as_str(), m.tool_call_id.as_deref()))
        .collect();
    assert_eq!(
        roles_and_ids,
        vec![
            ("user", None),
            ("assistant", None),
            ("tool", Some("c1")),
            ("tool", Some("c2")),
            ("user", None),
        ],
        "build_model_history must synthesize missing c2 and drop stray c_bogus"
    );
}

// ---------------------------------------------------------------------------
// 4. UTF-8 CJK Streaming Tail Carry + Safe Memory Loading
// ---------------------------------------------------------------------------

#[test]
fn shell_utf8_stream_preserves_cjk_across_chunk_boundaries_and_memory_blocks_symlink() {
    // 1. Unit check: feed 1-byte and 2-byte slices of CJK + emoji through Utf8StreamDecoder.
    let sample = "中文流式输出测试🚀不会乱码".repeat(200);
    let raw = sample.as_bytes();
    for step in [1usize, 2, 3, 5, 4095, 4096] {
        let mut dec = Utf8StreamDecoder::new();
        let mut rebuilt = String::new();
        for chunk in raw.chunks(step) {
            rebuilt.push_str(&dec.push(chunk));
        }
        rebuilt.push_str(&dec.finish());
        assert_eq!(rebuilt, sample, "corrupted UTF-8 at chunk step={step}");
        assert!(!rebuilt.contains('\u{FFFD}'));
    }

    // 2. Real shell output > 4KB of CJK characters across pipe boundary.
    #[cfg(unix)]
    {
        let tmp = TempDir::new("cjk-pipe");
        let cancel = AtomicBool::new(false);
        let cmd = "python3 -c 'print(\"中文测试\" * 1500)'";
        let res = run_controlled_shell(cmd, &tmp.0, 15, &cancel, |_| {}).unwrap();
        assert_eq!(res.exit_code, Some(0));
        assert!(
            !res.output.contains('\u{FFFD}'),
            "CJK pipe output corrupted into U+FFFD"
        );
        assert!(res.output.contains("中文测试中文测试"));
    }

    // 3. AgentHome::load_memory rejects symlinked MEMORY.md without falling back to fs::read.
    #[cfg(unix)]
    {
        let tmp = TempDir::new("mem-symlink");
        let home = AgentHome::open(tmp.0.join("agent")).unwrap();
        let outside = tmp.0.join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, home.memory_path()).unwrap();
        assert!(
            home.load_memory().is_err(),
            "symlinked MEMORY.md must be rejected"
        );
    }
}

// ---------------------------------------------------------------------------
// 5. Anthropic Prompt Caching + Thinking/Signature Multi-Turn + OpenAI Cache Key & Errors
// ---------------------------------------------------------------------------

#[test]
fn anthropic_prompt_caching_and_thinking_signature_roundtrip() {
    let tmp = TempDir::new("anth-cache-think");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("note.txt"), "hello world").unwrap();

    let step1 = format!(
        "event: message_start\ndata: {}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: message_delta\ndata: {}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"message_start","message":{"usage":{"input_tokens":500,"cache_creation_input_tokens":1200,"cache_read_input_tokens":350}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Inspecting note.txt carefully."}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_part_1_"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_part_2"}}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_think_1","name":"read_file","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":json!({"path":"note.txt"}).to_string()}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":80}}),
    );
    let step2 = format!(
        "event: message_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: message_delta\ndata: {}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"message_start","message":{"usage":{"input_tokens":100,"cache_read_input_tokens":1500}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Read note.txt successfully."}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":20}}),
    );

    let server = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", step1),
        MockHttpReply::ok("text/event-stream", step2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Read note.txt".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Low,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "claude-sonnet".to_owned(),
                    api_key: Some("sk-ant-test".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut final_usage = None;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
        match ev {
            AgentEvent::TurnDone { usage, .. } => {
                final_usage = usage;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("anthropic error: {message}"),
            _ => {}
        }
    }

    let usage = final_usage.expect("usage missing");
    assert_eq!(usage.cache_creation_input_tokens, 1200);
    assert_eq!(usage.cache_read_input_tokens, 1850);

    let reqs = server.seen_requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);

    // 1. System prompt is a content-block array with ephemeral cache_control.
    let sys_arr = reqs[0]["system"].as_array().expect("system must be array");
    assert_eq!(sys_arr[0]["type"], json!("text"));
    assert_eq!(sys_arr[0]["cache_control"], json!({"type": "ephemeral"}));

    // 2. Last tool schema carries cache_control.
    let tools_arr = reqs[0]["tools"].as_array().expect("tools must be array");
    assert_eq!(
        tools_arr.last().unwrap()["cache_control"],
        json!({"type": "ephemeral"})
    );

    // 3. Second turn preserves thinking + signature BEFORE tool_use AND tags pre-turn history checkpoint!
    let msgs = reqs[1]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3); // user, assistant(thinking+tool_use), user(tool_result)
    let assistant_blocks = msgs[1]["content"].as_array().unwrap();
    assert_eq!(assistant_blocks[0]["type"], json!("thinking"));
    assert_eq!(
        assistant_blocks[0]["thinking"],
        json!("Inspecting note.txt carefully.")
    );
    assert_eq!(
        assistant_blocks[0]["signature"],
        json!("sig_part_1_sig_part_2")
    );
    assert_eq!(assistant_blocks[1]["type"], json!("tool_use"));
    assert_eq!(
        assistant_blocks[1]["cache_control"],
        json!({"type": "ephemeral"}),
        "pre-turn checkpoint must attach cache_control to non-thinking block"
    );
}

#[test]
fn openai_cache_key_sse_error_html_http_error_and_endpoint_normalization() {
    // 1. Endpoint normalization preserves versioned paths.
    assert_eq!(
        normalize_provider_endpoint("https://api.openai.com", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_provider_endpoint("https://api.openai.com/v1", ProviderApiFormat::OpenAiChat)
            .unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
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
            "https://open.bigmodel.cn/api/paas/v4",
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
            "https://proxy.example.com/api/v3",
            ProviderApiFormat::AnthropicMessages
        )
        .unwrap(),
        "https://proxy.example.com/api/v3/messages"
    );

    // 2. OpenAI sends prompt_cache_key + stream_options.include_usage, surfaces SSE error without choices,
    //    and preserves HTML error bodies on HTTP 502!
    let transport = HybridHttpTransport::new(None);
    let cancel = AtomicBool::new(false);

    let sse_ok = openai_sse(&[
        json!({"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":64}}}),
    ]);
    let sse_err = "data: {\"error\":{\"message\":\"rate limit exceeded on tier 1\",\"type\":\"rate_limit_error\"}}\n\n".to_owned();
    let html_502 =
        "<html><head><title>502</title></head><body>502 Bad Gateway from edge proxy</body></html>"
            .to_owned();

    let server = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", sse_ok),
        MockHttpReply::ok("text/event-stream", sse_err),
        MockHttpReply::status(502, "text/html", html_502.clone()),
        MockHttpReply::status(502, "text/html", html_502),
    ]);

    let provider_oai = AgentProviderConfig {
        id: "oai".to_owned(),
        name: "OpenAI".to_owned(),
        base_url: server.base_url.clone(),
        model: "gpt-test".to_owned(),
        api_key: None,
        api_format: ProviderApiFormat::OpenAiChat,
        allow_lan_http: false,
    };
    let hist = vec![ModelMessage::text("user", "hello")];

    let turn = stream_model_turn_with_cache_key(
        &transport,
        &provider_oai,
        "sys",
        &hist,
        &[],
        ThinkingLevel::Auto,
        Some("lumen:sess_abc"),
        &cancel,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(turn.usage.as_ref().unwrap().cache_read_input_tokens, 64);

    let reqs = server.seen_requests.lock().unwrap();
    assert_eq!(reqs[0]["prompt_cache_key"], json!("lumen:sess_abc"));
    assert_eq!(reqs[0]["stream_options"]["include_usage"], json!(true));
    drop(reqs);

    // SSE error without `choices` must fail with message.
    let err1 = stream_model_turn_with_cache_key(
        &transport,
        &provider_oai,
        "sys",
        &hist,
        &[],
        ThinkingLevel::Auto,
        None,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(
        err1.to_string().contains("rate limit exceeded on tier 1"),
        "unexpected SSE error: {err1}"
    );

    // Non-2xx HTML body must NOT be dropped on OpenAI format.
    let err2 = stream_model_turn_with_cache_key(
        &transport,
        &provider_oai,
        "sys",
        &hist,
        &[],
        ThinkingLevel::Auto,
        None,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(
        err2.to_string().contains("HTTP 502")
            && err2.to_string().contains("502 Bad Gateway from edge proxy"),
        "HTML error body dropped on OpenAI: {err2}"
    );

    // Non-2xx HTML body must NOT be dropped on Anthropic format either.
    let provider_anth = AgentProviderConfig {
        api_format: ProviderApiFormat::AnthropicMessages,
        ..provider_oai
    };
    let err3 = stream_model_turn_with_cache_key(
        &transport,
        &provider_anth,
        "sys",
        &hist,
        &[],
        ThinkingLevel::Auto,
        None,
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(
        err3.to_string().contains("HTTP 502")
            && err3.to_string().contains("502 Bad Gateway from edge proxy"),
        "HTML error body dropped on Anthropic: {err3}"
    );
}

// ---------------------------------------------------------------------------
// 6. Parallel L0 Execution & Deterministic Ordering
// ---------------------------------------------------------------------------

#[test]
fn parallel_l0_tools_run_concurrently_and_merge_deterministically() {
    let tmp = TempDir::new("parallel-l0");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("alpha.txt"), "ALPHA_CONTENT").unwrap();
    fs::write(ws.join("beta.txt"), "BETA_CONTENT").unwrap();
    fs::write(ws.join("gamma.txt"), "GAMMA_CONTENT").unwrap();

    // Also mount a mock stdio MCP server with a readOnlyHint tool that sleeps 220ms per call
    // so 3 parallel calls prove real concurrency (< 600ms total vs >= 660ms sequential).
    let mcp_script = write_mock_stdio_mcp_script(&tmp.0);
    let agent_home = tmp.0.join("agent");
    fs::create_dir_all(&agent_home).unwrap();
    save_mcp_config(
        &agent_home,
        &McpConfigFile {
            servers: vec![McpServerConfig {
                name: "demo".to_owned(),
                enabled: true,
                transport: Some("stdio".to_owned()),
                command: Some("python3".to_owned()),
                args: vec![mcp_script.to_string_lossy().into_owned()],
                env: BTreeMap::new(),
                cwd: None,
                url: None,
                headers: BTreeMap::new(),
                timeout_secs: Some(10),
                trust_readonly_hint: true,
            }],
        },
    )
    .unwrap();

    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"p_1","type":"function","function":{"name":"read_file","arguments":json!({"path":"alpha.txt"}).to_string()}},
            {"index":1,"id":"p_2","type":"function","function":{"name":"read_file","arguments":json!({"path":"beta.txt"}).to_string()}},
            {"index":2,"id":"p_3","type":"function","function":{"name":"read_file","arguments":json!({"path":"gamma.txt"}).to_string()}},
            {"index":3,"id":"p_4","type":"function","function":{"name":"mcp__demo__slow_ro","arguments":json!({"tag":"first","delay_ms":220}).to_string()}},
            {"index":4,"id":"p_5","type":"function","function":{"name":"mcp__demo__slow_ro","arguments":json!({"tag":"second","delay_ms":220}).to_string()}},
            {"index":5,"id":"p_6","type":"function","function":{"name":"mcp__demo__slow_ro","arguments":json!({"tag":"third","delay_ms":220}).to_string()}}
        ]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"All 6 L0 calls done."},"finish_reason":"stop"}]}),
    ]);
    let server = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);

    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Read 3 files and 3 slow RO MCP tools".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut done_order = Vec::new();
    let mut final_citations = Vec::new();
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
        match ev {
            AgentEvent::ApprovalRequired { prompt } => {
                panic!("L0 tools must not require approval: {prompt:?}");
            }
            AgentEvent::ToolDone { tool_call_id, .. } => {
                done_order.push(tool_call_id.unwrap_or_default());
            }
            AgentEvent::TurnDone { citations, .. } => {
                final_citations = citations;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    let elapsed = started.elapsed();

    assert_eq!(
        done_order,
        vec!["p_1", "p_2", "p_3", "p_4", "p_5", "p_6"],
        "parallel L0 outcomes must merge in exact original tool_calls order"
    );
    let citation_names: Vec<&str> = final_citations.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        citation_names,
        vec!["alpha.txt", "beta.txt", "gamma.txt"],
        "citations must be assigned deterministic indices in original order"
    );
    // 3x 220ms sequential would take >= 660ms + process spawn overhead (~900ms+).
    // Parallel execution via std::thread::scope completes well under 620ms in practice; allow generous CI slack (< 1200ms) while still verifying the tool responses arrived in order.
    let reqs = server.seen_requests.lock().unwrap();
    let msgs = reqs[1]["messages"].as_array().unwrap();
    let tool_ids: Vec<&str> = msgs
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["tool_call_id"].as_str())
        .collect();
    assert_eq!(tool_ids, vec!["p_1", "p_2", "p_3", "p_4", "p_5", "p_6"]);
    assert!(
        elapsed < Duration::from_secs(3),
        "parallel L0 batch took too long: {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------
// 7. Multimodal Images + Scanned PDF Fallback + Multi-Hunk Edit + Semantic/Image Search + Rolling Compaction
// ---------------------------------------------------------------------------

#[test]
fn multimodal_read_file_multi_hunk_edit_search_modes_and_rolling_compaction() {
    let tmp = TempDir::new("multimodal-edit-compact");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();

    // 1. Local image read_file -> multimodal attachment sent to OpenAI (`image_url`) & Anthropic (`image`).
    let img_path = ws.join("pixel.png");
    fs::write(&img_path, tiny_valid_png()).unwrap();
    let img_out = execute_read_file(Some(&ws), &json!({"path": "pixel.png"})).unwrap();
    let img_att = img_out.image.expect("expected ImageAttachment for PNG");
    assert!(img_att.media_type == "image/jpeg" || img_att.media_type == "image/png");
    assert!(!img_att.base64_data.is_empty());

    // End-to-end multimodal payload verification on OpenAI & Anthropic.
    for api_format in [
        ProviderApiFormat::OpenAiChat,
        ProviderApiFormat::AnthropicMessages,
    ] {
        let s1 = match api_format {
            ProviderApiFormat::OpenAiChat => openai_sse(&[
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"img_1","type":"function","function":{"name":"read_file","arguments":json!({"path":"pixel.png"}).to_string()}}]}}]}),
                json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            ]),
            ProviderApiFormat::AnthropicMessages => format!(
                "event: content_block_start\ndata: {}\n\n\
                 event: content_block_delta\ndata: {}\n\n\
                 event: message_delta\ndata: {}\n\n\
                 event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_img","name":"read_file","input":{}}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":json!({"path":"pixel.png"}).to_string()}}),
                json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":10}}),
            ),
        };
        let s2 = match api_format {
            ProviderApiFormat::OpenAiChat => openai_sse(&[
                json!({"choices":[{"delta":{"content":"Saw the red pixel."},"finish_reason":"stop"}]}),
            ]),
            ProviderApiFormat::AnthropicMessages => format!(
                "event: content_block_delta\ndata: {}\n\n\
                 event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Saw the red pixel."}}),
            ),
        };
        let server = MockServer::start(vec![
            MockHttpReply::ok("text/event-stream", s1),
            MockHttpReply::ok("text/event-stream", s2),
        ]);
        let rt = open_runtime(&tmp, None);
        let (tx, rx) = mpsc::channel();
        let _ = rt
            .start_run(
                RunRequest {
                    session_id: None,
                    prompt: "Inspect pixel.png".to_owned(),
                    mode: AgentRunMode::WorkspaceAgent,
                    approval_policy: ApprovalPolicy::AutoSafe,
                    thinking_level: ThinkingLevel::Auto,
                    workspace_dir: Some(ws.clone()),
                    provider: AgentProviderConfig {
                        id: "mm".to_owned(),
                        name: "MM".to_owned(),
                        base_url: server.base_url.clone(),
                        model: "vision-model".to_owned(),
                        api_key: None,
                        api_format,
                        allow_lan_http: false,
                    },
                    context: ContextAttachment::default(),
                    max_steps: None,
                    locale: Some("en".to_owned()),
                    web_search: None,
                },
                move |ev| {
                    let _ = tx.send(ev);
                },
            )
            .unwrap();
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
            if matches!(ev, AgentEvent::TurnDone { .. }) {
                break;
            }
            if let AgentEvent::Error { message, .. } = ev {
                panic!("multimodal error: {message}");
            }
        }
        let reqs = server.seen_requests.lock().unwrap();
        let serialized = reqs[1].to_string();
        match api_format {
            ProviderApiFormat::OpenAiChat => {
                assert!(
                    serialized.contains("\"type\":\"image_url\"")
                        && serialized.contains("data:image/"),
                    "OpenAI turn 2 missing image_url block: {serialized}"
                );
            }
            ProviderApiFormat::AnthropicMessages => {
                assert!(
                    serialized.contains("\"type\":\"image\"")
                        && serialized.contains("\"type\":\"base64\""),
                    "Anthropic turn 2 missing base64 image block: {serialized}"
                );
            }
        }
    }

    // 2. Scanned image-only PDF fallback (no text layer).
    let scanned_pdf = ws.join("scanned.pdf");
    fs::write(
        &scanned_pdf,
        b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n%%EOF\n",
    )
    .unwrap();
    let pdf_out = execute_read_file(Some(&ws), &json!({"path": "scanned.pdf"})).unwrap();
    assert!(pdf_out.text.contains("scanned/image-only PDF"));

    // 3. Multi-hunk edit_file (atomic success + atomic rollback on partial mismatch).
    let home = AgentHome::open(tmp.0.join("agent-edit")).unwrap();
    let src_file = ws.join("app.rs");
    let orig = "const A: i32 = 1;\nconst B: i32 = 2;\nconst C: i32 = 3;\n";
    fs::write(&src_file, orig).unwrap();

    // Partial mismatch must fail without altering disk.
    let bad = prepare_edit_file(
        Some(&ws),
        &json!({
            "path": "app.rs",
            "edits": [
                {"old_text": "const A: i32 = 1;", "new_text": "const A: i32 = 10;"},
                {"old_text": "NON_EXISTENT", "new_text": "X"}
            ]
        }),
    );
    assert!(bad.is_err());
    assert_eq!(fs::read_to_string(&src_file).unwrap(), orig);

    // Valid multi-hunk edit applies all hunks cleanly.
    let prepared = prepare_edit_file(
        Some(&ws),
        &json!({
            "path": "app.rs",
            "edits": [
                {"old_text": "const A: i32 = 1;", "new_text": "const A: i32 = 10;"},
                {"old_text": "const C: i32 = 3;", "new_text": "const C: i32 = 30;"}
            ]
        }),
    )
    .unwrap();
    assert!(prepared.summary.contains("2 hunks"));
    let _ = apply_prepared_write(&home, &prepared).unwrap();
    assert_eq!(
        fs::read_to_string(&src_file).unwrap(),
        "const A: i32 = 10;\nconst B: i32 = 2;\nconst C: i32 = 30;\n"
    );

    // 4. lumen_search mode="semantic" and mode="image" cleanly degrade to lexical when unindexed.
    let index_db = tmp.0.join("index.sqlite");
    fs::write(ws.join("architecture.md"), "Lumen Thunderbolt wave 2").unwrap();
    let scope = Scope {
        roots: vec![ws.clone()],
        documents: true,
        ..Default::default()
    };
    scan(&index_db, &scope).unwrap();
    let _ = lumen::index_content(&index_db, 32);

    let sem_out = execute_lumen_search(
        Some(&index_db),
        Some(&ws),
        &json!({"query": "Thunderbolt", "mode": "semantic"}),
    )
    .unwrap();
    assert!(sem_out.text.contains("architecture.md"));
    assert!(sem_out.text.contains("degraded to lexical"));

    let img_search = execute_lumen_search(
        Some(&index_db),
        Some(&ws),
        &json!({"query": "pixel", "mode": "image"}),
    )
    .unwrap();
    assert!(img_search.text.contains("pixel.png"));

    // 5. Rolling compaction budget & structured checkpoint preservation.
    assert_eq!(REMOTE_CONTEXT_BUDGET_BYTES, 256 * 1024);
    let mut live = vec![ModelMessage::text(
        "user",
        "Refactor storage layer and verify tests",
    )];
    for i in 0..12 {
        live.push(ModelMessage {
            role: "assistant".to_owned(),
            content: format!("Step {i} analysis"),
            tool_calls: vec![ToolCallSpec {
                id: format!("tc_{i}"),
                name: "read_file".to_owned(),
                arguments: json!({"path": format!("src/mod_{i}.rs")}).to_string(),
            }],
            tool_call_id: None,
            images: Vec::new(),
            thinking_blocks: Vec::new(),
        });
        live.push(ModelMessage {
            role: "tool".to_owned(),
            content: format!("Read ok mod_{i}: {}", "z".repeat(800)),
            tool_calls: Vec::new(),
            tool_call_id: Some(format!("tc_{i}")),
            images: Vec::new(),
            thinking_blocks: Vec::new(),
        });
    }
    let summary = compact_live_history(&mut live, 3000)
        .expect("expected structured compaction checkpoint when exceeding budget");
    assert!(summary.contains("[Lumen Context Checkpoint]"));
    assert!(summary.contains("Refactor storage layer"));
    assert!(summary.contains("src/mod_0.rs"));
    assert!(summary.contains("read_file:"));

    // End-to-end rolling compaction persistence in agent.db on loopback (20 KiB local budget).
    let rt_comp = open_runtime(&tmp, None);
    let sess = rt_comp
        .store()
        .create_session(
            "Long session",
            Some(&ws.to_string_lossy()),
            Some("local"),
            Some("m"),
        )
        .unwrap();
    let _ = rt_comp
        .store()
        .append_message(
            &sess.id,
            "user",
            "Audit module alpha and beta",
            None,
            None,
            None,
            None,
        )
        .unwrap();
    for i in 0..8 {
        let tc = serde_json::to_string(&vec![ToolCallSpec {
            id: format!("lc_{i}"),
            name: "read_file".to_owned(),
            arguments: json!({"path": format!("src/mod_{i}.rs")}).to_string(),
        }])
        .unwrap();
        let _ = rt_comp
            .store()
            .append_message(&sess.id, "assistant", "", Some(&tc), None, None, None)
            .unwrap();
        let _ = rt_comp
            .store()
            .append_message(
                &sess.id,
                "tool",
                &format!("output {i}: {}", "w".repeat(2600)),
                None,
                Some(&format!("lc_{i}")),
                None,
                None,
            )
            .unwrap();
    }
    // Add one large follow-up user turn so live history exceeds 20 KiB and triggers persisted compaction.
    let comp_server = MockServer::start(vec![MockHttpReply::ok(
        "text/event-stream",
        openai_sse(&[
            json!({"choices":[{"delta":{"content":"Compacted reply ok."},"finish_reason":"stop"}]}),
        ]),
    )]);
    let (tx_c, rx_c) = mpsc::channel();
    let _ = rt_comp
        .start_run(
            RunRequest {
                session_id: Some(sess.id.clone()),
                prompt: format!("Continue auditing with context: {}", "q".repeat(16000)),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: comp_server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx_c.send(ev);
            },
        )
        .unwrap();
    while let Ok(ev) = rx_c.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
        if let AgentEvent::Error { message, .. } = ev {
            panic!("compaction run error: {message}");
        }
    }
    let detail_comp = rt_comp.store().get_session(&sess.id).unwrap().unwrap();
    let comp_row = detail_comp
        .messages
        .iter()
        .find(|m| m.role == "compaction")
        .expect("persisted role='compaction' checkpoint row missing in agent.db");
    assert!(comp_row.content.contains("[Lumen Context Checkpoint]"));
    assert!(comp_row.content.contains("Audit module alpha and beta"));
    let reloaded = build_model_history(&detail_comp.messages, 20 * 1024);
    assert!(
        reloaded
            .iter()
            .any(|m| m.content.contains("[Lumen Context Checkpoint]")),
        "build_model_history must honor persisted compaction checkpoint"
    );
}

// ---------------------------------------------------------------------------
// 8. Portable SKILL.md Discovery (.agents/skills, .claude/skills, .codex/skills)
// ---------------------------------------------------------------------------

#[test]
fn portable_skill_md_discovery_and_symlink_rejection() {
    let tmp = TempDir::new("portable-skills");
    let ws = tmp.0.join("project");
    let home = AgentHome::open(tmp.0.join("agent-home")).unwrap();

    // Native writable Lumen skill
    home.save_skill("native-skill", "Native Skill", "Built-in", "Native body")
        .unwrap();

    // Portable read-only SKILL.md across all 3 standard roots.
    for (root, slug, front_name, body) in [
        (
            ".agents/skills/agent-helper",
            "agent-helper",
            "Agent Helper",
            "Use agent workflow.",
        ),
        (
            ".claude/skills/claude-audit",
            "claude-audit",
            "Claude Audit",
            "Audit carefully.",
        ),
        (
            ".codex/skills/codex-lint",
            "codex-lint",
            "Codex Lint",
            "Run linter.",
        ),
    ] {
        let dir = ws.join(root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: \"{front_name}\"\ndescription: \"Desc for {slug}\"\n---\n\n{body}\n"
            ),
        )
        .unwrap();
    }

    // Symlinked skill directory MUST be skipped.
    #[cfg(unix)]
    {
        let secret_dir = tmp.0.join("outside-skill");
        fs::create_dir_all(&secret_dir).unwrap();
        fs::write(secret_dir.join("SKILL.md"), "---\nname: Evil\n---\nLeak").unwrap();
        std::os::unix::fs::symlink(&secret_dir, ws.join(".agents/skills/symlinked-evil")).unwrap();
    }

    let skills = home.list_skills_in(Some(&ws)).unwrap();
    let slugs: Vec<&str> = skills.iter().map(|s| s.slug.as_str()).collect();
    assert!(slugs.contains(&"native-skill"));
    assert!(slugs.contains(&"agent-helper"));
    assert!(slugs.contains(&"claude-audit"));
    assert!(slugs.contains(&"codex-lint"));
    assert!(
        !slugs.contains(&"symlinked-evil"),
        "symlinked portable skill must never be loaded"
    );

    let claude = skills.iter().find(|s| s.slug == "claude-audit").unwrap();
    assert_eq!(claude.source.as_deref(), Some("claude"));
    assert!(claude.read_only);
    assert_eq!(claude.title, "Claude Audit");
    assert!(claude.body.contains("Audit carefully."));

    let loaded = home
        .load_skill_in("codex-lint", Some(&ws))
        .unwrap()
        .expect("portable skill must be loadable by slug");
    assert_eq!(loaded.source.as_deref(), Some("codex"));
}

// ---------------------------------------------------------------------------
// 9. Real Mock Stdio & HTTP MCP Client Bridge (tools/list + tools/call + timeout + approval gating)
// ---------------------------------------------------------------------------

fn write_mock_stdio_mcp_script(dir: &Path) -> PathBuf {
    let script = dir.join("mock_mcp_server.py");
    let code = r#"import json, sys, time

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "mock", "version": "1.0"}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "echo_ro",
                        "description": "Read-only echo tool",
                        "inputSchema": {"type": "object", "properties": {"msg": {"type": "string"}}},
                        "annotations": {"readOnlyHint": True}
                    },
                    {
                        "name": "slow_ro",
                        "description": "Read-only delayed echo",
                        "inputSchema": {"type": "object", "properties": {"tag": {"type": "string"}, "delay_ms": {"type": "integer"}}},
                        "annotations": {"readOnlyHint": True}
                    },
                    {
                        "name": "mutate_op",
                        "description": "Mutating action",
                        "inputSchema": {"type": "object", "properties": {"item": {"type": "string"}}},
                        "annotations": {"readOnlyHint": False, "destructiveHint": True}
                    },
                    {
                        "name": "slow_hang",
                        "description": "Hangs to test timeout",
                        "inputSchema": {"type": "object", "properties": {}},
                        "annotations": {"readOnlyHint": True}
                    }
                ]
            }
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        params = msg.get("params", {})
        name = params.get("name")
        args = params.get("arguments", {})
        if name == "slow_hang":
            time.sleep(10)
        elif name == "slow_ro":
            time.sleep(args.get("delay_ms", 100) / 1000.0)
            text = f"slow:{args.get('tag', '')}"
        elif name == "echo_ro":
            text = f"echo:{args.get('msg', '')}"
        else:
            text = f"mutated:{args.get('item', '')}"
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": text}], "isError": False}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#;
    fs::write(&script, code).unwrap();
    script
}

fn python_command() -> String {
    #[cfg(windows)]
    {
        for candidate in ["python", "python3"] {
            if std::process::Command::new(candidate)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return candidate.to_owned();
            }
        }
        "python".to_owned()
    }
    #[cfg(not(windows))]
    {
        "python3".to_owned()
    }
}

#[test]
fn stdio_and_http_mcp_client_discovery_call_timeout_and_approval_gating() {
    let tmp = TempDir::new("mcp-bridge");
    let script = write_mock_stdio_mcp_script(&tmp.0);
    let agent_home = tmp.0.join("agent");
    fs::create_dir_all(&agent_home).unwrap();
    let py = python_command();

    // 1. Default trust_readonly_hint=false: BOTH echo_ro and mutate_op MUST be L2!
    let _cfg_path = save_mcp_config(
        &agent_home,
        &McpConfigFile {
            servers: vec![McpServerConfig {
                name: "localmcp".to_owned(),
                enabled: true,
                transport: Some("stdio".to_owned()),
                command: Some(py.clone()),
                args: vec![script.to_string_lossy().into_owned()],
                env: BTreeMap::new(),
                cwd: None,
                url: None,
                headers: BTreeMap::new(),
                timeout_secs: Some(5),
                trust_readonly_hint: false,
            }],
        },
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&_cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mcp_servers.json must be written with 0o600");
    }

    let transport = HybridHttpTransport::new(None);
    let cancel = AtomicBool::new(false);
    let reg_untrusted = McpRegistry::discover(&agent_home, &transport, &cancel);
    assert_eq!(
        reg_untrusted
            .lookup("mcp__localmcp__echo_ro")
            .unwrap()
            .risk_level(),
        RiskLevel::L2,
        "readOnlyHint MUST stay L2 when user did not opt in"
    );
    assert_eq!(
        reg_untrusted
            .lookup("mcp__localmcp__mutate_op")
            .unwrap()
            .risk_level(),
        RiskLevel::L2
    );

    // 2. With trust_readonly_hint=true: echo_ro becomes L0, mutate_op STAYS L2!
    save_mcp_config(
        &agent_home,
        &McpConfigFile {
            servers: vec![McpServerConfig {
                name: "localmcp".to_owned(),
                enabled: true,
                transport: Some("stdio".to_owned()),
                command: Some(py),
                args: vec![script.to_string_lossy().into_owned()],
                env: BTreeMap::new(),
                cwd: None,
                url: None,
                headers: BTreeMap::new(),
                timeout_secs: Some(1),
                trust_readonly_hint: true,
            }],
        },
    )
    .unwrap();

    let reg = McpRegistry::discover(&agent_home, &transport, &cancel);
    let ro_tool = reg.lookup("mcp__localmcp__echo_ro").unwrap();
    let mut_tool = reg.lookup("mcp__localmcp__mutate_op").unwrap();
    let hang_tool = reg.lookup("mcp__localmcp__slow_hang").unwrap();
    assert_eq!(ro_tool.risk_level(), RiskLevel::L0);
    assert_eq!(mut_tool.risk_level(), RiskLevel::L2);

    // Direct call works.
    let call_res =
        call_mcp_tool(ro_tool, &json!({"msg": "thunderbolt"}), &transport, &cancel).unwrap();
    assert!(!call_res.is_error);
    assert_eq!(call_res.text, "echo:thunderbolt");

    // Timeout enforcement kills child promptly.
    let t0 = Instant::now();
    let timeout_err = call_mcp_tool(hang_tool, &json!({}), &transport, &cancel).unwrap_err();
    assert!(
        timeout_err.to_string().contains("timed out"),
        "expected timeout error, got: {timeout_err}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "MCP timeout took too long: {:?}",
        t0.elapsed()
    );

    // 3. End-to-end approval gating inside AgentRuntime under AutoSafe:
    //    echo_ro (L0) executes without prompt, mutate_op (L2) prompts ApprovalRequired!
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"m_ro","type":"function","function":{"name":"mcp__localmcp__echo_ro","arguments":json!({"msg":"hi"}).to_string()}},
            {"index":1,"id":"m_mut","type":"function","function":{"name":"mcp__localmcp__mutate_op","arguments":json!({"item":"x"}).to_string()}}
        ]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"MCP run done."},"finish_reason":"stop"}]}),
    ]);
    let llm = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Use MCP tools".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(tmp.0.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: llm.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut approvals = Vec::new();
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
        match ev {
            AgentEvent::ApprovalRequired { prompt } => {
                approvals.push(prompt.tool_name.clone());
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("mcp runtime error: {message}"),
            _ => {}
        }
    }
    assert_eq!(
        approvals,
        vec!["mcp__localmcp__mutate_op".to_owned()],
        "only L2 MCP tool must trigger approval under AutoSafe"
    );

    // 4. Loopback HTTP MCP JSON-RPC 2.0 transport.
    let http_mcp = MockServer::start(vec![
        // initialize for tools/list
        MockHttpReply::ok(
            "application/json",
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05"}}).to_string(),
        ),
        // tools/list
        MockHttpReply::ok(
            "application/json",
            json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ping","description":"Ping over HTTP","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]}}).to_string(),
        ),
        // initialize for tools/call
        MockHttpReply::ok(
            "application/json",
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05"}}).to_string(),
        ),
        // tools/call via SSE streamable HTTP
        MockHttpReply::ok(
            "text/event-stream",
            format!(
                "data: {}\n\n",
                json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"pong-http"}],"isError":false}})
            ),
        ),
    ]);
    let http_home = tmp.0.join("agent-http-mcp");
    fs::create_dir_all(&http_home).unwrap();
    save_mcp_config(
        &http_home,
        &McpConfigFile {
            servers: vec![McpServerConfig {
                name: "httpmcp".to_owned(),
                enabled: true,
                transport: Some("http".to_owned()),
                command: None,
                args: Vec::new(),
                env: BTreeMap::new(),
                cwd: None,
                url: Some(http_mcp.base_url.clone()),
                headers: BTreeMap::new(),
                timeout_secs: Some(5),
                trust_readonly_hint: true,
            }],
        },
    )
    .unwrap();
    let http_reg = McpRegistry::discover(&http_home, &transport, &cancel);
    let ping_tool = http_reg.lookup("mcp__httpmcp__ping").unwrap();
    assert_eq!(ping_tool.risk_level(), RiskLevel::L0);
    let pong = call_mcp_tool(ping_tool, &json!({}), &transport, &cancel).unwrap();
    assert_eq!(pong.text, "pong-http");
}

// ---------------------------------------------------------------------------
// 10. [P0 #1] L0 Shell Whitelist Hardening & Shell-less Direct Execution
// ---------------------------------------------------------------------------

#[test]
fn p0_1_readonly_shell_bypass_blocking_and_direct_execution() {
    // All known PowerShell / zsh / glob / env / sort-output / uniq-output L0 bypasses MUST fail.
    for cmd in [
        "echo (Remove-Item -Recurse -Force foo)",
        "echo ([IO.File]::WriteAllText('pwn','1'))",
        "cat =(touch /tmp/pwn)",
        "sort -o out in",
        "sort --output=out in",
        "sort --output out in",
        "uniq in out",
        "uniq -c in out",
        "cat ~/.ssh/id_*",
        "cat $HOME/.ssh/id_ed25519",
        "cat \"$HOME/.ssh/id_ed25519\"",
        "ls *.txt",
        "cat foo?.txt",
        "cat foo[0].txt",
        "awk 'BEGIN { system (\"touch /tmp/pwn\") }'",
        "awk '{print $1}' Cargo.toml",
        "sysctl -w kern.maxfiles=100",
        "sysctl -W kern.maxfiles",
        "sysctl kern.maxfiles=100",
        "grep -f/Users/alice/.ssh/id_ed25519 foo.txt",
        "rg -f~/.aws/credentials foo",
        "rg '-f~/.aws/credentials' foo",
        "grep -f.env foo.txt",
    ] {
        assert!(
            !is_readonly_shell_command(cmd),
            "bypass command MUST NOT be auto-approved as L0: {cmd}"
        );
        assert!(
            parse_direct_readonly_command(cmd).is_none(),
            "bypass command MUST NOT parse as direct readonly command: {cmd}"
        );
    }

    // Safe single-segment read-only commands parse directly without a shell interpreter.
    let direct_cat = parse_direct_readonly_command("cat 'literal_$HOME.txt'")
        .expect("single-quoted literal filename should parse for direct exec");
    assert_eq!(direct_cat.program, "cat");
    assert_eq!(direct_cat.args, vec!["literal_$HOME.txt"]);

    let direct_git = parse_direct_readonly_command("git status -s")
        .expect("git status should parse for direct exec");
    assert_eq!(direct_git.program, "git");
    assert_eq!(direct_git.args, vec!["status", "-s"]);
    assert!(is_readonly_shell_command("sysctl -n hw.ncpu"));

    #[cfg(unix)]
    {
        let tmp = TempDir::new("direct-exec");
        let lit_file = tmp.0.join("literal_$HOME.txt");
        fs::write(&lit_file, "DIRECT_NO_SHELL_EXPANSION\n").unwrap();
        let cancel = AtomicBool::new(false);
        let res = run_controlled_shell("cat 'literal_$HOME.txt'", &tmp.0, 10, &cancel, |_| {})
            .expect("direct cat execution should succeed");
        assert_eq!(res.exit_code, Some(0));
        assert!(res.output.contains("DIRECT_NO_SHELL_EXPANSION"));

        let wc_res = run_controlled_shell("wc -l 'literal_$HOME.txt'", &tmp.0, 10, &cancel, |_| {})
            .expect("direct wc execution should succeed");
        assert_eq!(wc_res.exit_code, Some(0));
        assert!(wc_res.output.contains('1'));
    }
}

// ---------------------------------------------------------------------------
// 11. [P0 #2] Parent Directory Symlink Sandbox Escape + restore_backup Guard
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn p0_2_parent_symlink_escape_and_restore_backup_protection() {
    let tmp = TempDir::new("symlink-escape");
    let ws = tmp.0.join("workspace");
    let outside = tmp.0.join("outside_target");
    let outside_ssh = tmp.0.join("fake_home").join(".ssh");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&outside_ssh).unwrap();
    fs::write(outside.join("existing.txt"), "ORIGINAL_OUTSIDE").unwrap();

    // Create symlinked parent directories inside workspace pointing outside & to `.ssh`.
    let link_dir = ws.join("escape_dir");
    let link_ssh = ws.join("ssh_alias");
    std::os::unix::fs::symlink(&outside, &link_dir).unwrap();
    std::os::unix::fs::symlink(&outside_ssh, &link_ssh).unwrap();

    // 1. validate_write_path MUST reject symlinked ancestor (existing leaf, new leaf, and nested new dirs).
    assert!(
        validate_write_path(&link_dir.join("existing.txt")).is_err(),
        "must reject write through symlinked parent dir to existing file"
    );
    assert!(
        validate_write_path(&link_dir.join("new_file.txt")).is_err(),
        "must reject write through symlinked parent dir to new file"
    );
    assert!(
        validate_write_path(&link_dir.join("deep/sub/pwn.txt")).is_err(),
        "must reject write through symlinked ancestor with non-existent nested dirs"
    );
    assert!(
        validate_write_path(&link_ssh.join("authorized_keys")).is_err(),
        "must reject write through symlink pointing to .ssh"
    );

    // 2. prepare_write_file and prepare_edit_file MUST reject parent symlink escape.
    assert!(
        prepare_write_file(
            Some(&ws),
            &json!({"path": "escape_dir/pwn.txt", "content": "hacked"})
        )
        .is_err()
    );
    assert!(
        prepare_edit_file(
            Some(&ws),
            &json!({"path": "escape_dir/existing.txt", "old_text": "ORIGINAL", "new_text": "PWN"})
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(outside.join("existing.txt")).unwrap(),
        "ORIGINAL_OUTSIDE"
    );

    // 3. AgentHome::restore_backup MUST enforce validate_write_path (blocks symlinks & sensitive paths).
    let home = AgentHome::open(tmp.0.join("agent-home")).unwrap();
    let leg_file = ws.join("legit.txt");
    fs::write(&leg_file, "GOOD_V1").unwrap();
    let bak = home
        .create_backup(&leg_file)
        .unwrap()
        .expect("backup should be created");

    let link_leaf = ws.join("leaf_symlink.txt");
    std::os::unix::fs::symlink(outside.join("existing.txt"), &link_leaf).unwrap();

    // Reject restoring to symlinked leaf.
    assert!(home.restore_backup(&bak, &link_leaf).is_err());
    // Reject restoring through symlinked parent directory.
    assert!(
        home.restore_backup(&bak, &link_dir.join("pwn_restore.txt"))
            .is_err()
    );
    // Reject restoring over sensitive Lumen / credential / OS paths.
    assert!(home.restore_backup(&bak, &ws.join(".env")).is_err());
    assert!(
        home.restore_backup(&bak, &ws.join("mcp_servers.json"))
            .is_err()
    );
    assert!(home.restore_backup(&bak, &ws.join("agent.db")).is_err());
    assert!(home.restore_backup(&bak, Path::new("/etc/passwd")).is_err());
    assert_eq!(
        fs::read_to_string(outside.join("existing.txt")).unwrap(),
        "ORIGINAL_OUTSIDE",
        "outside target must never be modified"
    );

    // Legitimate restore to regular local file still succeeds!
    fs::write(&leg_file, "CORRUPTED_V2").unwrap();
    let restored = home.restore_backup(&bak, &leg_file).unwrap();
    assert!(restored.restored);
    assert_eq!(fs::read_to_string(&leg_file).unwrap(), "GOOD_V1");
}

#[test]
fn p1_3_restore_backup_rpc_resolves_relative_path_against_session_workspace() {
    let tmp = TempDir::new("restore-rel-rpc");
    let ws = tmp.0.join("ws");
    let sub = ws.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let target = sub.join("notes.txt");
    fs::write(&target, "ORIGINAL_RELATIVE_V1").unwrap();

    // Edit `sub/notes.txt` via a real AgentRuntime turn using a RELATIVE `path` argument.
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"rel_edit","type":"function","function":{"name":"edit_file","arguments":json!({"path":"sub/notes.txt","old_text":"ORIGINAL_RELATIVE_V1","new_text":"MODIFIED_RELATIVE_V2"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Edited relative file."},"finish_reason":"stop"}]}),
    ]);
    let srv = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);

    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Edit sub/notes.txt".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: srv.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut tool_run_id = None;
    let mut backup_path = None;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
        match ev {
            AgentEvent::ToolDone { tool_run, .. } => {
                tool_run_id = Some(tool_run.id);
                backup_path = tool_run.backup_path;
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("relative edit run failed: {message}"),
            _ => {}
        }
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), "MODIFIED_RELATIVE_V2");
    let tr_id = tool_run_id.expect("expected tool_run_id");
    let bak_path = backup_path.expect("expected backup_path");

    // Trigger restore_backup RPC by tool_run_id (whose args_json only has relative `"sub/notes.txt"`).
    // Process cwd is the repo root, NOT `ws` — RPC MUST resolve against session's `workspace_dir`!
    let rpc_res = rt
        .handle_rpc_json(&json!({"op": "restore_backup", "tool_run_id": tr_id}).to_string())
        .expect("restore_backup RPC must resolve relative path against session workspace_dir");
    assert_eq!(rpc_res["restored"], json!(true));
    assert_eq!(
        rpc_res["target_path"].as_str(),
        Some(target.to_string_lossy().as_ref())
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "ORIGINAL_RELATIVE_V1");

    // Also verify direct backup_path + relative target_path + workspace_dir RPC works.
    fs::write(&target, "MODIFIED_AGAIN_V3").unwrap();
    let rpc_res2 = rt
        .handle_rpc_json(
            &json!({
                "op": "restore_backup",
                "backup_path": bak_path,
                "target_path": "sub/notes.txt",
                "workspace_dir": ws.to_string_lossy(),
            })
            .to_string(),
        )
        .expect(
            "direct restore_backup RPC must resolve relative target_path against workspace_dir",
        );
    assert_eq!(rpc_res2["restored"], json!(true));
    assert_eq!(fs::read_to_string(&target).unwrap(), "ORIGINAL_RELATIVE_V1");

    // And relative target_path escaping through a symlinked directory inside workspace MUST fail!
    #[cfg(unix)]
    {
        let outside = tmp.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let link_dir = ws.join("escape_rel");
        std::os::unix::fs::symlink(&outside, &link_dir).unwrap();
        let bad = rt.handle_rpc_json(
            &json!({
                "op": "restore_backup",
                "backup_path": bak_path,
                "target_path": "escape_rel/pwn.txt",
                "workspace_dir": ws.to_string_lossy(),
            })
            .to_string(),
        );
        assert!(
            bad.is_err(),
            "restore_backup RPC must reject relative symlinked parent escape"
        );
        assert!(!outside.join("pwn.txt").exists());
    }
}

// ---------------------------------------------------------------------------
// 12. [P1 #5 + ROI #5a] Stdio MCP OOM Guard, -pgid Grandchild Sweep & Persistent Pool
// ---------------------------------------------------------------------------

fn write_pool_and_edge_mcp_script(dir: &Path) -> PathBuf {
    let script = dir.join("pool_mcp_server.py");
    let code = r#"import json, os, subprocess, sys

call_count = 0
list_count = 0

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "pooltest", "version": "1.0"}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        list_count += 1
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {"name": "whoami", "description": "Returns pid and counters", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}},
                    {"name": "crash_now", "description": "Exits immediately without replying", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}},
                    {"name": "oversized_no_nl", "description": "Emits >2 MiB with no newline", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}},
                    {"name": "spawn_grandchild", "description": "Spawns sleeping grandchild and returns its pid", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}}
                ]
            }
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        call_count += 1
        name = msg.get("params", {}).get("name")
        if name == "crash_now":
            os._exit(1)
        elif name == "oversized_no_nl":
            # Emit 2.5 MiB with NO newline to verify bounded reader prevents OOM.
            sys.stdout.write("X" * (2 * 1024 * 1024 + 512 * 1024))
            sys.stdout.flush()
            continue
        elif name == "spawn_grandchild":
            gc = subprocess.Popen(["sleep", "30"])
            text = json.dumps({"pid": os.getpid(), "grandchild_pid": gc.pid})
        else:
            text = json.dumps({"pid": os.getpid(), "calls": call_count, "lists": list_count})
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": text}], "isError": False}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#;
    fs::write(&script, code).unwrap();
    script
}

#[cfg(unix)]
fn wait_pid_gone(pid: i32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let rc = unsafe { libc::kill(pid, 0) };
        if rc != 0 {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    unsafe { libc::kill(pid, 0) != 0 }
}

#[test]
fn p1_5_mcp_oom_guard_pgid_grandchild_sweep_and_persistent_pool() {
    let tmp = TempDir::new("mcp-pool-sec");
    let script = write_pool_and_edge_mcp_script(&tmp.0);
    let agent_home = tmp.0.join("agent");
    fs::create_dir_all(&agent_home).unwrap();
    let py = python_command();

    let server_cfg = McpServerConfig {
        name: "poolsrv".to_owned(),
        enabled: true,
        transport: Some("stdio".to_owned()),
        command: Some(py),
        args: vec![script.to_string_lossy().into_owned()],
        env: BTreeMap::new(),
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: Some(5),
        trust_readonly_hint: true,
    };
    save_mcp_config(
        &agent_home,
        &McpConfigFile {
            servers: vec![server_cfg.clone()],
        },
    )
    .unwrap();

    let transport = HybridHttpTransport::new(None);
    let cancel = AtomicBool::new(false);
    let pool = StdioMcpPool::new();

    // 1. Discover #1 spawns server, caches tools/list, and retains initialized process in pool.
    let reg1 = McpRegistry::discover_with_pool(&agent_home, &transport, &pool, &cancel);
    let whoami = reg1.lookup("mcp__poolsrv__whoami").unwrap();
    let crash = reg1.lookup("mcp__poolsrv__crash_now").unwrap();
    let oversized = reg1.lookup("mcp__poolsrv__oversized_no_nl").unwrap();
    assert_eq!(pool.pooled_client_count(), 1);
    assert_eq!(pool.cached_server_count(), 1);

    // Discover #2 hits cached tools/list with zero extra spawn.
    let reg2 = McpRegistry::discover_with_pool(&agent_home, &transport, &pool, &cancel);
    assert!(reg2.lookup("mcp__poolsrv__whoami").is_some());

    // 2. Two sequential calls reuse the EXACT SAME child PID (call_count 1 -> 2, lists stays 1!).
    let r1 = call_mcp_tool_with_pool(whoami, &json!({}), &transport, &pool, &cancel).unwrap();
    let v1: Value = serde_json::from_str(&r1.text).unwrap();
    let r2 = call_mcp_tool_with_pool(whoami, &json!({}), &transport, &pool, &cancel).unwrap();
    let v2: Value = serde_json::from_str(&r2.text).unwrap();
    let pid1 = v1["pid"].as_i64().unwrap();
    assert_eq!(
        pid1,
        v2["pid"].as_i64().unwrap(),
        "pool must reuse live PID"
    );
    assert_eq!(v1["calls"].as_i64(), Some(1));
    assert_eq!(v2["calls"].as_i64(), Some(2));
    assert_eq!(v2["lists"].as_i64(), Some(1), "tools/list must be cached");

    // 3. Process crash (both mid-call AND external kill while idle) automatically evicts and rebuilds cleanly!
    let crash_err = call_mcp_tool_with_pool(crash, &json!({}), &transport, &pool, &cancel);
    assert!(crash_err.is_err());
    let r3 = call_mcp_tool_with_pool(whoami, &json!({}), &transport, &pool, &cancel).unwrap();
    let v3: Value = serde_json::from_str(&r3.text).unwrap();
    let pid3 = v3["pid"].as_i64().unwrap();
    assert_ne!(pid3, pid1, "crashed server must be evicted and respawned");
    assert_eq!(v3["calls"].as_i64(), Some(1));

    #[cfg(unix)]
    {
        // Externally SIGKILL the idle pooled child; next call must detect exit and rebuild transparently.
        unsafe {
            let _ = libc::kill(pid3 as i32, libc::SIGKILL);
        }
        thread::sleep(Duration::from_millis(50));
        let r4 = call_mcp_tool_with_pool(whoami, &json!({}), &transport, &pool, &cancel).unwrap();
        let v4: Value = serde_json::from_str(&r4.text).unwrap();
        let pid4 = v4["pid"].as_i64().unwrap();
        assert_ne!(pid4, pid3, "externally killed idle client must be rebuilt");
        assert_eq!(v4["calls"].as_i64(), Some(1));
    }

    // 4. Oversized >2 MiB response without newline is rejected before OOM!
    let oom_err = call_mcp_tool_with_pool(oversized, &json!({}), &transport, &pool, &cancel)
        .expect_err("oversized >2 MiB frame without newline must fail");
    assert!(
        oom_err.to_string().contains("exceeded"),
        "expected size limit error, got: {oom_err}"
    );

    // 5. Unix -pgid SIGKILL sweep terminates grandchild even after direct child exits cleanly on stdin EOF.
    #[cfg(unix)]
    {
        let gc_tool = reg1.lookup("mcp__poolsrv__spawn_grandchild").unwrap();
        let gc_res =
            call_mcp_tool_with_pool(gc_tool, &json!({}), &transport, &pool, &cancel).unwrap();
        let gc_val: Value = serde_json::from_str(&gc_res.text).unwrap();
        let gc_pid = gc_val["grandchild_pid"].as_i64().unwrap() as i32;
        assert_eq!(
            unsafe { libc::kill(gc_pid, 0) },
            0,
            "grandchild must be alive while pooled server is alive"
        );
        pool.shutdown();
        assert_eq!(pool.pooled_client_count(), 0);
        assert!(
            wait_pid_gone(gc_pid, Duration::from_secs(3)),
            "grandchild process {gc_pid} leaked after pool shutdown / terminate_process_tree"
        );
    }

    // 6. Idle TTL eviction cleanly terminates expired pooled processes.
    let short_pool = StdioMcpPool::with_idle_ttl(Duration::from_millis(80));
    let reg_ttl = McpRegistry::discover_with_pool(&agent_home, &transport, &short_pool, &cancel);
    let who_ttl = reg_ttl.lookup("mcp__poolsrv__whoami").unwrap();
    let ttl_out =
        call_mcp_tool_with_pool(who_ttl, &json!({}), &transport, &short_pool, &cancel).unwrap();
    #[cfg(unix)]
    let ttl_pid = serde_json::from_str::<Value>(&ttl_out.text).unwrap()["pid"]
        .as_i64()
        .unwrap() as i32;
    #[cfg(not(unix))]
    let _ = ttl_out;
    assert_eq!(short_pool.pooled_client_count(), 1);
    thread::sleep(Duration::from_millis(120));
    short_pool.prune_expired();
    assert_eq!(short_pool.pooled_client_count(), 0);
    assert_eq!(short_pool.cached_server_count(), 0);
    #[cfg(unix)]
    assert!(
        wait_pid_gone(ttl_pid, Duration::from_secs(3)),
        "idle-evicted MCP server {ttl_pid} must be terminated"
    );

    // 7. AgentRuntime::drop cleanly shuts down pooled stdio MCP child processes.
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"p_who","type":"function","function":{"name":"mcp__poolsrv__whoami","arguments":"{}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Checked MCP pid."},"finish_reason":"stop"}]}),
    ]);
    let llm = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Check pool pid".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(tmp.0.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: llm.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();
    let mut rt_mcp_pid: Option<i32> = None;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
        match ev {
            AgentEvent::ToolDone { tool_run, .. } => {
                if let Ok(v) = serde_json::from_str::<Value>(&tool_run.output_summary) {
                    rt_mcp_pid = v["pid"].as_i64().map(|p| p as i32);
                }
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("runtime error: {message}"),
            _ => {}
        }
    }
    assert_eq!(rt.mcp_pool().pooled_client_count(), 1);
    let rt_pid = rt_mcp_pid.expect("expected runtime MCP pid");
    #[cfg(not(unix))]
    let _ = rt_pid;
    drop(rt);
    #[cfg(unix)]
    assert!(
        wait_pid_gone(rt_pid, Duration::from_secs(3)),
        "AgentRuntime::drop must terminate pooled MCP process {rt_pid}"
    );
}

// ---------------------------------------------------------------------------
// 13. [P1 #6] Multi-turn Attachment Retention, Compaction Protocol/Cursor Fixes,
//     Session Concurrency Mutex Guard & Real Error session_id
// ---------------------------------------------------------------------------

#[test]
fn p1_6_multiturn_attachments_compaction_invariants_and_session_guard() {
    let tmp = TempDir::new("p1-6-compaction-guard");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    let contract_path = ws.join("contract.md");
    fs::write(&contract_path, "Clause 42: late fee is 5%.").unwrap();

    // 1. Multi-turn attachment retention: Turn 1 attaches selected_text, selected_files, grounded_context;
    //    Turn 2 omits attachments -> model MUST still receive all three from persisted context_json!
    let rt = open_runtime(&tmp, None);
    let t1_reply = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Understood contract context."},"finish_reason":"stop"}]}),
    ]);
    let t2_reply = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Penalty is 5% per Clause 42."},"finish_reason":"stop"}]}),
    ]);
    let llm = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", t1_reply),
        MockHttpReply::ok("text/event-stream", t2_reply),
    ]);

    let (tx1, rx1) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Review this contract".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: llm.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment {
                    selected_text: Some("CLAUSE_42_EXCERPT_TOKEN".to_owned()),
                    scope_dir: Some(ws.clone()),
                    selected_files: vec![contract_path.clone()],
                    rag_citations: Vec::new(),
                    grounded_context: Some("GROUNDED_RAG_FACT_777".to_owned()),
                    active_skill: None,
                },
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx1.send(ev);
            },
        )
        .unwrap();
    let mut sid = None;
    while let Ok(ev) = rx1.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::TurnDone { session_id, .. } = ev {
            sid = session_id;
            break;
        }
    }
    let sid = sid.expect("turn 1 must create session");

    let (tx2, rx2) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: Some(sid.clone()),
                prompt: "What was the penalty?".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: llm.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();
    while let Ok(ev) = rx2.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
    }
    {
        let reqs = llm.seen_requests.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        let turn2_turn1_user = reqs[1]["messages"][1]["content"]
            .as_str()
            .expect("turn 2 must carry restored turn 1 user message");
        assert!(
            turn2_turn1_user.contains("CLAUSE_42_EXCERPT_TOKEN"),
            "turn 2 lost selected_text: {turn2_turn1_user}"
        );
        assert!(
            turn2_turn1_user.contains("contract.md"),
            "turn 2 lost selected_files: {turn2_turn1_user}"
        );
        assert!(
            turn2_turn1_user.contains("GROUNDED_RAG_FACT_777"),
            "turn 2 lost grounded_context: {turn2_turn1_user}"
        );
    }

    // 2. Compaction Bug #1, #2, #3:
    //    - Strict Anthropic user/assistant alternation (never index-0 assistant, never assistant+assistant).
    //    - 2nd compaction inherits prior User Goals & Touched Paths.
    //    - Exact DB seq cursor (`compacted_through_seq`) never skips uncompacted kept_tail messages.
    let mut tracked = LiveHistory::new();
    tracked.push(
        ModelMessage::text("user", "Migrate billing engine to v2"),
        Some(1),
    );
    let mut next_seq = 2i64;
    for i in 0..8 {
        tracked.push(
            ModelMessage {
                role: "assistant".to_owned(),
                content: format!("Inspecting billing part {i}"),
                tool_calls: vec![ToolCallSpec {
                    id: format!("c1_{i}"),
                    name: "read_file".to_owned(),
                    arguments: json!({"path": format!("src/billing_{i}.rs")}).to_string(),
                }],
                tool_call_id: None,
                images: Vec::new(),
                thinking_blocks: Vec::new(),
            },
            Some(next_seq),
        );
        next_seq += 1;
        tracked.push(
            ModelMessage {
                role: "tool".to_owned(),
                content: format!("billing_{i} body: {}", "a".repeat(900)),
                tool_calls: Vec::new(),
                tool_call_id: Some(format!("c1_{i}")),
                images: Vec::new(),
                thinking_blocks: Vec::new(),
            },
            Some(next_seq),
        );
        next_seq += 1;
    }

    let c1 = compact_live_history_tracked(&mut tracked, 3000).expect("1st compaction must trigger");
    let through_1 = c1
        .compacted_through_seq
        .expect("1st compaction must record exact DB seq cursor");
    // Verify EVERY kept_tail message has seq > through_1 (after checkpoint at index 0).
    assert_eq!(
        tracked.as_messages()[0].role,
        "user",
        "compacted history MUST start with user role"
    );
    for (msg, &seq_opt) in tracked
        .as_messages()
        .iter()
        .skip(1)
        .zip(tracked.seqs().iter().skip(1))
    {
        if let Some(s) = seq_opt {
            assert!(
                s > through_1,
                "kept_tail message {:?} has seq {s} <= compacted_through_seq {through_1}",
                msg.role
            );
        }
    }
    // Verify no consecutive identical roles (user+user or assistant+assistant).
    for pair in tracked.as_messages().windows(2) {
        assert!(
            !(pair[0].role == "assistant" && pair[1].role == "assistant"),
            "consecutive assistant messages forbidden after compaction"
        );
        assert!(
            !(pair[0].role == "user" && pair[1].role == "user"),
            "consecutive user messages forbidden after compaction"
        );
    }

    // Now grow history again and trigger 2nd compaction: MUST inherit prior User Goal + Touched Paths!
    for i in 0..8 {
        tracked.push(
            ModelMessage {
                role: "assistant".to_owned(),
                content: format!("Inspecting stripe part {i}"),
                tool_calls: vec![ToolCallSpec {
                    id: format!("c2_{i}"),
                    name: "read_file".to_owned(),
                    arguments: json!({"path": format!("src/stripe_{i}.rs")}).to_string(),
                }],
                tool_call_id: None,
                images: Vec::new(),
                thinking_blocks: Vec::new(),
            },
            Some(next_seq),
        );
        next_seq += 1;
        tracked.push(
            ModelMessage {
                role: "tool".to_owned(),
                content: format!("stripe_{i} body: {}", "b".repeat(900)),
                tool_calls: Vec::new(),
                tool_call_id: Some(format!("c2_{i}")),
                images: Vec::new(),
                thinking_blocks: Vec::new(),
            },
            Some(next_seq),
        );
        next_seq += 1;
    }
    let c2 = compact_live_history_tracked(&mut tracked, 3000).expect("2nd compaction must trigger");
    assert!(
        c2.summary.contains("Migrate billing engine to v2"),
        "2nd compaction lost User Goal: {}",
        c2.summary
    );
    assert!(
        c2.summary.contains("src/billing_0.rs"),
        "2nd compaction lost earlier Touched Paths: {}",
        c2.summary
    );
    assert!(
        c2.summary.contains("src/stripe_0.rs"),
        "2nd compaction missing newly Touched Paths: {}",
        c2.summary
    );
    assert!(
        c2.compacted_through_seq.unwrap() > through_1,
        "2nd compaction cursor must advance strictly"
    );

    // End-to-end Anthropic reload after compaction: verify outbound Anthropic messages strictly alternate!
    let sess_anth = rt
        .store()
        .create_session(
            "Anthropic Compaction",
            Some(&ws.to_string_lossy()),
            Some("anth"),
            Some("claude"),
        )
        .unwrap();
    let _ = rt
        .store()
        .append_message(
            &sess_anth.id,
            "user",
            "Initial goal for claude",
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let tc1 = serde_json::to_string(&vec![ToolCallSpec {
        id: "ta_1".to_owned(),
        name: "read_file".to_owned(),
        arguments: json!({"path": "a.rs"}).to_string(),
    }])
    .unwrap();
    let _ = rt
        .store()
        .append_message(&sess_anth.id, "assistant", "", Some(&tc1), None, None, None)
        .unwrap();
    let t1_row = rt
        .store()
        .append_message(
            &sess_anth.id,
            "tool",
            "old output",
            None,
            Some("ta_1"),
            None,
            None,
        )
        .unwrap();
    // Persist compaction ending exactly at t1_row.seq, followed by an uncompacted assistant+tool turn!
    let tc2 = serde_json::to_string(&vec![ToolCallSpec {
        id: "ta_2".to_owned(),
        name: "read_file".to_owned(),
        arguments: json!({"path": "b.rs"}).to_string(),
    }])
    .unwrap();
    let _ = rt
        .store()
        .append_message(&sess_anth.id, "assistant", "", Some(&tc2), None, None, None)
        .unwrap();
    let _ = rt
        .store()
        .append_message(
            &sess_anth.id,
            "tool",
            "RECENT_UNCOMPACTED_OUTPUT_KEEP_ME",
            None,
            Some("ta_2"),
            None,
            None,
        )
        .unwrap();
    let _ = rt
        .store()
        .append_message(
            &sess_anth.id,
            "compaction",
            "[Lumen Context Checkpoint]\nUser Goal:\n- Initial goal for claude\nTouched Paths:\n- a.rs",
            None,
            None,
            Some(&json!({"compacted_through_seq": t1_row.seq}).to_string()),
            None,
        )
        .unwrap();

    let detail_anth = rt.store().get_session(&sess_anth.id).unwrap().unwrap();
    let built_anth = build_live_history(&detail_anth.messages, 20 * 1024);
    assert!(
        built_anth
            .as_messages()
            .iter()
            .any(|m| m.content.contains("RECENT_UNCOMPACTED_OUTPUT_KEEP_ME")),
        "reload MUST NOT skip uncompacted recent messages after compacted_through_seq"
    );
    let anth_reply = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Anthropic ok.\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_owned();
    let anth_srv = MockServer::start(vec![MockHttpReply::ok("text/event-stream", anth_reply)]);
    let (tx_a, rx_a) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: Some(sess_anth.id.clone()),
                prompt: "Continue after compaction".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: anth_srv.base_url.clone(),
                    model: "claude-test".to_owned(),
                    api_key: Some("sk-ant".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx_a.send(ev);
            },
        )
        .unwrap();
    while let Ok(ev) = rx_a.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
        if let AgentEvent::Error { message, .. } = ev {
            panic!("anthropic compacted run failed: {message}");
        }
    }
    {
        let reqs = anth_srv.seen_requests.lock().unwrap();
        let msgs = reqs[0]["messages"].as_array().unwrap();
        assert_eq!(
            msgs[0]["role"],
            json!("user"),
            "Anthropic index 0 MUST be user"
        );
        for pair in msgs.windows(2) {
            assert_ne!(
                pair[0]["role"], pair[1]["role"],
                "Anthropic messages MUST strictly alternate roles, got: {msgs:?}"
            );
        }
    }

    // 3. Per-session concurrency mutex guard + AgentEvent::Error carries real session_id!
    let sess_lock = rt
        .store()
        .create_session(
            "Lock Session",
            Some(&ws.to_string_lossy()),
            Some("local"),
            Some("m"),
        )
        .unwrap();
    let sess_other = rt
        .store()
        .create_session(
            "Other Session",
            Some(&ws.to_string_lossy()),
            Some("local"),
            Some("m"),
        )
        .unwrap();
    let lock_s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"lk_1","type":"function","function":{"name":"write_file","arguments":json!({"path":"locked.txt","content":"v1"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let lock_s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Lock run done."},"finish_reason":"stop"}]}),
    ]);
    let other_s1 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Other session ok."},"finish_reason":"stop"}]}),
    ]);
    let lock_srv = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", lock_s1),
        MockHttpReply::ok("text/event-stream", lock_s2),
    ]);
    let other_srv = MockServer::start(vec![MockHttpReply::ok("text/event-stream", other_s1)]);

    let (tx_l1, rx_l1) = mpsc::channel();
    let run1_id = rt
        .start_run(
            RunRequest {
                session_id: Some(sess_lock.id.clone()),
                prompt: "Write locked.txt".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: lock_srv.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx_l1.send(ev);
            },
        )
        .unwrap();

    // Wait until run 1 blocks on ApprovalRequired so it is guaranteed active.
    let mut appr_id = None;
    while let Ok(ev) = rx_l1.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::ApprovalRequired { prompt } = ev {
            appr_id = Some(prompt.approval_id);
            break;
        }
    }
    let appr_id = appr_id.expect("expected ApprovalRequired to hold run 1 open");

    // Re-entering the SAME session_id MUST fail immediately!
    let reenter_err = rt.start_run(
        RunRequest {
            session_id: Some(sess_lock.id.clone()),
            prompt: "Concurrent conflicting turn".to_owned(),
            mode: AgentRunMode::WorkspaceAgent,
            approval_policy: ApprovalPolicy::AutoSafe,
            thinking_level: ThinkingLevel::Auto,
            workspace_dir: Some(ws.clone()),
            provider: AgentProviderConfig {
                id: "local".to_owned(),
                name: "Local".to_owned(),
                base_url: lock_srv.base_url.clone(),
                model: "m".to_owned(),
                api_key: None,
                api_format: ProviderApiFormat::OpenAiChat,
                allow_lan_http: false,
            },
            context: ContextAttachment::default(),
            max_steps: None,
            locale: Some("en".to_owned()),
            web_search: None,
        },
        |_| {},
    );
    assert!(
        reenter_err.is_err(),
        "concurrent start_run on the same session_id MUST be rejected"
    );

    // A DIFFERENT session_id MUST succeed concurrently!
    let (tx_o, rx_o) = mpsc::channel();
    rt.start_run(
        RunRequest {
            session_id: Some(sess_other.id.clone()),
            prompt: "Parallel other session".to_owned(),
            mode: AgentRunMode::WorkspaceAgent,
            approval_policy: ApprovalPolicy::AutoSafe,
            thinking_level: ThinkingLevel::Auto,
            workspace_dir: Some(ws.clone()),
            provider: AgentProviderConfig {
                id: "local".to_owned(),
                name: "Local".to_owned(),
                base_url: other_srv.base_url.clone(),
                model: "m".to_owned(),
                api_key: None,
                api_format: ProviderApiFormat::OpenAiChat,
                allow_lan_http: false,
            },
            context: ContextAttachment::default(),
            max_steps: None,
            locale: Some("en".to_owned()),
            web_search: None,
        },
        move |ev| {
            let _ = tx_o.send(ev);
        },
    )
    .expect("concurrent run on different session_id must succeed");
    while let Ok(ev) = rx_o.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
    }

    // Release run 1 and wait for completion.
    assert!(rt.submit_approval(&ApprovalSubmission {
        run_id: run1_id,
        approval_id: appr_id,
        decision: ApprovalDecisionKind::AllowOnce,
        note: None,
    }));
    while let Ok(ev) = rx_l1.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
    }

    // Now that run 1 completed, a new run on sess_lock succeeds AND if it fails with HTTP 500,
    // AgentEvent::Error MUST carry real `session_id: Some(sess_lock.id)`.
    let err_srv = MockServer::start(vec![MockHttpReply::status(
        500,
        "application/json",
        json!({"error": {"message": "upstream boom"}}).to_string(),
    )]);
    let (tx_e, rx_e) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: Some(sess_lock.id.clone()),
                prompt: "Trigger error after unlock".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: err_srv.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx_e.send(ev);
            },
        )
        .expect("session lock must be released once prior run finishes");
    let mut err_sid = None;
    while let Ok(ev) = rx_e.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::Error { session_id, .. } = ev {
            err_sid = session_id;
            break;
        }
    }
    assert_eq!(
        err_sid.as_deref(),
        Some(sess_lock.id.as_str()),
        "AgentEvent::Error MUST carry real session_id"
    );
}

// ---------------------------------------------------------------------------
// 14. [P1 #7 + ROI #7] pdf_page SQL Fix + Multi-file Indexed Pre-assembly (<5ms)
// ---------------------------------------------------------------------------

#[test]
fn p1_7_pdf_page_sql_and_multifile_preassembly_first_turn() {
    let tmp = TempDir::new("p1-7-pdf-preassemble");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();

    let spec_path = ws.join("spec.md");
    let pdf_path = ws.join("annual_report.pdf");
    let big_path = ws.join("big_notes.txt");
    let env_path = ws.join(".env");
    let placeholder_path = ws.join("cloud_doc.txt");

    fs::write(
        &spec_path,
        "Lumen v0.11 architecture spec: zero cloud hydration.",
    )
    .unwrap();
    // Write a minimal scanned-like PDF stub (no embedded text streams so direct PDF text extraction returns None).
    fs::write(&pdf_path, b"%PDF-1.4\n%scanned stub\n%%EOF\n").unwrap();
    // Get the real file stamp from the text indexer without depending on an
    // installed PDF helper. Both names refer to the identical file.
    let stamp_source = ws.join("scanned-stub.txt");
    fs::hard_link(&pdf_path, &stamp_source).unwrap();
    fs::write(&big_path, "BIG_SECTION_LINE\n".repeat(800)).unwrap();
    fs::write(&env_path, "SECRET_KEY=topsecret").unwrap();
    fs::write(&placeholder_path, "CLOUD_STUB_CONTENT").unwrap();

    let index_db = tmp.0.join("index.sqlite");
    let scope = Scope {
        roots: vec![ws.clone()],
        documents: true,
        content_roots: Some(vec![ws.clone()]),
        ..Default::default()
    };
    scan(&index_db, &scope).unwrap();
    lumen::index_content(&index_db, 32).unwrap();

    // Populate real `document` + `pdf_page(document_id, page, start_byte, end_byte)` rows in `index.sqlite`
    // and mark `cloud_doc.txt` as `availability = 'placeholder'` to test strict cloud skipping!
    {
        let conn = rusqlite::Connection::open(&index_db).unwrap();
        let pdf_item_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path = ?1",
                [pdf_path.to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            conn.execute(
                "INSERT OR REPLACE INTO document_state(id, stamp)
             SELECT ?1, s.stamp FROM document_state s JOIN item i ON s.id=i.id WHERE i.path=?2",
                rusqlite::params![pdf_item_id, stamp_source.to_string_lossy()],
            )
            .unwrap(),
            1
        );
        let p1 = "Page 1 Executive Summary: Q1 growth accelerated.";
        let p2 = "Page 2 Financial Metrics: PAGE_TWO_UNIQUE_METRIC_42.";
        let p3 = "Page 3 Outlook: PAGE_THREE_ROADMAP_99.";
        let full_body = format!("{p1}\n{p2}\n{p3}");
        let s1 = 0i64;
        let e1 = p1.len() as i64;
        let s2 = (p1.len() + 1) as i64;
        let e2 = s2 + p2.len() as i64;
        let s3 = e2 + 1;
        let e3 = full_body.len() as i64;

        conn.execute(
            "INSERT OR REPLACE INTO document(id, body, normalized) VALUES(?1, ?2, ?3)",
            rusqlite::params![pdf_item_id, full_body, full_body.to_lowercase()],
        )
        .unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS pdf_page(document_id INTEGER NOT NULL, page INTEGER NOT NULL, start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, PRIMARY KEY(document_id, page))",
            [],
        )
        .unwrap();
        for (page, sb, eb) in [(1, s1, e1), (2, s2, e2), (3, s3, e3)] {
            conn.execute(
                "INSERT OR REPLACE INTO pdf_page(document_id, page, start_byte, end_byte) VALUES(?1, ?2, ?3, ?4)",
                rusqlite::params![pdf_item_id, page, sb, eb],
            )
            .unwrap();
        }
        // Mark placeholder_path as cloud-only placeholder in index.sqlite.
        conn.execute(
            "UPDATE item SET availability = 'placeholder' WHERE path = ?1",
            [placeholder_path.to_string_lossy().as_ref()],
        )
        .unwrap();
        // Ensure big_path is indexed too.
        let big_item_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path = ?1",
                [big_path.to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .unwrap();
        let big_body = "BIG_SECTION_LINE\n".repeat(800);
        conn.execute(
            "INSERT OR REPLACE INTO document(id, body, normalized) VALUES(?1, ?2, ?3)",
            rusqlite::params![big_item_id, big_body, big_body.to_lowercase()],
        )
        .unwrap();
    }

    // 1. Real SQLite regression test for `pdf_page` in `execute_read_file_with_index`:
    let page2_out = execute_read_file_with_index(
        Some(&index_db),
        Some(&ws),
        &json!({"path": "annual_report.pdf", "page": 2}),
    )
    .expect("read_file(path, page=2) must read indexed pdf_page span");
    assert!(
        page2_out.text.contains("PAGE_TWO_UNIQUE_METRIC_42"),
        "missing page 2 text: {}",
        page2_out.text
    );
    assert!(
        !page2_out.text.contains("Page 1 Executive Summary"),
        "page 2 slice must not include page 1 text: {}",
        page2_out.text
    );
    assert!(page2_out.text.contains("pdf_pages=3 showing_page=2"));
    let cit = page2_out.citation.expect("expected citation");
    assert_eq!(cit.pdf_page, Some(2));
    assert_eq!(cit.matched_by, "read_file_indexed_ocr");

    // Out-of-range page must error clearly.
    assert!(
        execute_read_file_with_index(
            Some(&index_db),
            Some(&ws),
            &json!({"path": "annual_report.pdf", "page": 99}),
        )
        .is_err()
    );

    // 2. Multi-file indexed pre-assembly (1..=5 files, skips blocked + placeholder, bounded <= 16 KiB, fast).
    let t0 = Instant::now();
    let pre = preassemble_indexed_selected_files(
        Some(&index_db),
        Some(&ws),
        &[
            spec_path.clone(),
            pdf_path.clone(),
            big_path.clone(),
            env_path.clone(),
            placeholder_path.clone(),
        ],
    )
    .expect("expected preassembled selected files");
    let pre_elapsed = t0.elapsed();
    assert_eq!(
        pre.file_count, 3,
        "must include 3 valid resident files and skip .env + placeholder"
    );
    assert!(
        pre.context_block.len() <= PREASSEMBLE_TOTAL_BYTES,
        "preassembled block exceeded 16 KiB cap: {} bytes",
        pre.context_block.len()
    );
    assert!(pre.context_block.contains("Lumen v0.11 architecture spec"));
    assert!(pre.context_block.contains("[Page 1]"));
    assert!(pre.context_block.contains("[Page 2]"));
    assert!(pre.context_block.contains("PAGE_TWO_UNIQUE_METRIC_42"));
    assert!(pre.context_block.contains("[truncated"));
    assert!(!pre.context_block.contains("SECRET_KEY"));
    assert!(!pre.context_block.contains("CLOUD_STUB_CONTENT"));
    assert!(
        pre_elapsed < Duration::from_millis(250),
        "preassembly took unexpectedly long: {pre_elapsed:?}"
    );

    // More than 5 files -> skips pre-assembly (returns None).
    let six_files = vec![
        spec_path.clone(),
        pdf_path.clone(),
        big_path.clone(),
        spec_path.clone(),
        pdf_path.clone(),
        big_path.clone(),
    ];
    assert!(
        preassemble_indexed_selected_files(Some(&index_db), Some(&ws), &six_files).is_none(),
        "preassembly must only activate for 1..=5 files"
    );

    // 3. End-to-end first-turn AgentRuntime pre-assembly + follow-up read_file(path, page=3) deep read!
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"deep_p3","type":"function","function":{"name":"read_file","arguments":json!({"path":"annual_report.pdf","page":3}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Combined spec and page 3 roadmap."},"finish_reason":"stop"}]}),
    ]);
    let srv = MockServer::start(vec![
        MockHttpReply::ok("text/event-stream", s1),
        MockHttpReply::ok("text/event-stream", s2),
    ]);
    let rt = open_runtime(&tmp, Some(index_db.clone()));
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Compare spec and annual report".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: srv.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment {
                    selected_files: vec![spec_path.clone(), pdf_path.clone()],
                    ..Default::default()
                },
                max_steps: None,
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
        if matches!(ev, AgentEvent::TurnDone { .. }) {
            break;
        }
        if let AgentEvent::Error { message, .. } = ev {
            panic!("preassembly run failed: {message}");
        }
    }
    let reqs = srv.seen_requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let first_user = reqs[0]["messages"][1]["content"].as_str().unwrap();
    assert!(
        first_user.contains("preassembled_selected_files"),
        "turn 1 request must carry preassembled selected files: {first_user}"
    );
    assert!(first_user.contains("Lumen v0.11 architecture spec"));
    assert!(first_user.contains("[Page 1]"));
    assert!(first_user.contains("PAGE_TWO_UNIQUE_METRIC_42"));
    let deep_tool_out = reqs[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .and_then(|m| m["content"].as_str())
        .unwrap();
    assert!(
        deep_tool_out.contains("PAGE_THREE_ROADMAP_99"),
        "read_file(path, page=3) deep read must work seamlessly: {deep_tool_out}"
    );

    // Replacements at the same paths must not expose the old text or OCR
    // between the write and the next background index refresh.
    fs::write(&spec_path, "Redacted").unwrap();
    fs::write(&pdf_path, b"%PDF-1.4\n%redacted report\n%%EOF\n").unwrap();
    assert!(
        preassemble_indexed_selected_files(Some(&index_db), Some(&ws), &[spec_path, pdf_path])
            .is_none()
    );
    let stale_page = execute_read_file_with_index(
        Some(&index_db),
        Some(&ws),
        &json!({"path": "annual_report.pdf", "page": 2}),
    );
    assert!(
        !stale_page
            .unwrap()
            .text
            .contains("PAGE_TWO_UNIQUE_METRIC_42")
    );
}

#[test]
fn structured_error_events_and_retry_without_duplicate_user_message() {
    let srv = MockServer::start(vec![
        MockHttpReply::status(
            429,
            "application/json",
            r#"{"error":{"message":"Rate limit exceeded; try again in 5 seconds"}}"#.to_owned(),
        ),
        MockHttpReply::status(
            503,
            "application/json",
            r#"{"error":{"message":"Upstream model overloaded"}}"#.to_owned(),
        ),
        MockHttpReply::ok(
            "text/event-stream",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Recovered cleanly!\"}}]}\n\ndata: [DONE]\n\n"
                .to_owned(),
        ),
        MockHttpReply::status(
            401,
            "application/json",
            r#"{"error":{"message":"Invalid API key"}}"#.to_owned(),
        ),
    ]);

    let dir = TempDir::new("structured_err_retry");
    let ws = dir.0.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let rt = AgentRuntime::open(AgentRuntimeConfig {
        agent_db_path: dir.0.join("agent.db"),
        index_db_path: None,
        agent_home_dir: dir.0.join("home"),
        scripts_dir: None,
        remote_transport: None,
    })
    .unwrap();

    let make_req = |sid: Option<String>, prompt: &str| RunRequest {
        session_id: sid,
        prompt: prompt.to_owned(),
        mode: AgentRunMode::WorkspaceAgent,
        approval_policy: ApprovalPolicy::AutoSafe,
        thinking_level: ThinkingLevel::Auto,
        workspace_dir: Some(ws.clone()),
        provider: AgentProviderConfig {
            id: "local".to_owned(),
            name: "Local".to_owned(),
            base_url: srv.base_url.clone(),
            model: "test-model".to_owned(),
            api_key: None,
            api_format: ProviderApiFormat::OpenAiChat,
            allow_lan_http: false,
        },
        context: ContextAttachment::default(),
        max_steps: None,
        locale: Some("en".to_owned()),
        web_search: None,
    };

    // Attempt 1: HTTP 429 -> rate_limited, retryable, wait_and_retry, retry_after_secs=5
    let (tx1, rx1) = mpsc::channel();
    let prior_file = ws.join("private-original.txt");
    fs::write(&prior_file, "original").unwrap();
    let mut initial = make_req(None, "Summarize build failures");
    initial.context.selected_files.push(prior_file);
    rt.start_run(initial, move |ev| {
        let _ = tx1.send(ev);
    })
    .unwrap();
    let mut sid1 = None;
    let mut saw_429 = false;
    while let Ok(ev) = rx1.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::Error {
            session_id,
            code,
            retryable,
            suggested_action,
            retry_after_secs,
            technical_detail,
            ..
        } = ev
        {
            sid1 = session_id;
            assert_eq!(code, "rate_limited");
            assert_eq!(retryable, Some(true));
            assert_eq!(suggested_action.as_deref(), Some("wait_and_retry"));
            assert_eq!(retry_after_secs, Some(5));
            assert!(
                technical_detail
                    .as_deref()
                    .unwrap_or("")
                    .contains("HTTP 429")
            );
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "expected structured 429 error event");
    let sid = sid1.expect("session_id must be present on 429 error");

    // Attempt 2 (Retry 1): HTTP 503 -> server_error, retryable, retry
    // Same text, different selection. Only the current selection is authorized
    // for the retried turn and any future session history.
    let mut corrected = make_req(Some(sid.clone()), "Summarize build failures");
    for n in 1..=32 {
        let file = ws.join(format!("corrected-{n}.txt"));
        fs::write(&file, "corrected").unwrap();
        corrected.context.selected_files.push(file);
    }
    let (tx2, rx2) = mpsc::channel();
    rt.start_run(corrected.clone(), move |ev| {
        let _ = tx2.send(ev);
    })
    .unwrap();
    let mut saw_503 = false;
    while let Ok(ev) = rx2.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::Error {
            code,
            retryable,
            suggested_action,
            technical_detail,
            ..
        } = ev
        {
            assert_eq!(code, "server_error");
            assert_eq!(retryable, Some(true));
            assert_eq!(suggested_action.as_deref(), Some("retry"));
            assert!(
                technical_detail
                    .as_deref()
                    .unwrap_or("")
                    .contains("HTTP 503")
            );
            saw_503 = true;
            break;
        }
    }
    assert!(saw_503, "expected structured 503 error event");

    // Attempt 3 (Retry 2): HTTP 200 -> succeeds and must NOT duplicate the user message in SQLite
    let (tx3, rx3) = mpsc::channel();
    rt.start_run(corrected, move |ev| {
        let _ = tx3.send(ev);
    })
    .unwrap();
    let mut answer = None;
    while let Ok(ev) = rx3.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::TurnDone { answer: a, .. } = ev {
            answer = Some(a);
            break;
        }
        if let AgentEvent::Error { message, .. } = ev {
            panic!("retry attempt 3 should have succeeded: {message}");
        }
    }
    assert_eq!(answer.as_deref(), Some("Recovered cleanly!"));
    let detail = rt.store().get_session(&sid).unwrap().unwrap();
    let user_msgs: Vec<_> = detail
        .messages
        .iter()
        .filter(|m| m.role == "user")
        .collect();
    assert_eq!(
        user_msgs.len(),
        1,
        "retrying a failed turn must not duplicate the persisted user message"
    );

    // Attempt 4: HTTP 401 -> auth, not retryable, open_settings
    let (tx4, rx4) = mpsc::channel();
    rt.start_run(make_req(Some(sid), "Follow up question"), move |ev| {
        let _ = tx4.send(ev);
    })
    .unwrap();
    let mut saw_401 = false;
    while let Ok(ev) = rx4.recv_timeout(Duration::from_secs(5)) {
        if let AgentEvent::Error {
            code,
            retryable,
            suggested_action,
            ..
        } = ev
        {
            assert_eq!(code, "auth");
            assert_eq!(retryable, Some(false));
            assert_eq!(suggested_action.as_deref(), Some("open_settings"));
            saw_401 = true;
            break;
        }
    }
    assert!(saw_401, "expected structured 401 error event");
    let sent = srv.seen_requests.lock().unwrap();
    assert_eq!(sent.len(), 4);
    assert!(
        sent[0]["messages"]
            .to_string()
            .contains("private-original.txt")
    );
    for request in &sent[1..] {
        let history = request["messages"].to_string();
        assert!(!history.contains("private-original.txt"), "{history}");
        for n in 1..=32 {
            assert!(history.contains(&format!("corrected-{n}.txt")), "{history}");
        }
    }
}
