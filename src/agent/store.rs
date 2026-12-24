//! Dedicated private SQLite persistence (`agent.db`) for sessions, messages,
//! tool-run audit logs, and FTS5 conversation search.
//!
//! Strictly isolated from Lumen's file search catalog (`index.sqlite`) so catalog
//! rebuilds never wipe conversations and search hot paths pay zero lock contention.

use crate::agent::types::{
    SessionDetail, SessionSummary, StoredMessage, StoredToolRun, TransientTurnSnapshot,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const AGENT_DB_APPLICATION_ID: i64 = 0x4C4D_4147; // "LMAG"
const AGENT_DB_SCHEMA_VERSION: i64 = 1;
static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub fn new_id(prefix: &str) -> String {
    let ts = now_ms() as u64;
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    format!("{prefix}_{ts:013x}_{pid:x}_{seq:04x}")
}

pub struct AgentStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl AgentStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let raw_path = path.as_ref().to_path_buf();
        let path = if let Some(parent) = raw_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::secure_dir(parent)?;
            if let (Ok(canon_parent), Some(file_name)) =
                (std::fs::canonicalize(parent), raw_path.file_name())
            {
                canon_parent.join(file_name)
            } else {
                raw_path
            }
        } else {
            raw_path
        };
        // Pre-create with 0o600 / no-symlink / no-reparse invariants before SQLite touches WAL files.
        let _ = crate::open_private_file(&path).context("open private agent database file")?;
        let conn = open_persistent_connection(&path)?;
        init_schema(&conn)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn create_session(
        &self,
        title: &str,
        workspace_dir: Option<&str>,
        provider_id: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<SessionSummary> {
        let conn = self.lock_conn();
        let id = new_id("sess");
        let ts = now_ms();
        let clean_title = sanitize_title(title);
        conn.execute(
            "INSERT INTO sessions
             (id, title, workspace_dir, provider_id, model_id, pinned, archived, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6, ?6)",
            params![id, clean_title, workspace_dir, provider_id, model_id, ts],
        )?;
        Ok(SessionSummary {
            id,
            title: clean_title,
            workspace_dir: workspace_dir.map(str::to_owned),
            provider_id: provider_id.map(str::to_owned),
            model_id: model_id.map(str::to_owned),
            pinned: false,
            archived: false,
            message_count: 0,
            created_at: ts,
            updated_at: ts,
            preview: None,
        })
    }

    pub fn update_session_meta(
        &self,
        session_id: &str,
        workspace_dir: Option<&str>,
        provider_id: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let ts = now_ms();
        conn.execute(
            "UPDATE sessions
             SET workspace_dir = COALESCE(?2, workspace_dir),
                 provider_id = COALESCE(?3, provider_id),
                 model_id = COALESCE(?4, model_id),
                 updated_at = ?5
             WHERE id = ?1",
            params![session_id, workspace_dir, provider_id, model_id, ts],
        )?;
        Ok(())
    }

    pub fn rename_session(&self, session_id: &str, title: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let clean = sanitize_title(title);
        let changed = conn.execute(
            "UPDATE sessions SET title = ?2, updated_at = ?3 WHERE id = ?1",
            params![session_id, clean, now_ms()],
        )?;
        Ok(changed > 0)
    }

    pub fn set_pinned(&self, session_id: &str, pinned: bool) -> Result<bool> {
        let conn = self.lock_conn();
        let changed = conn.execute(
            "UPDATE sessions SET pinned = ?2 WHERE id = ?1",
            params![session_id, i32::from(pinned)],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_session(&self, session_id: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let changed = conn.execute("DELETE FROM sessions WHERE id = ?1", [session_id])?;
        Ok(changed > 0)
    }

    pub fn list_sessions(
        &self,
        limit: usize,
        include_archived: bool,
    ) -> Result<Vec<SessionSummary>> {
        let conn = self.lock_conn();
        let cap = limit.clamp(1, 200) as i64;
        let sql = if include_archived {
            "SELECT s.id, s.title, s.workspace_dir, s.provider_id, s.model_id,
                    s.pinned, s.archived, s.created_at, s.updated_at,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant')) AS msg_count,
                    COALESCE(
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role = 'assistant' AND m.tool_calls_json IS NULL AND m.content != '' ORDER BY m.seq DESC LIMIT 1),
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role = 'user' AND m.content != '' ORDER BY m.seq DESC LIMIT 1)
                    ) AS preview
             FROM sessions s
             ORDER BY s.pinned DESC, s.updated_at DESC
             LIMIT ?1"
        } else {
            "SELECT s.id, s.title, s.workspace_dir, s.provider_id, s.model_id,
                    s.pinned, s.archived, s.created_at, s.updated_at,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant')) AS msg_count,
                    COALESCE(
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role = 'assistant' AND m.tool_calls_json IS NULL AND m.content != '' ORDER BY m.seq DESC LIMIT 1),
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role = 'user' AND m.content != '' ORDER BY m.seq DESC LIMIT 1)
                    ) AS preview
             FROM sessions s
             WHERE s.archived = 0
             ORDER BY s.pinned DESC, s.updated_at DESC
             LIMIT ?1"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([cap], map_session_summary)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn search_sessions(&self, query: &str, limit: usize) -> Result<Vec<SessionSummary>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.list_sessions(limit, false);
        }
        let conn = self.lock_conn();
        let cap = limit.clamp(1, 100) as i64;
        let like = format!("%{}%", trimmed.replace('%', "\\%").replace('_', "\\_"));
        let mut results: Vec<SessionSummary> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // 1. FTS5 trigram match on message contents for >= 3 char queries.
        if trimmed.chars().count() >= 3 && !trimmed.contains('\0') {
            let fts_q = crate::fts_phrase(trimmed);
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT s.id, s.title, s.workspace_dir, s.provider_id, s.model_id,
                        s.pinned, s.archived, s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM messages m2 WHERE m2.session_id = s.id AND m2.role IN ('user','assistant')) AS msg_count,
                        m.content AS preview
                 FROM messages_fts
                 JOIN messages m ON m.id = messages_fts.rowid
                 JOIN sessions s ON s.id = m.session_id
                 WHERE messages_fts MATCH ?1 AND s.archived = 0
                 ORDER BY s.pinned DESC, s.updated_at DESC
                 LIMIT ?2",
            ) && let Ok(mapped) = stmt.query_map(params![fts_q, cap], map_session_summary)
            {
                for row in mapped.flatten() {
                    if seen.insert(row.id.clone()) {
                        results.push(row);
                    }
                }
            }
        }

        // 2. Title or short substring fallback (handles 1–2 char CJK/English terms).
        if results.len() < cap as usize {
            let mut stmt = conn.prepare(
                "SELECT s.id, s.title, s.workspace_dir, s.provider_id, s.model_id,
                        s.pinned, s.archived, s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant')) AS msg_count,
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant') AND m.content != '' ORDER BY m.seq DESC LIMIT 1) AS preview
                 FROM sessions s
                 WHERE s.archived = 0
                   AND (
                       s.title LIKE ?1 ESCAPE '\\'
                       OR EXISTS (
                           SELECT 1 FROM messages m
                           WHERE m.session_id = s.id AND m.content LIKE ?1 ESCAPE '\\'
                       )
                   )
                 ORDER BY s.pinned DESC, s.updated_at DESC
                 LIMIT ?2",
            )?;
            for row in stmt.query_map(params![like, cap], map_session_summary)? {
                let row = row?;
                if seen.insert(row.id.clone()) {
                    results.push(row);
                    if results.len() >= cap as usize {
                        break;
                    }
                }
            }
        }

        Ok(results)
    }

    pub fn get_session(&self, session_id: &str) -> Result<Option<SessionDetail>> {
        let conn = self.lock_conn();
        let session = conn
            .query_row(
                "SELECT s.id, s.title, s.workspace_dir, s.provider_id, s.model_id,
                        s.pinned, s.archived, s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant')) AS msg_count,
                        (SELECT m.content FROM messages m WHERE m.session_id = s.id AND m.role IN ('user','assistant') AND m.content != '' ORDER BY m.seq DESC LIMIT 1) AS preview
                 FROM sessions s WHERE s.id = ?1",
                [session_id],
                map_session_summary,
            )
            .optional()?;
        let Some(session) = session else {
            return Ok(None);
        };

        let mut msg_stmt = conn.prepare(
            "SELECT id, session_id, seq, role, content, tool_calls_json, tool_call_id,
                    context_json, usage_json, created_at
             FROM messages
             WHERE session_id = ?1
             ORDER BY seq ASC, id ASC",
        )?;
        let messages = msg_stmt
            .query_map([session_id], |r| {
                Ok(StoredMessage {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    seq: r.get(2)?,
                    role: r.get(3)?,
                    content: r.get(4)?,
                    tool_calls_json: r.get(5)?,
                    tool_call_id: r.get(6)?,
                    context_json: r.get(7)?,
                    usage_json: r.get(8)?,
                    created_at: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut run_stmt = conn.prepare(
            "SELECT id, session_id, message_id, tool_name, risk_level, args_json,
                    approval_state, status, exit_code, output_summary, diff_preview,
                    backup_path, duration_ms, created_at
             FROM tool_runs
             WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let tool_runs = run_stmt
            .query_map([session_id], map_tool_run)?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(Some(SessionDetail {
            session,
            messages,
            tool_runs,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_message(
        &self,
        session_id: &str,
        role: &str,
        content: &str,
        tool_calls_json: Option<&str>,
        tool_call_id: Option<&str>,
        context_json: Option<&str>,
        usage_json: Option<&str>,
    ) -> Result<StoredMessage> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE session_id = ?1",
            [session_id],
            |r| r.get(0),
        )?;
        let ts = now_ms();
        tx.execute(
            "INSERT INTO messages
             (session_id, seq, role, content, tool_calls_json, tool_call_id, context_json, usage_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session_id,
                next_seq,
                role,
                content,
                tool_calls_json,
                tool_call_id,
                context_json,
                usage_json,
                ts
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
            params![session_id, ts],
        )?;
        tx.commit()?;
        Ok(StoredMessage {
            id,
            session_id: session_id.to_owned(),
            seq: next_seq,
            role: role.to_owned(),
            content: content.to_owned(),
            tool_calls_json: tool_calls_json.map(str::to_owned),
            tool_call_id: tool_call_id.map(str::to_owned),
            context_json: context_json.map(str::to_owned),
            usage_json: usage_json.map(str::to_owned),
            created_at: ts,
        })
    }

    /// Persist the current retry's attachments only while this is still the
    /// unanswered user message. The retry keeps its original sequence number.
    pub(super) fn replace_unanswered_context(
        &self,
        session_id: &str,
        seq: i64,
        context_json: Option<&str>,
    ) -> Result<()> {
        let changed = self.lock_conn().execute(
            "UPDATE messages SET context_json = ?3 WHERE session_id = ?1 AND seq = ?2
             AND role = 'user' AND seq = (SELECT MAX(seq) FROM messages WHERE session_id = ?1)",
            params![session_id, seq, context_json],
        )?;
        ensure!(
            changed == 1,
            "session changed while retrying the last message"
        );
        Ok(())
    }

    pub fn record_tool_run(&self, run: &StoredToolRun) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT OR REPLACE INTO tool_runs
             (id, session_id, message_id, tool_name, risk_level, args_json, approval_state,
              status, exit_code, output_summary, diff_preview, backup_path, duration_ms, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                run.id,
                run.session_id,
                run.message_id,
                run.tool_name,
                run.risk_level,
                run.args_json,
                run.approval_state,
                run.status,
                run.exit_code,
                run.output_summary,
                run.diff_preview,
                run.backup_path,
                run.duration_ms as i64,
                run.created_at
            ],
        )?;
        Ok(())
    }

    pub fn get_tool_run(&self, tool_run_id: &str) -> Result<Option<StoredToolRun>> {
        let conn = self.lock_conn();
        let row = conn
            .query_row(
                "SELECT id, session_id, message_id, tool_name, risk_level, args_json,
                        approval_state, status, exit_code, output_summary, diff_preview,
                        backup_path, duration_ms, created_at
                 FROM tool_runs WHERE id = ?1",
                [tool_run_id],
                map_tool_run,
            )
            .optional()?;
        Ok(row)
    }

    /// Promotes a transient launcher QA/AI turn into a durable persisted session.
    pub fn promote_transient_turn(&self, snap: &TransientTurnSnapshot) -> Result<SessionDetail> {
        let title = sanitize_title(&snap.prompt);
        let session = self.create_session(
            &title,
            snap.workspace_dir.as_deref(),
            snap.provider_id.as_deref(),
            snap.model_id.as_deref(),
        )?;
        let ctx_json = if snap.citations.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&serde_json::json!({
                "citations": snap.citations,
            }))?)
        };
        let _ = self.append_message(&session.id, "user", &snap.prompt, None, None, None, None)?;
        let assistant_msg = self.append_message(
            &session.id,
            "assistant",
            &snap.answer,
            None,
            None,
            ctx_json.as_deref(),
            None,
        )?;
        for tr in &snap.tool_runs {
            let mut owned = tr.clone();
            owned.session_id = session.id.clone();
            owned.message_id = Some(assistant_msg.id);
            self.record_tool_run(&owned)?;
        }
        self.get_session(&session.id)?
            .context("promoted session missing immediately after insert")
    }

    pub fn export_session_markdown(&self, session_id: &str) -> Result<String> {
        let detail = self
            .get_session(session_id)?
            .with_context(|| format!("session not found: {session_id}"))?;
        let mut out = String::new();
        out.push_str(&format!("# {}\n\n", detail.session.title));
        if let Some(ws) = detail.session.workspace_dir.as_deref() {
            out.push_str(&format!("- Workspace: `{ws}`\n"));
        }
        if let Some(model) = detail.session.model_id.as_deref() {
            out.push_str(&format!("- Model: `{model}`\n"));
        }
        out.push('\n');

        for msg in &detail.messages {
            match msg.role.as_str() {
                "user" => {
                    out.push_str("## User\n\n");
                    out.push_str(&msg.content);
                    out.push_str("\n\n");
                }
                "assistant" => {
                    out.push_str("## Assistant\n\n");
                    if !msg.content.is_empty() {
                        out.push_str(&msg.content);
                        out.push_str("\n\n");
                    }
                }
                "tool" => {
                    out.push_str("### Tool Result\n\n```text\n");
                    out.push_str(&msg.content);
                    out.push_str("\n```\n\n");
                }
                "compaction" => {
                    out.push_str("> Context Summary:\n>\n");
                    for line in msg.content.lines() {
                        out.push_str("> ");
                        out.push_str(line);
                        out.push('\n');
                    }
                    out.push('\n');
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

fn open_persistent_connection(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
    .with_context(|| format!("open agent.db at {}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(conn)
}

fn init_schema(conn: &Connection) -> Result<()> {
    let app_id: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if app_id != 0 && app_id != AGENT_DB_APPLICATION_ID {
        bail!("unexpected SQLite application_id in agent.db: 0x{app_id:x}");
    }
    if version > AGENT_DB_SCHEMA_VERSION {
        bail!(
            "agent.db schema version {version} is newer than supported {AGENT_DB_SCHEMA_VERSION}"
        );
    }
    if app_id == AGENT_DB_APPLICATION_ID && version == AGENT_DB_SCHEMA_VERSION {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sessions (
             id              TEXT PRIMARY KEY,
             title           TEXT NOT NULL,
             workspace_dir   TEXT,
             provider_id     TEXT,
             model_id        TEXT,
             pinned          INTEGER NOT NULL DEFAULT 0,
             archived        INTEGER NOT NULL DEFAULT 0,
             created_at      INTEGER NOT NULL,
             updated_at      INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS messages (
             id              INTEGER PRIMARY KEY AUTOINCREMENT,
             session_id      TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             seq             INTEGER NOT NULL,
             role            TEXT NOT NULL,
             content         TEXT NOT NULL DEFAULT '',
             tool_calls_json TEXT,
             tool_call_id    TEXT,
             context_json    TEXT,
             usage_json      TEXT,
             created_at      INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_messages_session_seq ON messages(session_id, seq);

         CREATE TABLE IF NOT EXISTS tool_runs (
             id              TEXT PRIMARY KEY,
             session_id      TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             message_id      INTEGER REFERENCES messages(id) ON DELETE SET NULL,
             tool_name       TEXT NOT NULL,
             risk_level      TEXT NOT NULL,
             args_json       TEXT NOT NULL,
             approval_state  TEXT NOT NULL,
             status          TEXT NOT NULL,
             exit_code       INTEGER,
             output_summary  TEXT NOT NULL DEFAULT '',
             diff_preview    TEXT,
             backup_path     TEXT,
             duration_ms     INTEGER NOT NULL DEFAULT 0,
             created_at      INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_tool_runs_session ON tool_runs(session_id, created_at);

         CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
             content,
             content='messages',
             content_rowid='id',
             tokenize='trigram'
         );

         CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
             INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
         END;
         CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
             INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
         END;
         CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF content ON messages BEGIN
             INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
             INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
         END;",
    )?;
    conn.pragma_update(None, "application_id", AGENT_DB_APPLICATION_ID)?;
    conn.pragma_update(None, "user_version", AGENT_DB_SCHEMA_VERSION)?;
    ensure!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?
            == AGENT_DB_SCHEMA_VERSION,
        "failed to persist agent.db schema version"
    );
    Ok(())
}

fn sanitize_title(raw: &str) -> String {
    let single: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();
    if single.is_empty() {
        return "New AI Session".to_string();
    }
    let mut out = String::new();
    for ch in single.chars().take(60) {
        out.push(ch);
    }
    if single.chars().count() > 60 {
        out.push('…');
    }
    out
}

fn map_session_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionSummary> {
    let preview: Option<String> = r.get(10)?;
    let trimmed_preview = preview.map(|p| {
        let one_line: String = p.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut s: String = one_line.chars().take(120).collect();
        if one_line.chars().count() > 120 {
            s.push('…');
        }
        s
    });
    Ok(SessionSummary {
        id: r.get(0)?,
        title: r.get(1)?,
        workspace_dir: r.get(2)?,
        provider_id: r.get(3)?,
        model_id: r.get(4)?,
        pinned: r.get::<_, i64>(5)? != 0,
        archived: r.get::<_, i64>(6)? != 0,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
        message_count: r.get::<_, i64>(9)?.max(0) as usize,
        preview: trimmed_preview,
    })
}

fn map_tool_run(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredToolRun> {
    Ok(StoredToolRun {
        id: r.get(0)?,
        session_id: r.get(1)?,
        message_id: r.get(2)?,
        tool_name: r.get(3)?,
        risk_level: r.get(4)?,
        args_json: r.get(5)?,
        approval_state: r.get(6)?,
        status: r.get(7)?,
        exit_code: r.get(8)?,
        output_summary: r.get(9)?,
        diff_preview: r.get(10)?,
        backup_path: r.get(11)?,
        duration_ms: r.get::<_, i64>(12)?.max(0) as u64,
        created_at: r.get(13)?,
    })
}
