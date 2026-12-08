//! Security policy, risk classification (L0/L1/L2), path/credential guardrails,
//! unified diff preview builder, and `Condvar`-based human approval gate.
//!
//! Safety invariant: L1/L2 tools physically block on `ApprovalBroker::wait_for_decision`
//! until the UI submits a matching `(run_id, approval_id)` decision or cancellation fires.
//! Untrusted model text or file contents can never bypass this barrier.

use crate::agent::types::{ApprovalDecisionKind, RiskLevel};
use anyhow::{Result, bail, ensure};
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub fn classify_tool_risk(tool_name: &str) -> RiskLevel {
    match tool_name {
        "lumen_search" | "read_file" | "list_dir" | "system_inspect" => RiskLevel::L0,
        "write_file" | "edit_file" | "update_memory" | "save_workflow" => RiskLevel::L1,
        "run_shell" => RiskLevel::L2,
        _ => RiskLevel::L2,
    }
}

/// Detects commands that require interactive elevation (`sudo`, UAC, interactive auth)
/// so the UI offers a transparent "Open in Terminal" handoff instead of hanging on hidden stdin.
pub fn needs_terminal_handoff(command: &str) -> bool {
    let lower = format!(" {} ", command.trim().to_ascii_lowercase());
    let patterns = [
        " sudo ",
        " doas ",
        " su ",
        " su -",
        " runas ",
        "-verb runas",
        "gh auth login",
        "npm login",
        "docker login",
        "brew doctor",
        "xcode-select --install",
        "passwd",
        "chsh ",
        " ssh ",
    ];
    patterns.iter().any(|p| lower.contains(p))
}

/// Suggests an appropriate default timeout for shell commands (300s for package installs, 30s default).
pub fn suggested_shell_timeout_secs(command: &str, requested: Option<u64>) -> u64 {
    if let Some(secs) = requested {
        return secs.clamp(5, 600);
    }
    let lower = command.to_ascii_lowercase();
    let long_running = [
        "brew install",
        "brew upgrade",
        "winget install",
        "winget upgrade",
        "scoop install",
        "choco install",
        "cargo build",
        "cargo install",
        "pip install",
        "uv tool install",
        "uv pip install",
        "npm install",
        "pnpm install",
        "yarn install",
        "apt install",
    ];
    if long_running.iter().any(|p| lower.contains(p)) {
        300
    } else {
        30
    }
}

/// Resolves a tool path argument against `workspace_dir` (expanding leading `~/`).
pub fn resolve_tool_path(raw: &str, workspace_dir: Option<&Path>) -> Result<PathBuf> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "path must not be empty");
    ensure!(
        !trimmed.bytes().any(|b| b == 0),
        "path must not contain NUL bytes"
    );
    let expanded = if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let home =
            user_home_dir().ok_or_else(|| anyhow::anyhow!("cannot resolve home directory"))?;
        home.join(rest)
    } else if trimmed == "~" {
        user_home_dir().ok_or_else(|| anyhow::anyhow!("cannot resolve home directory"))?
    } else {
        let candidate = PathBuf::from(trimmed);
        if candidate.is_absolute() {
            candidate
        } else if let Some(ws) = workspace_dir {
            ws.join(candidate)
        } else {
            std::env::current_dir()?.join(candidate)
        }
    };

    // Normalize `.` and reject raw `..` escapes where unresolved symlinks might trick checks.
    let mut normalized = PathBuf::new();
    for comp in expanded.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    bail!("path traverses above filesystem root");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// Validates that a path is safe for read operations (blocks credentials, Lumen agent secrets, and cloud placeholders).
pub fn validate_read_path(path: &Path) -> Result<()> {
    if is_blocked_agent_path(path) {
        bail!(
            "access denied: '{}' is a protected credential or private Lumen secret file",
            path.display()
        );
    }
    Ok(())
}

/// Validates that a path is safe for write/edit operations (blocks credentials, OS system dirs, symlinks, and cloud placeholders).
pub fn validate_write_path(path: &Path) -> Result<()> {
    if is_blocked_agent_path(path) {
        bail!(
            "write denied: '{}' is a protected credential or private Lumen secret path",
            path.display()
        );
    }
    if is_protected_system_path(path) {
        bail!(
            "write denied: '{}' is inside a protected operating system directory",
            path.display()
        );
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            bail!(
                "write denied: refusing to write through symlink '{}'",
                path.display()
            );
        }
        if crate::platform::availability(path, &meta) == "placeholder" {
            bail!(
                "write denied: '{}' is a cloud-only placeholder file",
                path.display()
            );
        }
        #[cfg(windows)]
        if crate::platform::is_windows_reparse_point(
            std::os::windows::fs::MetadataExt::file_attributes(&meta),
        ) {
            bail!(
                "write denied: refusing to write through reparse point '{}'",
                path.display()
            );
        }
    }
    Ok(())
}

pub fn is_blocked_agent_path(path: &Path) -> bool {
    if crate::rag::is_blocked_direct_path(path) {
        return true;
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "provider-keys.json"
                | "agent.db"
                | "agent.db-wal"
                | "agent.db-shm"
                | "index.sqlite"
                | "index.sqlite-wal"
                | "index.sqlite-shm"
                | "clipboard.sqlite"
        ) {
            return true;
        }
    }
    false
}

fn is_protected_system_path(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let blocked = [
            "/System",
            "/usr",
            "/bin",
            "/sbin",
            "/Library/Keychains",
            "/etc/sudoers",
            "/etc/passwd",
            "/etc/shadow",
            "/private/etc/sudoers",
        ];
        blocked.iter().any(|p| path.starts_with(p))
    }
    #[cfg(windows)]
    {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        lower.starts_with(r"c:\windows")
            || lower.starts_with(r"c:\program files")
            || lower.starts_with(r"c:\programdata\microsoft")
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// Builds a readable unified-style diff preview capped to `max_lines` for L1 approval cards.
pub fn build_diff_preview(
    path_label: &str,
    old_text: &str,
    new_text: &str,
    max_lines: usize,
) -> String {
    if old_text == new_text {
        return format!("--- {path_label}\n+++ {path_label}\n(no changes)");
    }
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    // Find common prefix and suffix to isolate changed hunk cleanly without O(N*M) memory.
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx_before = prefix.saturating_sub(2);
    let old_mid_end = old_lines.len() - suffix;
    let new_mid_end = new_lines.len() - suffix;
    let ctx_after_end = (old_mid_end + 2).min(old_lines.len());

    let mut out = Vec::new();
    out.push(format!("--- a/{path_label}"));
    out.push(format!("+++ b/{path_label}"));
    out.push(format!(
        "@@ -{},{} +{},{} @@",
        ctx_before + 1,
        (old_mid_end - ctx_before) + (ctx_after_end - old_mid_end),
        ctx_before + 1,
        (new_mid_end - ctx_before) + (ctx_after_end - old_mid_end)
    ));

    for line in &old_lines[ctx_before..prefix] {
        out.push(format!(" {line}"));
    }
    for line in &old_lines[prefix..old_mid_end] {
        out.push(format!("-{line}"));
    }
    for line in &new_lines[prefix..new_mid_end] {
        out.push(format!("+{line}"));
    }
    for line in &old_lines[old_mid_end..ctx_after_end] {
        out.push(format!(" {line}"));
    }

    if out.len() > max_lines {
        let omitted = out.len() - max_lines;
        out.truncate(max_lines);
        out.push(format!("... ({omitted} more diff lines omitted)"));
    }
    out.join("\n")
}

// ---------------------------------------------------------------------------
// Condvar-backed Approval Broker
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ResolvedApproval {
    pub decision: ApprovalDecisionKind,
    pub note: Option<String>,
}

struct PendingSlot {
    decision: Option<ResolvedApproval>,
}

pub struct ApprovalBroker {
    state: Mutex<HashMap<(String, String), PendingSlot>>,
    cv: Condvar,
}

impl Default for ApprovalBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(HashMap::new()),
            cv: Condvar::new(),
        }
    }

    /// Registers a pending approval slot and blocks the calling worker thread until
    /// `submit` resolves it or `cancel` becomes true.
    pub fn wait_for_decision(
        &self,
        run_id: &str,
        approval_id: &str,
        cancel: &AtomicBool,
    ) -> Option<ResolvedApproval> {
        let key = (run_id.to_owned(), approval_id.to_owned());
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key.clone(), PendingSlot { decision: None });

        loop {
            if cancel.load(Ordering::Acquire) {
                guard.remove(&key);
                return None;
            }
            if let Some(slot) = guard.get(&key)
                && let Some(dec) = slot.decision.clone()
            {
                guard.remove(&key);
                return Some(dec);
            }
            let (next_guard, _) = self
                .cv
                .wait_timeout(guard, Duration::from_millis(150))
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
    }

    /// Resolves a waiting approval from the UI thread. Returns `true` if a matching slot existed.
    pub fn submit(
        &self,
        run_id: &str,
        approval_id: &str,
        decision: ApprovalDecisionKind,
        note: Option<String>,
    ) -> bool {
        let key = (run_id.to_owned(), approval_id.to_owned());
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = guard.get_mut(&key) {
            slot.decision = Some(ResolvedApproval { decision, note });
            self.cv.notify_all();
            true
        } else {
            false
        }
    }

    /// Wakes all waiters (called after flipping a run's `AtomicBool` cancel flag).
    pub fn wake_all(&self) {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }
}
