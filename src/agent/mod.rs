//! Embedded Rust Pi-style Personal Agent core (`lumen::agent`).
//!
//! Shared identically across macOS (via C FFI `LumenAgentHandle`) and Windows
//! (direct Rust calls inside `lumen-win`), with zero async runtime bloat and
//! strict Lumen security boundaries (cloud dataless guard, credential block,
//! Condvar-enforced human approvals, process-group / Win32 Job Object containment).

pub mod compaction;
pub mod loop_engine;
pub mod memory;
pub mod policy;
pub mod provider;
pub mod shell;
pub mod store;
pub mod tools;
pub mod types;

use anyhow::{Context, Result, bail};
use memory::AgentHome;
use policy::ApprovalBroker;
use provider::{HttpTransport, HybridHttpTransport};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use store::{AgentStore, new_id};
use types::{AgentEvent, ApprovalSubmission, RunRequest, TransientTurnSnapshot};

pub fn default_agent_home() -> PathBuf {
    let base = crate::standard_database()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    base.join("agent")
}

pub fn default_agent_db() -> PathBuf {
    default_agent_home().join("agent.db")
}

pub struct AgentRuntimeConfig {
    pub agent_db_path: PathBuf,
    pub index_db_path: Option<PathBuf>,
    pub agent_home_dir: PathBuf,
    pub scripts_dir: Option<PathBuf>,
    pub remote_transport: Option<Arc<dyn HttpTransport>>,
}

struct ActiveRun {
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// RAII mutex guard preventing concurrent runs from executing on the same `session_id`.
pub(crate) struct SessionRunGuard {
    active_sessions: Arc<Mutex<HashMap<String, String>>>,
    run_id: String,
    session_id: Option<String>,
}

impl SessionRunGuard {
    fn new(
        active_sessions: Arc<Mutex<HashMap<String, String>>>,
        run_id: String,
        initial_session_id: Option<String>,
    ) -> Result<Self> {
        if let Some(ref sid) = initial_session_id {
            let mut guard = active_sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing_run) = guard.get(sid) {
                bail!("session '{sid}' already has an active run ({existing_run})");
            }
            guard.insert(sid.clone(), run_id.clone());
        }
        Ok(Self {
            active_sessions,
            run_id,
            session_id: initial_session_id,
        })
    }

    pub(crate) fn claim_session(&mut self, sid: &str) -> Result<()> {
        if self.session_id.as_deref() == Some(sid) {
            return Ok(());
        }
        let mut guard = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing_run) = guard.get(sid)
            && existing_run != &self.run_id
        {
            bail!("session '{sid}' already has an active run ({existing_run})");
        }
        if let Some(prev) = self.session_id.take()
            && guard.get(&prev).is_some_and(|r| r == &self.run_id)
        {
            guard.remove(&prev);
        }
        guard.insert(sid.to_owned(), self.run_id.clone());
        self.session_id = Some(sid.to_owned());
        Ok(())
    }

    pub(crate) fn release(&mut self) {
        if let Some(sid) = self.session_id.take() {
            let mut guard = self
                .active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.get(&sid).is_some_and(|r| r == &self.run_id) {
                guard.remove(&sid);
            }
        }
    }
}

impl Drop for SessionRunGuard {
    fn drop(&mut self) {
        self.release();
    }
}

pub struct AgentRuntime {
    deps: Arc<loop_engine::LoopDeps>,
    runs: Arc<Mutex<HashMap<String, ActiveRun>>>,
    active_sessions: Arc<Mutex<HashMap<String, String>>>,
}

impl AgentRuntime {
    pub fn open(config: AgentRuntimeConfig) -> Result<Self> {
        let store = Arc::new(AgentStore::open(&config.agent_db_path)?);
        let home = Arc::new(AgentHome::open(&config.agent_home_dir)?);
        let transport: Arc<dyn HttpTransport> =
            Arc::new(HybridHttpTransport::new(config.remote_transport));
        let approvals = Arc::new(ApprovalBroker::new());
        let mcp_pool = Arc::new(tools::mcp::StdioMcpPool::new());
        let deps = Arc::new(loop_engine::LoopDeps {
            store,
            home,
            index_db: config.index_db_path,
            scripts_dir: config.scripts_dir,
            transport,
            approvals,
            mcp_pool,
        });
        Ok(Self {
            deps,
            runs: Arc::new(Mutex::new(HashMap::new())),
            active_sessions: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Opens an [`AgentRuntime`] pre-wired with [`HybridHttpTransport::new_with_public_https`]
    /// so standalone headless CLI runs support both local/LAN HTTP and public HTTPS APIs.
    pub fn open_headless(
        agent_db_path: PathBuf,
        index_db_path: Option<PathBuf>,
        agent_home_dir: PathBuf,
        scripts_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let store = Arc::new(AgentStore::open(&agent_db_path)?);
        let home = Arc::new(AgentHome::open(&agent_home_dir)?);
        let transport: Arc<dyn HttpTransport> =
            Arc::new(HybridHttpTransport::new_with_public_https()?);
        let approvals = Arc::new(ApprovalBroker::new());
        let mcp_pool = Arc::new(tools::mcp::StdioMcpPool::new());
        let deps = Arc::new(loop_engine::LoopDeps {
            store,
            home,
            index_db: index_db_path,
            scripts_dir,
            transport,
            approvals,
            mcp_pool,
        });
        Ok(Self {
            deps,
            runs: Arc::new(Mutex::new(HashMap::new())),
            active_sessions: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn store(&self) -> &AgentStore {
        &self.deps.store
    }

    pub fn home(&self) -> &AgentHome {
        &self.deps.home
    }

    pub fn mcp_pool(&self) -> &tools::mcp::StdioMcpPool {
        &self.deps.mcp_pool
    }

    /// Starts a background agent turn thread and immediately returns its `run_id`.
    /// Rejects concurrent re-entry on the same `session_id` while another run is active.
    pub fn start_run<F>(&self, req: RunRequest, on_event: F) -> Result<String>
    where
        F: Fn(AgentEvent) + Send + Sync + 'static,
    {
        loop_engine::validate_request_basics(&req)?;
        self.reap_finished_runs();

        let run_id = new_id("run");
        let req_session_id = req
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut session_guard = SessionRunGuard::new(
            self.active_sessions.clone(),
            run_id.clone(),
            req_session_id.clone(),
        )?;
        let session_slot = Arc::new(Mutex::new(req_session_id));

        let cancel = Arc::new(AtomicBool::new(false));
        let deps = self.deps.clone();
        let runs_map = self.runs.clone();
        let rid_worker = run_id.clone();
        let cancel_worker = cancel.clone();
        let emit: Arc<dyn Fn(AgentEvent) + Send + Sync> = Arc::new(on_event);
        let slot_worker = session_slot.clone();

        let handle = thread::Builder::new()
            .name(format!("lumen-agent-{run_id}"))
            .spawn(move || {
                let emit_panic = emit.clone();
                let rid_panic = rid_worker.clone();
                let slot_panic = slot_worker.clone();
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let _keep_guard = &mut session_guard;
                    loop_engine::execute_run_with_guard(
                        &deps,
                        &rid_worker,
                        req,
                        cancel_worker,
                        emit,
                        Some(_keep_guard),
                        &slot_worker,
                    );
                }));
                if res.is_err() {
                    let real_sid = slot_panic.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    emit_panic(AgentEvent::Error {
                        run_id: rid_panic,
                        session_id: real_sid,
                        code: "agent_panic".to_owned(),
                        message: "agent worker thread panicked".to_owned(),
                        retryable: Some(true),
                        suggested_action: Some("retry".to_owned()),
                        retry_after_secs: None,
                        technical_detail: Some("agent worker thread panicked".to_owned()),
                    });
                }
                // Mark thread finished; handle will be joined on next reap or shutdown.
                let _ = runs_map;
            })
            .context("spawn agent worker thread")?;

        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            run_id.clone(),
            ActiveRun {
                cancel,
                handle: Some(handle),
            },
        );
        Ok(run_id)
    }

    pub fn submit_approval(&self, sub: &ApprovalSubmission) -> bool {
        self.deps.approvals.submit(
            &sub.run_id,
            &sub.approval_id,
            sub.decision,
            sub.note.clone(),
        )
    }

    pub fn cancel_run(&self, run_id: &str) -> bool {
        let found = {
            let guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(active) = guard.get(run_id) {
                active.cancel.store(true, Ordering::Release);
                true
            } else {
                false
            }
        };
        if found {
            self.deps.approvals.wake_all();
        }
        found
    }

    pub fn cancel_all_and_wait(&self) {
        let handles: Vec<JoinHandle<()>> = {
            let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::new();
            for active in guard.values_mut() {
                active.cancel.store(true, Ordering::Release);
                if let Some(h) = active.handle.take() {
                    out.push(h);
                }
            }
            guard.clear();
            out
        };
        self.deps.approvals.wake_all();
        for h in handles {
            let _ = h.join();
        }
    }

    fn reap_finished_runs(&self) {
        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let done_keys: Vec<String> = guard
            .iter()
            .filter(|(_, v)| v.handle.as_ref().is_some_and(JoinHandle::is_finished))
            .map(|(k, _)| k.clone())
            .collect();
        for key in done_keys {
            if let Some(mut active) = guard.remove(&key)
                && let Some(h) = active.handle.take()
            {
                let _ = h.join();
            }
        }
    }

    /// Unified synchronous JSON RPC handler shared by macOS C FFI and Windows host.
    pub fn handle_rpc_json(&self, raw_json: &str) -> Result<Value> {
        #[derive(Deserialize)]
        struct Rpc {
            op: String,
            session_id: Option<String>,
            title: Option<String>,
            workspace_dir: Option<String>,
            provider_id: Option<String>,
            model_id: Option<String>,
            pinned: Option<bool>,
            include_archived: Option<bool>,
            query: Option<String>,
            limit: Option<usize>,
            transient: Option<TransientTurnSnapshot>,
            content: Option<String>,
            slug: Option<String>,
            description: Option<String>,
            body: Option<String>,
            tool_run_id: Option<String>,
            backup_path: Option<String>,
            target_path: Option<String>,
        }

        let rpc: Rpc = serde_json::from_str(raw_json).context("invalid agent RPC JSON")?;
        match rpc.op.as_str() {
            "list_sessions" => {
                let rows = self.deps.store.list_sessions(
                    rpc.limit.unwrap_or(50),
                    rpc.include_archived.unwrap_or(false),
                )?;
                Ok(json!({ "sessions": rows }))
            }
            "search_sessions" => {
                let q = rpc.query.as_deref().unwrap_or("");
                let rows = self
                    .deps
                    .store
                    .search_sessions(q, rpc.limit.unwrap_or(30))?;
                Ok(json!({ "sessions": rows }))
            }
            "get_session" => {
                let sid = rpc.session_id.context("get_session requires session_id")?;
                let detail = self.deps.store.get_session(&sid)?;
                Ok(json!({ "detail": detail }))
            }
            "create_session" => {
                let title = rpc.title.as_deref().unwrap_or("New AI Session");
                let session = self.deps.store.create_session(
                    title,
                    rpc.workspace_dir.as_deref(),
                    rpc.provider_id.as_deref(),
                    rpc.model_id.as_deref(),
                )?;
                Ok(json!({ "session": session }))
            }
            "rename_session" => {
                let sid = rpc
                    .session_id
                    .context("rename_session requires session_id")?;
                let title = rpc.title.context("rename_session requires title")?;
                let updated = self.deps.store.rename_session(&sid, &title)?;
                Ok(json!({ "updated": updated }))
            }
            "set_pinned" => {
                let sid = rpc.session_id.context("set_pinned requires session_id")?;
                let pinned = rpc.pinned.unwrap_or(false);
                let updated = self.deps.store.set_pinned(&sid, pinned)?;
                Ok(json!({ "updated": updated }))
            }
            "delete_session" => {
                let sid = rpc
                    .session_id
                    .context("delete_session requires session_id")?;
                let deleted = self.deps.store.delete_session(&sid)?;
                Ok(json!({ "deleted": deleted }))
            }
            "export_markdown" => {
                let sid = rpc
                    .session_id
                    .context("export_markdown requires session_id")?;
                let md = self.deps.store.export_session_markdown(&sid)?;
                Ok(json!({ "markdown": md }))
            }
            "promote_qa" => {
                let snap = rpc
                    .transient
                    .context("promote_qa requires transient snapshot")?;
                let detail = self.deps.store.promote_transient_turn(&snap)?;
                Ok(json!({ "detail": detail }))
            }
            "get_memory" => {
                let doc = self.deps.home.load_memory()?;
                Ok(serde_json::to_value(doc)?)
            }
            "save_memory" => {
                let content = rpc.content.unwrap_or_default();
                let doc = self.deps.home.save_memory(&content)?;
                Ok(serde_json::to_value(doc)?)
            }
            "list_skills" => {
                let skills = self
                    .deps
                    .home
                    .list_skills_in(rpc.workspace_dir.as_deref().map(Path::new))?;
                Ok(json!({ "skills": skills }))
            }
            "save_skill" => {
                let slug = rpc.slug.context("save_skill requires slug")?;
                let title = rpc.title.as_deref().unwrap_or(&slug);
                let desc = rpc.description.as_deref().unwrap_or("");
                let body = rpc
                    .body
                    .or(rpc.content)
                    .context("save_skill requires body")?;
                let saved = self.deps.home.save_skill(&slug, title, desc, &body)?;
                Ok(json!({ "skill": saved }))
            }
            "delete_skill" => {
                let slug = rpc.slug.context("delete_skill requires slug")?;
                let deleted = self.deps.home.delete_skill(&slug)?;
                Ok(json!({ "deleted": deleted }))
            }
            "restore_backup" => {
                let (backup_path, target_path) = if let Some(run_id) = rpc.tool_run_id.as_deref() {
                    let tr = self
                        .deps
                        .store
                        .get_tool_run(run_id)?
                        .context("tool_run_id not found")?;
                    let bak = tr
                        .backup_path
                        .context("tool run has no recorded backup_path")?;
                    let args: Value = serde_json::from_str(&tr.args_json).unwrap_or_default();
                    let target = args
                        .get("path")
                        .and_then(Value::as_str)
                        .context("tool run args missing target path")?
                        .to_owned();
                    let ws_dir = self
                        .deps
                        .store
                        .get_session(&tr.session_id)?
                        .and_then(|detail| detail.session.workspace_dir)
                        .map(PathBuf::from)
                        .or_else(|| rpc.workspace_dir.as_deref().map(PathBuf::from))
                        .or_else(policy::user_home_dir);
                    let resolved_target = policy::resolve_tool_path(&target, ws_dir.as_deref())?;
                    (PathBuf::from(bak), resolved_target)
                } else {
                    let bak = rpc
                        .backup_path
                        .context("restore_backup requires backup_path")?;
                    let target = rpc
                        .target_path
                        .context("restore_backup requires target_path")?;
                    let ws_dir = if let Some(sid) = rpc.session_id.as_deref() {
                        self.deps
                            .store
                            .get_session(sid)?
                            .and_then(|detail| detail.session.workspace_dir)
                            .map(PathBuf::from)
                    } else {
                        None
                    }
                    .or_else(|| rpc.workspace_dir.as_deref().map(PathBuf::from))
                    .or_else(policy::user_home_dir);
                    let resolved_target = policy::resolve_tool_path(&target, ws_dir.as_deref())?;
                    (PathBuf::from(bak), resolved_target)
                };
                policy::validate_write_path(&target_path)?;
                let res = self.deps.home.restore_backup(&backup_path, &target_path)?;
                Ok(serde_json::to_value(res)?)
            }
            other => bail!("unsupported agent RPC operation: {other}"),
        }
    }
}

impl Drop for AgentRuntime {
    fn drop(&mut self) {
        self.cancel_all_and_wait();
        self.deps.mcp_pool.shutdown();
    }
}
