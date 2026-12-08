use lumen::{
    Scope,
    agent::{
        AgentRuntime, AgentRuntimeConfig,
        compaction::{build_model_history, truncate_tool_output},
        policy::{is_blocked_agent_path, needs_terminal_handoff},
        types::{
            AgentEvent, AgentProviderConfig, AgentRunMode, ApprovalDecisionKind,
            ApprovalSubmission, ContextAttachment, ProviderApiFormat, RunRequest, StoredMessage,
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
        workspace_dir: Some(docs),
        provider: AgentProviderConfig {
            id: "local".to_owned(),
            name: "Local".to_owned(),
            base_url: server.base_url.clone(),
            model: "test-model".to_owned(),
            api_key: None,
            api_format: ProviderApiFormat::OpenAiChat,
        },
        context: ContextAttachment::default(),
        max_steps: Some(6),
        locale: Some("en".to_owned()),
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
        workspace_dir: Some(ws),
        provider: AgentProviderConfig {
            id: "local".to_owned(),
            name: "Local".to_owned(),
            base_url: server.base_url.clone(),
            model: "test-model".to_owned(),
            api_key: None,
            api_format: ProviderApiFormat::OpenAiChat,
        },
        context: ContextAttachment::default(),
        max_steps: None,
        locale: Some("en".to_owned()),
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
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
            },
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

    let mut streamed = String::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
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
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "local".to_owned(),
                    name: "Local".to_owned(),
                    base_url: server2.base_url.clone(),
                    model: "m".to_owned(),
                    api_key: None,
                    api_format: ProviderApiFormat::OpenAiChat,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
            },
            move |ev| {
                let _ = tx2.send(ev);
            },
        )
        .unwrap();

    let mut cancelled_done = false;
    while Instant::now() < cancel_start + Duration::from_secs(8) {
        match rx2.recv_timeout(Duration::from_secs(3)).unwrap() {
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
    assert!(
        cancel_start.elapsed() < Duration::from_secs(5),
        "cancellation took too long: {:?}",
        cancel_start.elapsed()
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
                workspace_dir: Some(ws.clone()),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "claude-test".to_owned(),
                    api_key: Some("sk-test".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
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
                workspace_dir: Some(ws),
                provider: AgentProviderConfig {
                    id: "anth".to_owned(),
                    name: "Anthropic".to_owned(),
                    base_url: server.base_url.clone(),
                    model: "claude-test".to_owned(),
                    api_key: Some("sk-test".to_owned()),
                    api_format: ProviderApiFormat::AnthropicMessages,
                },
                context: ContextAttachment::default(),
                max_steps: None,
                locale: None,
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
    let last_sys = reqs.last().unwrap()["system"].as_str().unwrap();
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
