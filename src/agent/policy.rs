//! Security policy, risk classification (L0/L1/L2), path/credential guardrails,
//! unified diff preview builder, and `Condvar`-based human approval gate.
//!
//! Safety invariant: L1/L2 tools physically block on `ApprovalBroker::wait_for_decision`
//! until the UI submits a matching `(run_id, approval_id)` decision or cancellation fires.
//! Untrusted model text or file contents can never bypass this barrier.

use crate::agent::types::{ApprovalDecisionKind, ApprovalPolicy, RiskLevel};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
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

/// Computes effective risk level taking concrete tool arguments into account
/// (e.g. pure read-only shell inspections such as `git log` / `git status` / `ls` are `L0`).
pub fn effective_tool_risk(tool_name: &str, args: &Value) -> RiskLevel {
    if tool_name == "run_shell"
        && let Some(cmd) = args.get("command").and_then(Value::as_str)
        && is_readonly_shell_command(cmd)
    {
        return RiskLevel::L0;
    }
    classify_tool_risk(tool_name)
}

/// Decides whether a tool invocation must block for explicit human approval under `policy`.
///
/// Hard invariant: commands requiring interactive elevation/login (`handoff == true`) ALWAYS
/// require human intervention regardless of `ApprovalPolicy`.
pub fn requires_human_approval(policy: ApprovalPolicy, risk: RiskLevel, handoff: bool) -> bool {
    if handoff {
        return true;
    }
    match policy {
        ApprovalPolicy::Ask => risk != RiskLevel::L0,
        ApprovalPolicy::AutoSafe => risk == RiskLevel::L2,
        ApprovalPolicy::AutoAll => false,
    }
}

/// Conservative classifier for strictly read-only shell inspection commands (e.g. `git log`,
/// `git status`, `cd repo && git diff`, `ls`, `rg`, `find` without `-exec`/`-delete`).
/// Rejects file redirections, command substitution, elevation, and any mutating flags.
pub fn is_readonly_shell_command(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || needs_terminal_handoff(trimmed) {
        return false;
    }
    // Reject command substitutions and backticks which could hide arbitrary writes.
    if trimmed.contains("$(")
        || trimmed.contains('`')
        || trimmed.contains("<(")
        || trimmed.contains(">(")
    {
        return false;
    }
    // Normalize harmless stderr redirections (`2>/dev/null`, `2>&1`) before checking for output redirections.
    let scrubbed = trimmed
        .replace("2>/dev/null", "")
        .replace("2> /dev/null", "")
        .replace("2>&1", "");
    if scrubbed.contains('>') {
        return false;
    }

    // Split on shell control operators `&&`, `||`, `|`, `;` (outside quotes) and require every segment to be read-only.
    let segments = split_shell_segments(&scrubbed);
    if segments.is_empty() {
        return false;
    }
    segments.iter().all(|seg| is_readonly_segment(seg))
}

fn split_shell_segments(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && !in_single {
            cur.push(ch);
            if let Some(next) = chars.next() {
                cur.push(next);
            }
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            cur.push(ch);
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            cur.push(ch);
            continue;
        }
        if !in_single && !in_double {
            if ch == ';' {
                let s = cur.trim().to_owned();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
                continue;
            }
            if ch == '|' {
                if chars.peek() == Some(&'|') {
                    let _ = chars.next();
                }
                let s = cur.trim().to_owned();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
                continue;
            }
            if ch == '&' {
                if chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    let s = cur.trim().to_owned();
                    if !s.is_empty() {
                        out.push(s);
                    }
                    cur.clear();
                    continue;
                }
                // Background `&` is not allowed in read-only auto-approval.
                return Vec::new();
            }
        }
        cur.push(ch);
    }
    if in_single || in_double {
        return Vec::new();
    }
    let tail = cur.trim().to_owned();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

fn is_readonly_segment(segment: &str) -> bool {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    // Skip leading `VAR=value` inline env assignments.
    let mut idx = 0usize;
    while idx < tokens.len()
        && tokens[idx].contains('=')
        && !tokens[idx].starts_with('-')
        && !tokens[idx].starts_with('/')
    {
        idx += 1;
    }
    if idx >= tokens.len() {
        return false;
    }
    let cmd = tokens[idx]
        .rsplit('/')
        .next()
        .unwrap_or(tokens[idx])
        .to_ascii_lowercase();
    let args = &tokens[idx + 1..];

    // Never allow read-only shell commands to touch blocked credential/secret filenames.
    for tok in args {
        let stripped = tok.trim_matches(|c| c == '\'' || c == '"');
        if !stripped.starts_with('-') && is_blocked_agent_path(Path::new(stripped)) {
            return false;
        }
    }

    match cmd.as_str() {
        "cd" | "ls" | "ll" | "pwd" | "echo" | "printf" | "cat" | "head" | "tail" | "wc"
        | "which" | "where" | "type" | "file" | "stat" | "du" | "df" | "uname" | "sw_vers"
        | "whoami" | "id" | "hostname" | "date" | "ps" | "pgrep" | "rg" | "grep" | "egrep"
        | "fgrep" | "cut" | "sort" | "uniq" | "tr" | "jq" | "tree" | "realpath" | "readlink"
        | "dirname" | "basename" | "md5" | "shasum" | "sha256sum" | "sysctl" | "uptime"
        | "system_profiler" => true,
        "sed" => !args
            .iter()
            .any(|a| *a == "-i" || a.starts_with("-i") || *a == "--in-place"),
        "awk" => !args.iter().any(|a| a.contains("system(") || *a == "-i"),
        "find" => !args.iter().any(|a| {
            matches!(
                *a,
                "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprintf"
            )
        }),
        "git" => is_readonly_git(args),
        "brew" => args.first().is_some_and(|sub| {
            matches!(
                *sub,
                "list" | "ls" | "info" | "search" | "--version" | "-v" | "--prefix" | "outdated"
            )
        }),
        "cargo" => args.first().is_some_and(|sub| {
            matches!(
                *sub,
                "--version" | "-V" | "metadata" | "tree" | "locate-project"
            )
        }),
        "winget" => args
            .first()
            .is_some_and(|sub| matches!(*sub, "list" | "search" | "show" | "--version" | "-v")),
        "rustc" | "node" | "npm" | "pnpm" | "python" | "python3" | "uv" | "go" | "swift" => args
            .first()
            .is_some_and(|sub| matches!(*sub, "--version" | "-v" | "-V" | "version")),
        "xcode-select" => args == ["-p"] || args == ["--print-path"] || args == ["--version"],
        _ => false,
    }
}

fn is_readonly_git(args: &[&str]) -> bool {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i];
        match a {
            "-C" | "-c" | "--git-dir" | "--work-tree" => {
                i += 2;
            }
            "--no-pager" | "--bare" | "--literal-pathspecs" => {
                i += 1;
            }
            _ if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") => {
                i += 1;
            }
            _ => break,
        }
    }
    let Some(&sub) = args.get(i) else {
        return false;
    };
    let rest = &args[i + 1..];
    match sub {
        "status" | "log" | "diff" | "show" | "rev-parse" | "describe" | "shortlog" | "ls-files"
        | "ls-tree" | "blame" | "reflog" | "grep" | "rev-list" | "cat-file" | "name-rev"
        | "--version" => true,
        "branch" => !rest.iter().any(|a| {
            matches!(
                *a,
                "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "-f" | "--delete" | "--move" | "--copy"
            )
        }),
        "tag" => !rest
            .iter()
            .any(|a| matches!(*a, "-d" | "--delete" | "-a" | "-s" | "-f" | "-m")),
        "remote" => rest.is_empty() || rest == ["-v"] || rest == ["--verbose"],
        "worktree" => rest.first() == Some(&"list"),
        "config" => rest
            .iter()
            .any(|a| matches!(*a, "--get" | "--get-all" | "--list" | "-l")),
        _ => false,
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
