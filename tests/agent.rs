use lumen::{
    Scope,
    agent::{
        AgentRuntime, AgentRuntimeConfig,
        compaction::{build_model_history, truncate_tool_output},
        policy::{is_blocked_agent_path, is_readonly_shell_command, needs_terminal_handoff},
        types::{
            AgentEvent, AgentProviderConfig, AgentRunMode, ApprovalDecisionKind, ApprovalPolicy,
            ApprovalSubmission, ContextAttachment, ProviderApiFormat, RunRequest, StoredMessage,
            ThinkingLevel,
        },
    },
    scan,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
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
            let p = base.join(format!("lumen-agent-{tag}-{}-{n}", std::process::id()));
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

struct MockLlmServer {
    base_url: String,
    seen_requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockLlmServer {
    fn start(replies: Vec<(&'static str, String)>) -> Self {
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
                        let (ctype, payload) = q.lock().unwrap().pop_front().unwrap_or((
                            "application/json",
                            json!({"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]})
                                .to_string(),
                        ));
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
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

impl Drop for MockLlmServer {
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

#[test]
fn launcher_quick_readonly_tools_no_db_junk_and_promote_to_session() {
    let tmp = TempDir::new("quick-rag");
    let docs = tmp.0.join("docs");
    fs::create_dir(&docs).unwrap();
    let note_path = docs.join("budget-2026.md");
    fs::write(&note_path, "# Q3 Budget\nServer budget is 42,000 RMB.\n").unwrap();

    let index_db = tmp.0.join("index.sqlite");
    let scope = Scope {
        roots: vec![docs.clone()],
        documents: true,
        ..Default::default()
    };
    scan(&index_db, &scope).unwrap();
    let _ = lumen::index_content(&index_db, 32);

    // Step 1: model calls lumen_search; Step 2: model calls read_file; Step 3: final cited answer.
    let step1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"lumen_search","arguments":"{\"query\":\"budget\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let step2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_2","type":"function","function":{"name":"read_file","arguments":serde_json::to_string(&json!({"path": note_path.to_string_lossy()})).unwrap()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let step3 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"The server budget is "}}]}),
        json!({"choices":[{"delta":{"content":"42,000 RMB [1]."},"finish_reason":"stop"}]}),
    ]);

    let server = MockLlmServer::start(vec![
        ("text/event-stream", step1),
        ("text/event-stream", step2),
        ("text/event-stream", step3),
    ]);

    let rt = open_runtime(&tmp, Some(index_db));
    let (tx, rx) = mpsc::channel();
    let req = RunRequest {
        session_id: None,
        prompt: "What is the server budget?".to_owned(),
        mode: AgentRunMode::LauncherQuick,
        approval_policy: ApprovalPolicy::Ask,
        thinking_level: ThinkingLevel::Auto,
        workspace_dir: Some(docs),
        provider: AgentProviderConfig {
            id: "local".to_owned(),
            name: "Local".to_owned(),
            base_url: server.base_url.clone(),
            model: "test-model".to_owned(),
            api_key: None,
            api_format: ProviderApiFormat::OpenAiChat,
            allow_lan_http: false,
        },
        context: ContextAttachment::default(),
        max_steps: Some(6),
        locale: Some("en".to_owned()),
        web_search: None,
    };

    let _run_id = rt
        .start_run(req, move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let done = matches!(ev, AgentEvent::TurnDone { .. } | AgentEvent::Error { .. });
        events.push(ev);
        if done {
            break;
        }
    }

    assert!(
        !events.iter().any(|e| matches!(
            e,
            AgentEvent::ApprovalRequired { .. } | AgentEvent::EscalatedToWindow { .. }
        )),
        "read-only quick QA must not prompt approval or escalate: {events:?}"
    );

    let (answer, citations, transient) = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::TurnDone {
                answer,
                citations,
                transient,
                session_id,
                ..
            } => {
                assert!(session_id.is_none(), "LauncherQuick must remain transient");
                Some((answer.clone(), citations.clone(), transient.clone()))
            }
            _ => None,
        })
        .expect("TurnDone missing");

    assert!(answer.contains("42,000 RMB"), "unexpected answer: {answer}");
    assert!(
        citations.iter().any(|c| c.path.ends_with("budget-2026.md")),
        "missing citation: {citations:?}"
    );
    assert!(
        rt.store().list_sessions(20, false).unwrap().is_empty(),
        "transient LauncherQuick must not pollute agent.db"
    );

    // Promote transient turn into persistent agent.db and verify FTS5 search finds it.
    let promoted = rt
        .handle_rpc_json(&json!({"op": "promote_qa", "transient": transient.unwrap()}).to_string())
        .unwrap();
    let sid = promoted["detail"]["session"]["id"].as_str().unwrap();
    assert!(!sid.is_empty());

    let searched = rt
        .handle_rpc_json(&json!({"op": "search_sessions", "query": "42,000"}).to_string())
        .unwrap();
    assert_eq!(searched["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(searched["sessions"][0]["id"].as_str().unwrap(), sid);
}

#[test]
fn launcher_auto_escalates_on_l1_edit_with_approval_diff_backup_and_restore() {
    let tmp = TempDir::new("escalate-edit");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    let target = ws.join("config.toml");
    let original = "port = 8080\nmode = \"dev\"\n";
    fs::write(&target, original).unwrap();

    let edit_args = json!({
        "path": target.to_string_lossy(),
        "old_text": "port = 8080",
        "new_text": "port = 9090"
    })
    .to_string();

    let step1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c_edit","type":"function","function":{"name":"edit_file","arguments":edit_args}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let step2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Updated port to 9090."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", step1),
        ("text/event-stream", step2),
    ]);
    let rt = open_runtime(&tmp, None);

    let (tx, rx) = mpsc::channel();
    let req = RunRequest {
        session_id: None,
        prompt: "Change port to 9090".to_owned(),
        mode: AgentRunMode::LauncherQuick,
        approval_policy: ApprovalPolicy::Ask,
        thinking_level: ThinkingLevel::Auto,
        workspace_dir: Some(ws),
        provider: AgentProviderConfig {
            id: "local".to_owned(),
            name: "Local".to_owned(),
            base_url: server.base_url.clone(),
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

    let run_id = rt
        .start_run(req, move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

    let mut escalated_sid = None;
    let mut approval_prompt = None;
    let mut tool_run_id = None;
    let deadline = Instant::now() + Duration::from_secs(10);

    while Instant::now() < deadline {
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        match ev {
            AgentEvent::EscalatedToWindow { session_id, .. } => {
                escalated_sid = Some(session_id);
            }
            AgentEvent::ApprovalRequired { prompt } => {
                // File MUST NOT be modified while blocked on approval!
                assert_eq!(fs::read_to_string(&target).unwrap(), original);
                let diff = prompt.diff_preview.as_deref().unwrap_or("");
                assert!(
                    diff.contains("-port = 8080") && diff.contains("+port = 9090"),
                    "{diff}"
                );
                let accepted = rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id.clone(),
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                });
                assert!(accepted);
                approval_prompt = Some(prompt);
            }
            AgentEvent::ToolDone { tool_run, .. } => {
                assert_eq!(tool_run.status, "ok");
                assert!(tool_run.backup_path.is_some());
                tool_run_id = Some(tool_run.id);
            }
            AgentEvent::TurnDone { session_id, .. } => {
                assert_eq!(session_id, escalated_sid);
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    assert!(
        escalated_sid.is_some(),
        "L1 tool must trigger EscalatedToWindow"
    );
    assert!(
        approval_prompt.is_some(),
        "L1 tool must trigger ApprovalRequired"
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "port = 9090\nmode = \"dev\"\n"
    );

    // One-click backup restore via RPC must recover original file byte-for-byte.
    let restored = rt
        .handle_rpc_json(
            &json!({"op": "restore_backup", "tool_run_id": tool_run_id.unwrap()}).to_string(),
        )
        .unwrap();
    assert_eq!(restored["restored"], json!(true));
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
}

#[test]
fn run_shell_supports_streaming_deny_terminal_handoff_and_cancel_cleanup() {
    assert!(needs_terminal_handoff("sudo brew install ripgrep"));
    assert!(needs_terminal_handoff("gh auth login"));
    assert!(!needs_terminal_handoff("echo hello"));

    let tmp = TempDir::new("shell-flow");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();

    // 1. Run a real echo command after AllowOnce and verify streaming output.
    let cmd = if cfg!(windows) {
        "Write-Output 'lumen-shell-ok'"
    } else {
        "echo lumen-shell-ok"
    };
    let step1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"sh1","type":"function","function":{"name":"run_shell","arguments":json!({"command":cmd}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let step2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Command succeeded."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", step1),
        ("text/event-stream", step2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Run echo".to_owned(),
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
                locale: None,
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut streamed = String::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                assert!(!prompt.requires_terminal_handoff);
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::ToolOutputDelta { chunk, .. } => streamed.push_str(&chunk),
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("shell error: {message}"),
            _ => {}
        }
    }
    assert!(
        streamed.contains("lumen-shell-ok"),
        "expected streamed output, got: {streamed:?}"
    );

    // 2. Test cancellation on a long-running shell command terminates promptly (< 3s).
    let slow_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 25"
    } else {
        "sleep 25"
    };
    let slow_step = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"sh2","type":"function","function":{"name":"run_shell","arguments":json!({"command":slow_cmd}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let server2 = MockLlmServer::start(vec![("text/event-stream", slow_step)]);
    let (tx2, rx2) = mpsc::channel();
    let cancel_start = Instant::now();
    let run_id2 = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Sleep long".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server2.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
                web_search: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();

    let mut cancelled_done = false;
    let mut cancel_requested_at: Option<Instant> = None;
    let cancel_deadline = cancel_start + Duration::from_secs(25);
    while Instant::now() < cancel_deadline {
        let remaining = cancel_deadline.saturating_duration_since(Instant::now());
        match rx2.recv_timeout(remaining).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id2.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::ToolStart { .. } => {
                thread::sleep(Duration::from_millis(120));
                cancel_requested_at = Some(Instant::now());
                assert!(rt.cancel_run(&run_id2));
            }
            AgentEvent::TurnDone { cancelled, .. } => {
                cancelled_done = cancelled;
                break;
            }
            _ => {}
        }
    }
    assert!(cancelled_done, "run should finish with cancelled=true");
    let cancel_elapsed = cancel_requested_at
        .expect("ToolStart should trigger cancellation")
        .elapsed();
    assert!(
        cancel_elapsed < Duration::from_secs(10),
        "cancellation took too long after cancel_run: {cancel_elapsed:?}"
    );
}

#[test]
fn anthropic_protocol_personal_memory_workflow_and_security_blocks() {
    let tmp = TempDir::new("anthropic-personal");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();

    // Verify credential & private DB path blocking.
    assert!(is_blocked_agent_path(&ws.join(".env")));
    assert!(is_blocked_agent_path(&ws.join(".env.local")));
    assert!(is_blocked_agent_path(&tmp.0.join("agent/agent.db")));
    assert!(is_blocked_agent_path(&tmp.0.join("provider-keys.json")));
    assert!(is_blocked_agent_path(&PathBuf::from(
        "/Users/test/.ssh/id_rsa"
    )));

    // Anthropic SSE turn: call update_memory + save_workflow, then finalize.
    let mem_input =
        json!({"mode": "append", "content": "- Prefer uv for Python projects"}).to_string();
    let wf_input = json!({
        "kind": "lumen_script",
        "name": "hello-check",
        "title": "Hello Check",
        "description": "Prints hello",
        "content": "echo hello-from-script",
        "extension": if cfg!(windows) { "ps1" } else { "sh" }
    })
    .to_string();

    let anth_step1 = format!(
        "event: message_start\ndata: {}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: message_delta\ndata: {}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"message_start","message":{"usage":{"input_tokens":120}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"update_memory","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":mem_input}}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_2","name":"save_workflow","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":wf_input}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":45}}),
    );
    let anth_step2 = format!(
        "event: content_block_delta\ndata: {}\n\n\
         event: message_delta\ndata: {}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Saved memory and script."}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":10}}),
    );
    let anth_step3 = format!(
        "event: content_block_delta\ndata: {}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Memory remembered."}}),
    );

    let server = MockLlmServer::start(vec![
        ("text/event-stream", anth_step1),
        ("text/event-stream", anth_step2),
        ("text/event-stream", anth_step3),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Remember uv preference and export script".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "claude-test".to_owned(),
                    api_key: Some("sk-test".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut saw_mem_updated = false;
    let mut saved_script_path = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::MemoryUpdated { bytes, .. } => {
                assert!(bytes > 0);
                saw_mem_updated = true;
            }
            AgentEvent::WorkflowSaved { path, .. } => {
                saved_script_path = Some(PathBuf::from(path));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("anthropic error: {message}"),
            _ => {}
        }
    }
    assert!(saw_mem_updated);
    let script_path = saved_script_path.expect("workflow script path missing");
    let script_body = fs::read_to_string(&script_path).unwrap();
    assert!(script_body.contains("@lumen.title Hello Check"));
    assert!(script_body.contains("echo hello-from-script"));

    // Next fresh session MUST automatically include updated MEMORY.md in its system prompt.
    let (tx2, rx2) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Check memory".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "claude-test".to_owned(),
                    api_key: Some("sk-test".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
                web_search: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();
    loop {
        if matches!(
            rx2.recv_timeout(Duration::from_secs(2)).unwrap(),
            AgentEvent::TurnDone { .. }
        ) {
            break;
        }
    }

    let reqs = server.seen_requests.lock().unwrap();
    let last_sys_val = &reqs.last().unwrap()["system"];
    let last_sys = last_sys_val
        .as_str()
        .or_else(|| {
            last_sys_val
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|b| b.get("text"))
                .and_then(Value::as_str)
        })
        .expect("system prompt missing");
    assert!(
        last_sys.contains("Prefer uv for Python projects"),
        "MEMORY.md was not injected into subsequent session system prompt: {last_sys}"
    );
}

#[test]
fn compaction_preserves_utf8_and_drops_orphan_tools() {
    let sample = "中文测试内容🚀".repeat(500);
    let truncated = truncate_tool_output(&sample, 512);
    assert!(truncated.len() <= 560);
    assert!(truncated.contains("[truncated"));

    let mut msgs = Vec::new();
    for i in 0..14 {
        msgs.push(StoredMessage {
            id: i,
            session_id: "s".to_owned(),
            seq: i,
            role: if i % 3 == 0 {
                "user"
            } else if i % 3 == 1 {
                "assistant"
            } else {
                "tool"
            }
            .to_owned(),
            content: "x".repeat(600),
            tool_calls_json: None,
            tool_call_id: (i % 3 == 2).then(|| format!("c_{i}")),
            context_json: None,
            usage_json: None,
            created_at: i,
        });
    }
    let compacted = build_model_history(&msgs, 2500);
    assert!(!compacted.is_empty());
    assert_ne!(
        compacted.first().unwrap().role,
        "tool",
        "compacted history must never begin with an orphan tool message"
    );
}

#[test]
fn escalated_quick_run_gets_full_step_budget_and_max_steps_synthesizes_persisted_answer() {
    let tmp = TempDir::new("step-budget-synthesis");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("notes.txt"), "hello lumen").unwrap();

    // Part 1: LauncherQuick given a small cap (2) escalates on L1 write_file at step 1,
    // then performs 3 more tool rounds (total 4 tool steps > 2!) and MUST still reach step 5 answer!
    let target = ws.join("out.txt");
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"write_file","arguments":json!({"path":target.to_string_lossy(),"content":"v1"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c2","type":"function","function":{"name":"list_dir","arguments":json!({"path":"."}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s3 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c3","type":"function","function":{"name":"read_file","arguments":json!({"path":"out.txt"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s4 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Escalated run finished after 4 steps cleanly."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", s1),
        ("text/event-stream", s2),
        ("text/event-stream", s3),
        ("text/event-stream", s4),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Write and inspect out.txt".to_owned(),
                mode: AgentRunMode::LauncherQuick,
                approval_policy: ApprovalPolicy::AutoSafe,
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
                max_steps: Some(2),
                locale: Some("zh-Hans".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut escalated_sid = None;
    let mut approvals = 0usize;
    let mut final_ans = String::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AgentEvent::EscalatedToWindow { session_id, .. } => escalated_sid = Some(session_id),
            AgentEvent::ApprovalRequired { prompt } => {
                approvals += 1;
                assert_eq!(prompt.tool_name, "write_file");
                assert!(
                    prompt.diff_preview.is_some(),
                    "write_file approval must include diff preview"
                );
                assert!(
                    !target.exists(),
                    "LauncherQuick write_file MUST NOT write to disk before explicit human approval"
                );
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: prompt.run_id,
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { answer, .. } => {
                final_ans = answer;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    let sid = escalated_sid.expect("L1 write_file must escalate to window");
    assert_eq!(
        approvals, 1,
        "LauncherQuick + AutoSafe MUST block on ApprovalRequired before executing write_file"
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "v1",
        "approved write_file must write content cleanly"
    );
    assert!(
        final_ans.contains("Escalated run finished after 4 steps cleanly."),
        "escalated quick run got truncated at cap=2: {final_ans:?}"
    );
    let detail = rt.store().get_session(&sid).unwrap().unwrap();
    assert!(
        detail
            .messages
            .iter()
            .any(|m| m.role == "assistant" && m.content.contains("Escalated run finished")),
        "final answer must be persisted in agent.db"
    );

    // Part 2: When WorkspaceAgent hits max_steps (2), it MUST run a final tool-free synthesis turn
    // and persist that final answer into agent.db (never leaving a blank conversation!).
    let t1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"k1","type":"function","function":{"name":"list_dir","arguments":json!({"path":"."}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let t2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"k2","type":"function","function":{"name":"read_file","arguments":json!({"path":"notes.txt"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let t_synth = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Final synthesized summary from gathered tools."},"finish_reason":"stop"}]}),
    ]);
    let server2 = MockLlmServer::start(vec![
        ("text/event-stream", t1),
        ("text/event-stream", t2),
        ("text/event-stream", t_synth),
    ]);
    let (tx2, rx2) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Summarize project".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server2.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: Some(2),
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();

    let mut sid2 = None;
    let mut ans2 = String::new();
    let deadline2 = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline2 {
        let remaining = deadline2.saturating_duration_since(Instant::now());
        match rx2.recv_timeout(remaining).unwrap() {
            AgentEvent::TurnDone {
                session_id, answer, ..
            } => {
                sid2 = session_id;
                ans2 = answer;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    assert!(ans2.contains("Final synthesized summary from gathered tools."));
    let reqs = server2.seen_requests.lock().unwrap();
    assert_eq!(reqs.len(), 3, "expected 2 tool rounds + 1 synthesis turn");
    assert!(
        reqs[2].get("tools").is_none(),
        "final synthesis turn must omit tools so model cannot loop again"
    );
    let detail2 = rt
        .store()
        .get_session(sid2.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert!(
        detail2
            .messages
            .iter()
            .any(|m| m.role == "assistant" && m.content.contains("Final synthesized summary")),
        "synthesized reply at step limit MUST be persisted to agent.db"
    );
}

#[test]
fn approval_policies_readonly_shell_auto_safe_auto_all_and_allow_session() {
    // 1. Read-only shell classifier accuracy.
    #[cfg(not(windows))]
    {
        assert!(is_readonly_shell_command(
            "cd /Users/alice/Lumen && git log --oneline -20"
        ));
        assert!(is_readonly_shell_command(
            "git -C /Users/alice/Lumen log --oneline -20 2>/dev/null || git status"
        ));
        assert!(is_readonly_shell_command(
            "ls -la && rg TODO src | head -n 20"
        ));
    }
    #[cfg(windows)]
    {
        // Windows forbids downgrading PowerShell/shell-channel commands to L0, while direct binaries stay L0.
        assert!(!is_readonly_shell_command(
            "cd /Users/alice/Lumen && git log --oneline -20"
        ));
        assert!(!is_readonly_shell_command(
            "ls -la && rg TODO src | head -n 20"
        ));
        assert!(is_readonly_shell_command("git status -s"));
    }
    assert!(!is_readonly_shell_command("echo hi > /tmp/out.txt"));
    assert!(!is_readonly_shell_command("rm -rf /tmp/foo"));
    assert!(!is_readonly_shell_command("sudo ls -la"));
    assert!(!is_readonly_shell_command("sed -i '' 's/a/b/' foo.txt"));
    assert!(!is_readonly_shell_command("cat ~/.ssh/id_rsa"));
    assert!(!is_readonly_shell_command("git reset --hard HEAD~1"));
    assert!(!is_readonly_shell_command("brew install ripgrep"));

    let tmp = TempDir::new("approval-policies");
    let ws = tmp.0.join("ws");
    fs::create_dir(&ws).unwrap();
    let rt = open_runtime(&tmp, None);

    // 2. AutoAll runs non-elevated mutating shell without prompting,
    //    but STILL triggers ApprovalRequired + Terminal Handoff for `sudo`.
    let mut_cmd = if cfg!(windows) {
        "Set-Content -Path flag.txt -Value ok"
    } else {
        "printf ok > flag.txt"
    };
    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"m1","type":"function","function":{"name":"run_shell","arguments":json!({"command":mut_cmd}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"m2","type":"function","function":{"name":"run_shell","arguments":json!({"command":"sudo echo hi"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s3 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Done with policies."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", s1),
        ("text/event-stream", s2),
        ("text/event-stream", s3),
    ]);
    let (tx, rx) = mpsc::channel();
    let run_id = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Write flag and test sudo guard".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoAll,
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

    let mut approval_cmds = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                approval_cmds.push((
                    prompt.command_preview.clone(),
                    prompt.requires_terminal_handoff,
                ));
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::Deny,
                    note: Some("blocked sudo in test".to_owned()),
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    assert!(
        ws.join("flag.txt").exists(),
        "AutoAll must execute non-elevated shell without blocking"
    );
    assert_eq!(
        approval_cmds.len(),
        1,
        "only sudo must prompt under AutoAll"
    );
    assert!(
        approval_cmds[0].1,
        "sudo prompt must require terminal handoff"
    );

    // 3. AllowSession upgrades an Ask run so the 2nd mutating shell executes without a 2nd prompt.
    let mut_cmd2 = if cfg!(windows) {
        "Set-Content -Path s1.txt -Value a"
    } else {
        "printf a > s1.txt"
    };
    let mut_cmd3 = if cfg!(windows) {
        "Set-Content -Path s2.txt -Value b"
    } else {
        "printf b > s2.txt"
    };
    let a1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a1","type":"function","function":{"name":"run_shell","arguments":json!({"command":mut_cmd2}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let a2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a2","type":"function","function":{"name":"run_shell","arguments":json!({"command":mut_cmd3}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let a3 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Both completed."},"finish_reason":"stop"}]}),
    ]);
    let server2 = MockLlmServer::start(vec![
        ("text/event-stream", a1),
        ("text/event-stream", a2),
        ("text/event-stream", a3),
    ]);
    let (tx2, rx2) = mpsc::channel();
    let run_id2 = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Two mutating commands".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::Ask,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server2.base_url.clone(),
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

    let mut prompt_count = 0usize;
    let deadline2 = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline2 {
        let remaining = deadline2.saturating_duration_since(Instant::now());
        match rx2.recv_timeout(remaining).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                prompt_count += 1;
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: run_id2.clone(),
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowSession,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    assert_eq!(
        prompt_count, 1,
        "AllowSession must prevent prompting on subsequent non-elevated tools"
    );
    assert!(ws.join("s1.txt").exists() && ws.join("s2.txt").exists());
}

#[test]
fn thinking_level_and_think_tag_splitter_keep_final_answer_clean() {
    let tmp = TempDir::new("thinking-clean");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    fs::write(ws.join("readme.md"), "Lumen Agent").unwrap();

    // Step 1: intermediate tool call with inline scratchpad prose (must NOT leak into final answer).
    let step1 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Let me inspect the directory first."}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"list_dir","arguments":"{\"path\":\".\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    // Step 2: final answer splits `<think>...</think>` across SSE chunk boundaries AND emits clean Markdown.
    let step2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"<thi"}}]}),
        json!({"choices":[{"delta":{"content":"nk>Internal plan here</thi"}}]}),
        json!({"choices":[{"delta":{"content":"nk>\n\n## Summary\n\nFound `readme.md`."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", step1),
        ("text/event-stream", step2),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Check project".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Off,
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "qwen-test".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                    allow_lan_http: false,
                },
                context: ContextAttachment::default(),
                max_steps: Some(6),
                locale: Some("en".to_owned()),
                web_search: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut thinking_seen = String::new();
    let mut final_ans = String::new();
    let mut sid = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AgentEvent::ThinkingDelta { delta, .. } => thinking_seen.push_str(&delta),
            AgentEvent::TurnDone {
                session_id, answer, ..
            } => {
                sid = session_id;
                final_ans = answer;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    // 1. ThinkingLevel::Off sent reasoning_effort=none and loopback chat_template_kwargs.
    let reqs = server.seen_requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["reasoning_effort"], json!("none"));
    assert_eq!(
        reqs[0]["chat_template_kwargs"]["enable_thinking"],
        json!(false)
    );

    // 2. Final answer excludes BOTH intermediate tool prose AND `<think>` content.
    assert!(
        final_ans.contains("## Summary") && final_ans.contains("readme.md"),
        "clean answer missing: {final_ans:?}"
    );
    assert!(
        !final_ans.contains("Let me inspect") && !final_ans.contains("Internal plan here"),
        "thinking leaked into final answer: {final_ans:?}"
    );
    assert!(
        thinking_seen.contains("Internal plan here"),
        "expected ThinkingDelta from <think> tag, got: {thinking_seen:?}"
    );

    // 3. Persisted messages isolate intermediate thinking in context_json and keep final preview clean.
    let detail = rt
        .store()
        .get_session(sid.as_deref().unwrap())
        .unwrap()
        .unwrap();
    let tool_msg = detail
        .messages
        .iter()
        .find(|m| m.role == "assistant" && m.tool_calls_json.is_some())
        .expect("intermediate tool assistant message missing");
    assert!(
        tool_msg.content.is_empty(),
        "intermediate tool message content should stay empty, got: {:?}",
        tool_msg.content
    );
    assert!(
        tool_msg
            .context_json
            .as_deref()
            .unwrap_or("")
            .contains("Let me inspect"),
        "intermediate prose should be stored in context_json.thinking"
    );
    let final_msg = detail
        .messages
        .iter()
        .find(|m| m.role == "assistant" && m.tool_calls_json.is_none())
        .expect("final assistant message missing");
    assert!(!final_msg.content.contains("Internal plan here"));
    assert!(
        final_msg
            .context_json
            .as_deref()
            .unwrap_or("")
            .contains("Internal plan here")
    );

    let sessions = rt.store().list_sessions(10, false).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(
        sessions[0]
            .preview
            .as_deref()
            .unwrap_or("")
            .contains("Summary"),
        "sidebar preview should show final answer, not thinking: {:?}",
        sessions[0].preview
    );
}

#[test]
fn launcher_quick_auto_safe_denies_write_and_edit_without_touching_filesystem() {
    let tmp = TempDir::new("quick-deny-fs");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    let existing = ws.join("existing.txt");
    let original_bytes = b"immutable original content\nline two\n";
    fs::write(&existing, original_bytes).unwrap();
    let new_file = ws.join("never_created.txt");

    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"write_file","arguments":json!({"path":new_file.to_string_lossy(),"content":"unapproved"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c2","type":"function","function":{"name":"edit_file","arguments":json!({"path":existing.to_string_lossy(),"old_text":"line two","new_text":"mutated"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s3 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Both edits were denied by the user."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![
        ("text/event-stream", s1),
        ("text/event-stream", s2),
        ("text/event-stream", s3),
    ]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Create and modify files".to_owned(),
                mode: AgentRunMode::LauncherQuick,
                approval_policy: ApprovalPolicy::AutoSafe,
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

    let mut escalated = false;
    let mut prompted_tools = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem).unwrap() {
            AgentEvent::EscalatedToWindow { .. } => escalated = true,
            AgentEvent::ApprovalRequired { prompt } => {
                assert!(
                    escalated,
                    "EscalatedToWindow must precede ApprovalRequired on LauncherQuick"
                );
                assert!(!new_file.exists());
                assert_eq!(fs::read(&existing).unwrap(), original_bytes);
                prompted_tools.push(prompt.tool_name.clone());
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: prompt.run_id,
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::Deny,
                    note: Some("denied in quick-answer test".to_owned()),
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    assert!(escalated);
    assert_eq!(prompted_tools, vec!["write_file", "edit_file"]);
    assert!(
        !new_file.exists(),
        "denied write_file must never create target file"
    );
    assert_eq!(
        fs::read(&existing).unwrap(),
        original_bytes,
        "denied edit_file must leave original file bytes completely untouched"
    );
}

#[test]
fn launcher_quick_auto_all_still_requires_approval_before_write() {
    let tmp = TempDir::new("quick-auto-all");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    let target = ws.join("guarded.txt");

    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"write_file","arguments":json!({"path":target.to_string_lossy(),"content":"approved payload"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Wrote guarded.txt after confirmation."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![("text/event-stream", s1), ("text/event-stream", s2)]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Write guarded.txt".to_owned(),
                mode: AgentRunMode::LauncherQuick,
                approval_policy: ApprovalPolicy::AutoAll,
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

    let mut escalated = false;
    let mut approvals = 0usize;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem).unwrap() {
            AgentEvent::EscalatedToWindow { .. } => escalated = true,
            AgentEvent::ApprovalRequired { prompt } => {
                approvals += 1;
                assert_eq!(prompt.tool_name, "write_file");
                assert!(
                    !target.exists(),
                    "LauncherQuick + AutoAll must still block before creating file"
                );
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: prompt.run_id,
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    assert!(escalated);
    assert_eq!(approvals, 1);
    assert_eq!(fs::read_to_string(&target).unwrap(), "approved payload");
}

#[test]
fn workspace_agent_auto_safe_still_auto_approves_l1_write_with_backup() {
    let tmp = TempDir::new("ws-auto-safe-backup");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    let doc = ws.join("doc.txt");
    fs::write(&doc, "before auto edit").unwrap();

    let s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"write_file","arguments":json!({"path":doc.to_string_lossy(),"content":"after auto edit"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let s2 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Updated doc.txt with backup."},"finish_reason":"stop"}]}),
    ]);
    let server = MockLlmServer::start(vec![("text/event-stream", s1), ("text/event-stream", s2)]);
    let rt = open_runtime(&tmp, None);
    let (tx, rx) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Update doc.txt".to_owned(),
                mode: AgentRunMode::WorkspaceAgent,
                approval_policy: ApprovalPolicy::AutoSafe,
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

    let mut sid = None;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                panic!(
                    "WorkspaceAgent + AutoSafe must auto-approve L1 write_file, got prompt for {}",
                    prompt.tool_name
                );
            }
            AgentEvent::TurnDone { session_id, .. } => {
                sid = session_id;
                break;
            }
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }

    assert_eq!(fs::read_to_string(&doc).unwrap(), "after auto edit");
    let detail = rt
        .store()
        .get_session(sid.as_deref().unwrap())
        .unwrap()
        .unwrap();
    let write_run = detail
        .tool_runs
        .iter()
        .find(|tr| tr.tool_name == "write_file")
        .expect("write_file tool run must be recorded");
    assert_eq!(write_run.approval_state, "auto");
    assert_eq!(write_run.status, "ok");
    let backup = write_run
        .backup_path
        .as_deref()
        .expect("auto-approved overwrite must save backup");
    assert_eq!(fs::read_to_string(backup).unwrap(), "before auto edit");
}

#[test]
fn launcher_quick_allow_once_reprompts_and_allow_session_scopes_l1_without_disabling_l2() {
    let tmp = TempDir::new("quick-allow-scoping");
    let ws = tmp.0.join("proj");
    fs::create_dir(&ws).unwrap();
    let rt = open_runtime(&tmp, None);

    // Part 1: AllowOnce approves the first L1 write and prompts again on the second L1 write.
    let f1 = ws.join("one.txt");
    let f2 = ws.join("two.txt");
    let p1_s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"w1","type":"function","function":{"name":"write_file","arguments":json!({"path":f1.to_string_lossy(),"content":"first"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let p1_s2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"w2","type":"function","function":{"name":"write_file","arguments":json!({"path":f2.to_string_lossy(),"content":"second"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let p1_s3 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"Wrote both files individually."},"finish_reason":"stop"}]}),
    ]);
    let server1 = MockLlmServer::start(vec![
        ("text/event-stream", p1_s1),
        ("text/event-stream", p1_s2),
        ("text/event-stream", p1_s3),
    ]);
    let (tx1, rx1) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Write one.txt and two.txt".to_owned(),
                mode: AgentRunMode::LauncherQuick,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server1.base_url.clone(),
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
                let _ = tx1.send(ev);
            },
        )
        .unwrap();

    let mut p1_prompts = Vec::new();
    let deadline1 = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline1 {
        let rem = deadline1.saturating_duration_since(Instant::now());
        match rx1.recv_timeout(rem).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                p1_prompts.push(prompt.tool_name.clone());
                if p1_prompts.len() == 1 {
                    assert!(!f1.exists());
                } else if p1_prompts.len() == 2 {
                    assert!(f1.exists());
                    assert!(!f2.exists());
                }
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: prompt.run_id,
                    approval_id: prompt.approval_id,
                    decision: ApprovalDecisionKind::AllowOnce,
                    note: None,
                }));
            }
            AgentEvent::TurnDone { .. } => break,
            AgentEvent::Error { message, .. } => panic!("unexpected error: {message}"),
            _ => {}
        }
    }
    assert_eq!(p1_prompts, vec!["write_file", "write_file"]);
    assert_eq!(fs::read_to_string(&f1).unwrap(), "first");
    assert_eq!(fs::read_to_string(&f2).unwrap(), "second");

    // Part 2: AllowSession on the first L1 write approves subsequent L1 writes automatically,
    // while STILL prompting on an L2 mutating run_shell command!
    let f3 = ws.join("three.txt");
    let f4 = ws.join("four.txt");
    let shell_flag = ws.join("shell_should_not_run.txt");
    let mut_cmd = if cfg!(windows) {
        "Set-Content -Path shell_should_not_run.txt -Value ran"
    } else {
        "printf ran > shell_should_not_run.txt"
    };
    let p2_s1 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"s1","type":"function","function":{"name":"write_file","arguments":json!({"path":f3.to_string_lossy(),"content":"third"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let p2_s2 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"s2","type":"function","function":{"name":"write_file","arguments":json!({"path":f4.to_string_lossy(),"content":"fourth"}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let p2_s3 = openai_sse(&[
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"s3","type":"function","function":{"name":"run_shell","arguments":json!({"command":mut_cmd}).to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ]);
    let p2_s4 = openai_sse(&[
        json!({"choices":[{"delta":{"content":"L1 edits succeeded and L2 shell prompted."},"finish_reason":"stop"}]}),
    ]);
    let server2 = MockLlmServer::start(vec![
        ("text/event-stream", p2_s1),
        ("text/event-stream", p2_s2),
        ("text/event-stream", p2_s3),
        ("text/event-stream", p2_s4),
    ]);
    let (tx2, rx2) = mpsc::channel();
    let _ = rt
        .start_run(
            RunRequest {
                session_id: None,
                prompt: "Write three.txt, four.txt, then run shell".to_owned(),
                mode: AgentRunMode::LauncherQuick,
                approval_policy: ApprovalPolicy::AutoSafe,
                thinking_level: ThinkingLevel::Auto,
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server2.base_url.clone(),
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

    let mut p2_prompts = Vec::new();
    let deadline2 = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline2 {
        let rem = deadline2.saturating_duration_since(Instant::now());
        match rx2.recv_timeout(rem).unwrap() {
            AgentEvent::ApprovalRequired { prompt } => {
                p2_prompts.push(prompt.tool_name.clone());
                let decision = if prompt.tool_name == "write_file" {
                    ApprovalDecisionKind::AllowSession
                } else {
                    ApprovalDecisionKind::Deny
                };
                assert!(rt.submit_approval(&ApprovalSubmission {
                    run_id: prompt.run_id,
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
        p2_prompts,
        vec!["write_file", "run_shell"],
        "AllowSession on L1 must skip the 2nd write_file prompt while still prompting on L2 run_shell"
    );
    assert_eq!(fs::read_to_string(&f3).unwrap(), "third");
    assert_eq!(fs::read_to_string(&f4).unwrap(), "fourth");
    assert!(
        !shell_flag.exists(),
        "denied L2 run_shell must not have executed"
    );
}
