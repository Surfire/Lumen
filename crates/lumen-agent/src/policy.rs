//! Security policy, risk classification (L0/L1/L2), path/credential guardrails,
//! unified diff preview builder, and `Condvar`-based human approval gate.
//!
//! Safety invariant: L1/L2 tools physically block on `ApprovalBroker::wait_for_decision`
//! until the UI submits a matching `(run_id, approval_id)` decision or cancellation fires.
//! Untrusted model text or file contents can never bypass this barrier.

use crate::types::{
    AgentRunMode, ApprovalDecisionKind, ApprovalPolicy, RiskLevel, WebSearchConfig,
};
use anyhow::{Context, Result, bail, ensure};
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
        "lumen_search" | "read_file" | "list_dir" | "system_inspect" | "web_search"
        | "web_fetch" => RiskLevel::L0,
        "write_file" | "edit_file" | "update_memory" | "save_workflow" => RiskLevel::L1,
        "run_shell" => RiskLevel::L2,
        _ => RiskLevel::L2,
    }
}

/// Hard allowlist of built-in read-only tools permitted in [`AgentRunMode::HeadlessReadonly`].
///
/// Security invariant: `HeadlessReadonly` never relies on `RiskLevel::L0` alone — MCP tools,
/// `run_shell` (even read-only shell commands like `ls` or `git status`), and all L1/L2 tools
/// are rejected at both schema construction and tool dispatch.
pub fn is_allowed_headless_readonly_tool(
    tool_name: &str,
    web_cfg: Option<&WebSearchConfig>,
) -> bool {
    match tool_name {
        "lumen_search" | "read_file" | "list_dir" | "system_inspect" => true,
        "web_search" => web_cfg.is_some_and(WebSearchConfig::search_enabled),
        "web_fetch" => web_cfg.is_some_and(WebSearchConfig::fetch_enabled),
        _ => false,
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

/// Computes the effective approval policy for a run based on its entry mode.
///
/// Hard invariant: runs started from `LauncherQuick` always begin under `ApprovalPolicy::Ask`
/// regardless of the workspace policy (`AutoSafe` or `AutoAll`), so escalating from quick-answer
/// to any L1/L2 mutation always opens the AI Window and pauses for explicit human approval first.
/// Runs initiated directly inside `WorkspaceAgent` preserve the requested policy verbatim.
pub fn effective_policy_for_run(mode: AgentRunMode, policy: ApprovalPolicy) -> ApprovalPolicy {
    match mode {
        AgentRunMode::LauncherQuick
        | AgentRunMode::HeadlessReadonly
        | AgentRunMode::HeadlessApprove => ApprovalPolicy::Ask,
        AgentRunMode::WorkspaceAgent => policy,
    }
}

/// Per-run session approval tracker that scopes `AllowSession` strictly to the
/// approved risk level (so approving an L1 file edit NEVER disables L2 shell confirmation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionApprovalState {
    pub policy: ApprovalPolicy,
    pub allow_l1_session: bool,
    pub allow_l2_session: bool,
}

impl SessionApprovalState {
    pub fn new(policy: ApprovalPolicy) -> Self {
        Self {
            policy,
            allow_l1_session: false,
            allow_l2_session: false,
        }
    }

    pub fn for_run(mode: AgentRunMode, policy: ApprovalPolicy) -> Self {
        Self::new(effective_policy_for_run(mode, policy))
    }

    pub fn requires_approval(&self, risk: RiskLevel, handoff: bool) -> bool {
        if handoff {
            return true;
        }
        if !requires_human_approval(self.policy, risk, false) {
            return false;
        }
        match risk {
            RiskLevel::L0 => false,
            RiskLevel::L1 => !self.allow_l1_session,
            RiskLevel::L2 => !self.allow_l2_session,
        }
    }

    pub fn grant_session(&mut self, risk: RiskLevel) {
        match risk {
            RiskLevel::L0 => {}
            RiskLevel::L1 => self.allow_l1_session = true,
            RiskLevel::L2 => self.allow_l2_session = true,
        }
    }
}

/// Parsed single-segment read-only command eligible for direct `Command::new(program).args(args)`
/// execution without any shell interpreter (`/bin/zsh` or `powershell.exe`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectReadonlyCommand {
    pub env_overrides: Vec<(String, String)>,
    pub program: String,
    pub args: Vec<String>,
}

/// Attempts to parse `command` into a strictly safe, single-segment direct executable
/// invocation (`Command::new(program).args(args)`) that never touches a shell interpreter.
///
/// Rejects pipelines, control operators, redirections, process/command substitutions,
/// unquoted parentheses/braces, and any non-single-quoted `$`, `*`, `?`, `[`, `~`.
pub fn parse_direct_readonly_command(command: &str) -> Option<DirectReadonlyCommand> {
    let trimmed = command.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
        || needs_terminal_handoff(trimmed)
        || has_forbidden_readonly_syntax(trimmed, false)
    {
        return None;
    }
    let tokens = tokenize_shell_segment(trimmed)?;
    let parsed = parse_readonly_tokens(&tokens)?;
    if !is_direct_readonly_binary(&parsed.cmd_lower, parsed.args) {
        return None;
    }
    Some(DirectReadonlyCommand {
        env_overrides: parsed.env_overrides,
        program: parsed.program.to_owned(),
        args: parsed.args.to_vec(),
    })
}

/// Conservative classifier for strictly read-only shell inspection commands (e.g. `git log`,
/// `git status`, `cd repo && git diff`, `ls`, `rg`, `find` without `-exec`/`-delete`).
///
/// - Safe single-segment commands are executed directly via `Command::new(bin).args(argv)`
///   without any shell interpreter and are L0 on all platforms.
/// - Shell-channel fallbacks (pipelines, `&&`, `||`, `;`, `2>/dev/null`) are NEVER downgraded
///   to L0 on Windows (PowerShell stays L2), and on Unix strictly reject `=(` process
///   substitution, non-single-quoted `$`/`*`/`?`/`[`/`~`, unquoted `(`/`}`, `sort -o`/`--output`,
///   and 2-argument `uniq`.
pub fn is_readonly_shell_command(command: &str) -> bool {
    is_readonly_shell_command_for_platform(command, cfg!(windows))
}

pub fn is_readonly_shell_command_for_platform(command: &str, is_windows: bool) -> bool {
    if parse_direct_readonly_command(command).is_some() {
        return true;
    }
    if is_windows {
        return false;
    }
    is_readonly_unix_shell_command(command)
}

fn is_readonly_unix_shell_command(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
        || needs_terminal_handoff(trimmed)
    {
        return false;
    }
    // Normalize harmless stderr redirections (`2>/dev/null`, `2>&1`) outside quotes before checking syntax/redirections.
    let scrubbed = strip_harmless_stderr_redirects(trimmed);
    if has_forbidden_readonly_syntax(&scrubbed, true) || has_unquoted_redirection(&scrubbed) {
        return false;
    }

    // Split on shell control operators `&&`, `||`, `|`, `;` (outside quotes) and require every segment to be read-only.
    let segments = split_shell_segments(&scrubbed);
    if segments.is_empty() {
        return false;
    }
    segments.iter().all(|seg| is_readonly_segment(seg))
}

/// Quote-aware syntax guard for read-only commands:
/// - Rejects command/process substitutions (`$(`, `` ` ``, `<(`, `>(`, `=(`).
/// - Rejects any `$`, `*`, `?`, `[`, `~` outside single quotes (including inside double quotes)
///   so env/glob/tilde expansion and PowerShell type expressions cannot bypass path or safety rules.
/// - Rejects unquoted `(`, `)`, `{`, `}`, `<`.
/// - When `allow_shell_operators` is `false` (direct exec), also rejects unquoted `>`, `;`, `|`, `&`.
fn has_forbidden_readonly_syntax(input: &str, allow_shell_operators: bool) -> bool {
    if input.contains("$(")
        || input.contains('`')
        || input.contains("<(")
        || input.contains(">(")
        || input.contains("=(")
    {
        return true;
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        // Outside single quotes (unquoted OR double-quoted), reject expansion/glob/tilde chars.
        if matches!(ch, '$' | '*' | '?' | '[' | '~') {
            return true;
        }
        if ch == '\\' {
            let Some(next) = chars.next() else {
                return true;
            };
            if matches!(next, '$' | '*' | '?' | '[' | '~' | '`') {
                return true;
            }
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '(' | ')' | '{' | '}' | '<' => return true,
            '>' | ';' | '|' | '&' if !allow_shell_operators => return true,
            _ => {}
        }
    }
    in_single || in_double
}

fn strip_harmless_stderr_redirects(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_single = false;
    let mut in_double = false;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch == '\\' && !in_single {
            out.push(ch);
            i += ch.len_utf8();
            if i < bytes.len() {
                let next = input[i..].chars().next().unwrap();
                out.push(next);
                i += next.len_utf8();
            }
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_single && !in_double {
            let rest = &input[i..];
            let preceded_ok = out
                .chars()
                .last()
                .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, ';' | '|' | '&'));
            if preceded_ok
                && let Some(matched) = ["2>/dev/null", "2> /dev/null", "2>&1"].iter().find(|pat| {
                    rest.strip_prefix(*pat).is_some_and(|after| {
                        after
                            .chars()
                            .next()
                            .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, ';' | '|' | '&'))
                    })
                })
            {
                i += matched.len();
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn has_unquoted_redirection(input: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && !in_single {
            let _ = chars.next();
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double && ch == '>' {
            return true;
        }
    }
    false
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

/// Quote-aware POSIX-like tokenizer for a single shell pipeline segment.
/// Returns `None` on unclosed quotes or dangling backslash (fail-closed).
fn tokenize_shell_segment(segment: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = segment.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' {
                let next = chars.next()?;
                if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                    cur.push(next);
                } else {
                    cur.push('\\');
                    cur.push(next);
                }
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                let next = chars.next()?;
                cur.push(next);
                has_token = true;
            }
            c if c.is_ascii_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            other => {
                cur.push(other);
                has_token = true;
            }
        }
    }
    if in_single || in_double {
        return None;
    }
    if has_token {
        tokens.push(cur);
    }
    Some(tokens)
}

fn is_safe_inline_env_assignment(token: &str) -> bool {
    let Some((name, _val)) = token.split_once('=') else {
        return false;
    };
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return false;
    }
    matches!(
        name,
        "LC_ALL" | "LANG" | "LC_CTYPE" | "TZ" | "NO_COLOR" | "CLICOLOR" | "HOMEBREW_NO_AUTO_UPDATE"
    )
}

fn token_references_blocked_path(tok: &str) -> bool {
    if !tok.starts_with('-') && is_blocked_agent_path(Path::new(tok)) {
        return true;
    }
    if tok.starts_with('-')
        && let Some((_, rhs)) = tok.split_once('=')
        && !rhs.is_empty()
        && is_blocked_agent_path(Path::new(rhs))
    {
        return true;
    }
    // Also inspect attached short-option arguments like `-f/Users/alice/.ssh/id_ed25519`
    // or `-f~/.aws/credentials` (without `=`).
    if tok.starts_with('-') && !tok.starts_with("--") {
        let mut chars = tok.chars();
        let _ = chars.next(); // leading '-'
        if chars.next().is_some() {
            let attached = chars.as_str();
            if !attached.is_empty() && is_blocked_agent_path(Path::new(attached)) {
                return true;
            }
        }
    }
    false
}

fn is_trusted_readonly_command_path(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if !raw.contains('/') && !raw.contains('\\') {
        return true;
    }
    #[cfg(not(windows))]
    {
        let trusted_prefixes = [
            "/usr/bin/",
            "/bin/",
            "/usr/local/bin/",
            "/opt/homebrew/bin/",
        ];
        trusted_prefixes.iter().any(|prefix| {
            raw.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && !rest.contains('/') && !rest.contains('\\'))
        })
    }
    #[cfg(windows)]
    {
        false
    }
}

struct ParsedReadonlyTokens<'a> {
    env_overrides: Vec<(String, String)>,
    program: &'a str,
    cmd_lower: String,
    args: &'a [String],
}

fn parse_readonly_tokens(tokens: &[String]) -> Option<ParsedReadonlyTokens<'_>> {
    if tokens.is_empty() {
        return None;
    }
    // Only allow a small strict allowlist of benign inline env assignments (forbid GIT_EXTERNAL_DIFF, LD_PRELOAD, etc.).
    let mut env_overrides = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len()
        && tokens[idx].contains('=')
        && !tokens[idx].starts_with('-')
        && !tokens[idx].starts_with('/')
    {
        if !is_safe_inline_env_assignment(&tokens[idx]) {
            return None;
        }
        if let Some((k, v)) = tokens[idx].split_once('=') {
            env_overrides.push((k.to_owned(), v.to_owned()));
        }
        idx += 1;
    }
    if idx >= tokens.len() {
        return None;
    }
    let raw_program = tokens[idx].as_str();
    if !is_trusted_readonly_command_path(raw_program) {
        return None;
    }
    let cmd_base = raw_program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw_program)
        .to_ascii_lowercase();
    let cmd = cmd_base
        .strip_suffix(".exe")
        .unwrap_or(&cmd_base)
        .to_owned();
    let args = &tokens[idx + 1..];

    // Never allow read-only shell commands to touch blocked credential/secret filenames.
    if args.iter().any(|tok| token_references_blocked_path(tok)) {
        return None;
    }
    Some(ParsedReadonlyTokens {
        env_overrides,
        program: raw_program,
        cmd_lower: cmd,
        args,
    })
}

fn is_direct_readonly_binary(cmd: &str, args: &[String]) -> bool {
    match cmd {
        "ls" | "pwd" | "cat" | "head" | "tail" | "wc" | "which" | "where" | "file" | "stat"
        | "du" | "df" | "uname" | "sw_vers" | "whoami" | "id" | "hostname" | "date" | "ps"
        | "pgrep" | "grep" | "egrep" | "fgrep" | "cut" | "tr" | "jq" | "tree" | "realpath"
        | "readlink" | "dirname" | "basename" | "md5" | "shasum" | "sha256sum" | "uptime"
        | "system_profiler" => true,
        "sysctl" => is_readonly_sysctl(args),
        "sort" => is_readonly_sort(args),
        "uniq" => is_readonly_uniq(args),
        "rg" => is_readonly_rg(args),
        "sed" => is_readonly_sed(args),
        "find" => is_readonly_find(args),
        "git" => is_readonly_git(args),
        "brew" => args.first().map(String::as_str).is_some_and(|sub| {
            matches!(
                sub,
                "list" | "ls" | "info" | "search" | "--version" | "-v" | "--prefix" | "outdated"
            )
        }),
        "cargo" => args.first().map(String::as_str).is_some_and(|sub| {
            matches!(
                sub,
                "--version" | "-V" | "metadata" | "tree" | "locate-project"
            )
        }),
        "winget" => args
            .first()
            .map(String::as_str)
            .is_some_and(|sub| matches!(sub, "list" | "search" | "show" | "--version" | "-v")),
        "rustc" | "node" | "npm" | "pnpm" | "python" | "python3" | "uv" | "go" | "swift" => args
            .first()
            .map(String::as_str)
            .is_some_and(|sub| matches!(sub, "--version" | "-v" | "-V" | "version")),
        "xcode-select" => {
            args.len() == 1 && matches!(args[0].as_str(), "-p" | "--print-path" | "--version")
        }
        _ => false,
    }
}

fn is_readonly_segment(segment: &str) -> bool {
    let Some(tokens) = tokenize_shell_segment(segment) else {
        return false;
    };
    let Some(parsed) = parse_readonly_tokens(&tokens) else {
        return false;
    };
    if is_direct_readonly_binary(&parsed.cmd_lower, parsed.args) {
        return true;
    }
    matches!(
        parsed.cmd_lower.as_str(),
        "cd" | "ll" | "echo" | "printf" | "type"
    )
}

fn is_broad_find_root(raw: &str) -> bool {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return raw.trim().starts_with('/');
    }
    if matches!(
        trimmed,
        "~" | "$HOME" | "${HOME}" | "/Users" | "/home" | "/Volumes"
    ) {
        return true;
    }
    if let Some(rest) = trimmed
        .strip_prefix("/Users/")
        .or_else(|| trimmed.strip_prefix("/home/"))
    {
        return !rest.is_empty() && !rest.contains('/');
    }
    false
}

fn is_readonly_find(args: &[String]) -> bool {
    if args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-delete"
                | "-exec"
                | "-execdir"
                | "-ok"
                | "-okdir"
                | "-fprint"
                | "-fprint0"
                | "-fprintf"
                | "-fls"
        )
    }) {
        return false;
    }

    let has_shallow_maxdepth = args
        .windows(2)
        .any(|pair| pair[0] == "-maxdepth" && pair[1].parse::<u32>().is_ok_and(|depth| depth <= 2));
    if has_shallow_maxdepth {
        return true;
    }

    // Unbounded recursive `find` over `/`, `~`, `$HOME`, `/Users/<user>`, `/home/<user>`,
    // or `/Volumes` frequently times out (30s+) and traverses CloudStorage mounts; keep it L2
    // so Smart Allow does not auto-run a full-home scan alongside `lumen_search`.
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(a, "-H" | "-L" | "-P" | "-E" | "-X" | "-d" | "-s" | "-x") {
            i += 1;
            continue;
        }
        if a == "-f" {
            if let Some(path) = args.get(i + 1)
                && is_broad_find_root(path)
            {
                return false;
            }
            i += 2;
            continue;
        }
        if a.starts_with('-') || a == "(" || a == "!" || a == "," {
            break;
        }
        if is_broad_find_root(a) {
            return false;
        }
        i += 1;
    }
    true
}

fn is_readonly_sort(args: &[String]) -> bool {
    for a in args {
        let s = a.as_str();
        if s == "--" {
            break;
        }
        if s == "-o"
            || s == "--output"
            || s.starts_with("--output=")
            || s == "--compress-program"
            || s.starts_with("--compress-program=")
        {
            return false;
        }
        if let Some(short) = s.strip_prefix('-').filter(|r| !r.starts_with('-'))
            && short.contains('o')
        {
            return false;
        }
    }
    true
}

fn is_readonly_uniq(args: &[String]) -> bool {
    let mut positional = 0usize;
    let mut after_double_dash = false;
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_double_dash && s == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && s.starts_with('-') && s.len() > 1 {
            if matches!(
                s,
                "-f" | "-s" | "-w" | "--skip-fields" | "--skip-chars" | "--check-chars"
            ) {
                if i + 1 >= args.len() {
                    return false;
                }
                i += 2;
                continue;
            }
            if let Some(short) = s.strip_prefix('-').filter(|r| !r.starts_with('-')) {
                let chars: Vec<char> = short.chars().collect();
                if let Some(&last) = chars.last()
                    && matches!(last, 'f' | 's' | 'w')
                    && chars[..chars.len() - 1]
                        .iter()
                        .all(|c| matches!(c, 'c' | 'd' | 'D' | 'i' | 'u' | 'z'))
                {
                    if i + 1 >= args.len() {
                        return false;
                    }
                    i += 2;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        positional += 1;
        if positional >= 2 {
            return false;
        }
        i += 1;
    }
    true
}

fn is_readonly_rg(args: &[String]) -> bool {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if a == "--pre"
            || a.starts_with("--pre=")
            || a == "--pre-glob"
            || a.starts_with("--pre-glob=")
            || a == "--hostname-bin"
            || a.starts_with("--hostname-bin=")
        {
            return false;
        }
        i += 1;
    }
    true
}

fn is_readonly_sysctl(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    for a in args {
        let s = a.as_str();
        if s.contains('=') || matches!(s, "--write" | "--load" | "--system") {
            return false;
        }
        if let Some(short) = s.strip_prefix('-').filter(|r| !r.starts_with('-'))
            && short.chars().any(|c| matches!(c, 'w' | 'W' | 'p' | 'f'))
        {
            return false;
        }
    }
    true
}

/// Strict read-only `sed` validator:
/// - Allowlists only safe flags (`-n`, `-E`, `-r`, `-e`, `-z`, `--quiet`, `--silent`,
///   `--regexp-extended`, `--expression`, `--null-data`, `--`); rejects `-i`, `-f`, etc.
/// - Inspects every sed script to reject `e` (shell exec), `w`/`W` (file write),
///   `r`/`R` (file read), and `s///` substitution flags containing `e` or `w`.
fn is_readonly_sed(args: &[String]) -> bool {
    let mut scripts: Vec<&str> = Vec::new();
    let mut saw_explicit_script = false;
    let mut i = 0usize;
    let mut after_double_dash = false;

    while i < args.len() {
        let a = args[i].as_str();
        if !after_double_dash && a == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && a.starts_with('-') && a.len() > 1 {
            if let Some(expr) = a.strip_prefix("--expression=") {
                scripts.push(expr);
                saw_explicit_script = true;
                i += 1;
                continue;
            }
            match a {
                "-n" | "--quiet" | "--silent" | "-E" | "-r" | "--regexp-extended" | "-z"
                | "--null-data" => {
                    i += 1;
                    continue;
                }
                "-e" | "--expression" => {
                    let Some(expr) = args.get(i + 1) else {
                        return false;
                    };
                    scripts.push(expr.as_str());
                    saw_explicit_script = true;
                    i += 2;
                    continue;
                }
                _ => {
                    // Allow short flag clusters composed exclusively of safe flags (`n`, `E`, `r`, `z`),
                    // optionally ending with `e` taking the next arg.
                    if let Some(cluster) = a.strip_prefix('-').filter(|c| !c.starts_with('-')) {
                        let chars: Vec<char> = cluster.chars().collect();
                        if !chars.is_empty()
                            && chars[..chars.len() - 1]
                                .iter()
                                .all(|c| matches!(c, 'n' | 'E' | 'r' | 'z'))
                        {
                            let last = *chars.last().unwrap();
                            if matches!(last, 'n' | 'E' | 'r' | 'z') {
                                i += 1;
                                continue;
                            }
                            if last == 'e' {
                                let Some(expr) = args.get(i + 1) else {
                                    return false;
                                };
                                scripts.push(expr.as_str());
                                saw_explicit_script = true;
                                i += 2;
                                continue;
                            }
                        }
                    }
                    return false;
                }
            }
        }
        // First positional argument is the script unless `-e` / `--expression` was provided.
        if !saw_explicit_script {
            scripts.push(a);
            saw_explicit_script = true;
        }
        i += 1;
    }

    if scripts.is_empty() {
        return false;
    }
    scripts.iter().all(|s| is_readonly_sed_script(s))
}

fn is_readonly_sed_script(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        // Skip whitespace, semicolons, braces, negation.
        while i < chars.len()
            && (chars[i].is_ascii_whitespace() || matches!(chars[i], ';' | '{' | '}' | '!'))
        {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        // Comment to end of line.
        if chars[i] == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Skip optional address range: numbers, `$`, `~`, `,`, `+`, `/regex/`, `\cregexc`.
        loop {
            while i < chars.len() && chars[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= chars.len() {
                break;
            }
            if chars[i].is_ascii_digit() || matches!(chars[i], '$' | ',' | '~' | '+') {
                i += 1;
                continue;
            }
            if chars[i] == '/' {
                i += 1;
                if !skip_sed_delimited(&chars, &mut i, '/') {
                    return false;
                }
                // Optional regex address flags (e.g. `I`, `M`).
                while i < chars.len() && matches!(chars[i], 'I' | 'M') {
                    i += 1;
                }
                continue;
            }
            if chars[i] == '\\' {
                i += 1;
                if i >= chars.len() {
                    return false;
                }
                let delim = chars[i];
                i += 1;
                if !skip_sed_delimited(&chars, &mut i, delim) {
                    return false;
                }
                while i < chars.len() && matches!(chars[i], 'I' | 'M') {
                    i += 1;
                }
                continue;
            }
            break;
        }
        while i < chars.len() && (chars[i].is_ascii_whitespace() || chars[i] == '!') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let cmd = chars[i];
        i += 1;
        match cmd {
            // Safe zero-argument or simple commands.
            'p' | 'P' | 'd' | 'D' | 'n' | 'N' | 'h' | 'H' | 'g' | 'G' | 'x' | '=' | 'l' | '{'
            | '}' | ';' => {}
            'q' | 'Q' => {
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == ' ') {
                    i += 1;
                }
            }
            ':' | 'b' | 't' | 'T' => {
                // Label name up to separator or end.
                while i < chars.len() && !matches!(chars[i], ';' | '\n' | '}') {
                    i += 1;
                }
            }
            's' => {
                if i >= chars.len() {
                    return false;
                }
                let delim = chars[i];
                if delim.is_ascii_whitespace() || delim == '\\' {
                    return false;
                }
                i += 1;
                if !skip_sed_delimited(&chars, &mut i, delim) {
                    return false;
                }
                if !skip_sed_delimited(&chars, &mut i, delim) {
                    return false;
                }
                // Substitution flags: ONLY allow pure read-only flags (`g`, `i`, `I`, `p`, `m`, `M`, digits).
                // Explicitly rejects `e` (execute) and `w` (write to file)!
                while i < chars.len() && !matches!(chars[i], ';' | '\n' | '}' | '#') {
                    let f = chars[i];
                    if f.is_ascii_whitespace() {
                        i += 1;
                        continue;
                    }
                    if matches!(f, 'g' | 'i' | 'I' | 'p' | 'm' | 'M') || f.is_ascii_digit() {
                        i += 1;
                    } else {
                        return false;
                    }
                }
            }
            'y' => {
                if i >= chars.len() {
                    return false;
                }
                let delim = chars[i];
                if delim.is_ascii_whitespace() || delim == '\\' {
                    return false;
                }
                i += 1;
                if !skip_sed_delimited(&chars, &mut i, delim) {
                    return false;
                }
                if !skip_sed_delimited(&chars, &mut i, delim) {
                    return false;
                }
            }
            // Explicitly forbidden (`e`, `w`, `W`, `r`, `R`) and any unknown command -> fail closed.
            _ => return false,
        }
    }
    true
}

fn skip_sed_delimited(chars: &[char], i: &mut usize, delim: char) -> bool {
    let mut in_bracket = false;
    while *i < chars.len() {
        let ch = chars[*i];
        *i += 1;
        if ch == '\\' {
            if *i < chars.len() {
                *i += 1;
            }
            continue;
        }
        if ch == '[' && !in_bracket {
            in_bracket = true;
            continue;
        }
        if ch == ']' && in_bracket {
            in_bracket = false;
            continue;
        }
        if ch == delim && !in_bracket {
            return true;
        }
    }
    false
}

fn is_readonly_git(args: &[String]) -> bool {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            // Strictly allowlist pre-subcommand options; explicitly FORBID `-c`, `--config-env`,
            // `--exec-path`, `--paginate`, etc. which can execute arbitrary commands.
            "-C" | "--git-dir" | "--work-tree" => {
                if i + 1 >= args.len() {
                    return false;
                }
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
    let Some(sub) = args.get(i).map(String::as_str) else {
        return false;
    };
    let rest = &args[i + 1..];

    // Reject dangerous flags on ALL git subcommands (`--ext-diff`, `--textconv`, `--output`, `-c`, etc.).
    if rest.iter().any(|arg| {
        let a = arg.as_str();
        a == "--ext-diff"
            || a == "--textconv"
            || a == "-c"
            || a.starts_with("-c=")
            || a == "--config-env"
            || a.starts_with("--config-env=")
            || a == "--output"
            || a.starts_with("--output=")
            || a == "--exec"
            || a.starts_with("--exec=")
            || a == "--upload-pack"
            || a.starts_with("--upload-pack=")
    }) {
        return false;
    }

    match sub {
        "status" | "log" | "diff" | "show" | "rev-parse" | "describe" | "shortlog" | "ls-files"
        | "ls-tree" | "blame" | "reflog" | "grep" | "rev-list" | "cat-file" | "name-rev"
        | "--version" => true,
        "branch" => {
            if rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-d" | "-D"
                        | "-m"
                        | "-M"
                        | "-c"
                        | "-C"
                        | "-f"
                        | "--delete"
                        | "--move"
                        | "--copy"
                        | "--set-upstream-to"
                        | "-u"
                        | "--unset-upstream"
                        | "--edit-description"
                ) || a.starts_with("--set-upstream-to=")
            }) {
                return false;
            }
            // Reject creating a branch (`git branch new-branch`) unless `--list`/`-l` is explicit.
            let has_list = rest.iter().any(|a| a == "-l" || a == "--list");
            has_list || rest.iter().all(|a| a.starts_with('-'))
        }
        "tag" => {
            if rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-d" | "--delete" | "-a" | "-s" | "-f" | "-m" | "-u" | "-F" | "-v"
                )
            }) {
                return false;
            }
            let has_list = rest.iter().any(|a| a == "-l" || a == "--list");
            has_list || rest.iter().all(|a| a.starts_with('-'))
        }
        "remote" => {
            rest.is_empty() || (rest.len() == 1 && matches!(rest[0].as_str(), "-v" | "--verbose"))
        }
        "worktree" => rest.first().map(String::as_str) == Some("list"),
        "config" => {
            let has_read = rest
                .iter()
                .any(|a| matches!(a.as_str(), "--get" | "--get-all" | "--list" | "-l"));
            let has_write = rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-e" | "--edit"
                        | "--add"
                        | "--unset"
                        | "--unset-all"
                        | "--replace-all"
                        | "--remove-section"
                        | "--rename-section"
                )
            });
            has_read && !has_write
        }
        _ => false,
    }
}

/// Detects commands that require interactive elevation (`sudo`, UAC, interactive auth)
/// so the UI offers a transparent "Open in Terminal" handoff instead of hanging on hidden stdin.
pub fn needs_terminal_handoff(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower_full = trimmed.to_ascii_lowercase();
    if lower_full.contains("-verb runas") {
        return true;
    }

    // Split by shell control separators (`&&`, `||`, `;`, `|`, `\n`) even without surrounding spaces.
    for seg in split_handoff_segments(trimmed) {
        let tokens = tokenize_shell_segment(&seg).unwrap_or_else(|| {
            seg.split_whitespace()
                .map(|s| s.trim_matches(|c| c == '\'' || c == '"').to_owned())
                .collect()
        });
        if tokens.is_empty() {
            continue;
        }
        let mut idx = 0usize;
        // Skip leading `VAR=val` assignments and benign wrapper commands (`env`, `command`, `nohup`, `time`).
        while idx < tokens.len() {
            let tok = tokens[idx].as_str();
            if tok.contains('=') && !tok.starts_with('-') && !tok.starts_with('/') {
                idx += 1;
                continue;
            }
            let base = tok
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(tok)
                .to_ascii_lowercase();
            if matches!(base.as_str(), "env" | "command" | "nohup" | "time") {
                idx += 1;
                // Skip wrapper flags like `env -i` or `command -p`.
                while idx < tokens.len() && tokens[idx].starts_with('-') {
                    idx += 1;
                }
                continue;
            }
            break;
        }
        if idx >= tokens.len() {
            continue;
        }
        let cmd_base = tokens[idx]
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&tokens[idx])
            .to_ascii_lowercase();
        let rest: Vec<String> = tokens[idx + 1..]
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect();

        if matches!(
            cmd_base.as_str(),
            "sudo" | "doas" | "su" | "runas" | "passwd" | "chsh" | "ssh"
        ) {
            return true;
        }
        if cmd_base == "gh"
            && rest.first().map(String::as_str) == Some("auth")
            && rest.get(1).map(String::as_str) == Some("login")
        {
            return true;
        }
        if cmd_base == "npm"
            && matches!(rest.first().map(String::as_str), Some("login" | "adduser"))
        {
            return true;
        }
        if cmd_base == "docker" && rest.first().map(String::as_str) == Some("login") {
            return true;
        }
        if cmd_base == "brew" && rest.first().map(String::as_str) == Some("doctor") {
            return true;
        }
        if cmd_base == "xcode-select" && rest.iter().any(|a| a == "--install") {
            return true;
        }
    }
    false
}

/// Resilient separator splitter for `needs_terminal_handoff` (never fails open on odd quoting).
fn split_handoff_segments(input: &str) -> Vec<String> {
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
            if matches!(ch, ';' | '\n' | '\r') {
                let s = cur.trim().to_owned();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
                continue;
            }
            if ch == '|' || ch == '&' {
                if chars.peek() == Some(&ch) {
                    let _ = chars.next();
                }
                let s = cur.trim().to_owned();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
                continue;
            }
        }
        cur.push(ch);
    }
    let tail = cur.trim().to_owned();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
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

/// Validates that a path is safe for write/edit operations:
/// - Rejects blocked credential/secret paths and protected OS system directories.
/// - Walks every existing ancestor from root to leaf with `symlink_metadata`, refusing
///   any symlink, Windows reparse point, or `SF_DATALESS` cloud-only placeholder.
/// - Canonicalizes the deepest existing ancestor, appends any not-yet-created suffix, and
///   re-validates against `is_blocked_agent_path` and `is_protected_system_path`.
pub fn validate_write_path(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty(),
        "write denied: target path must not be empty"
    );
    ensure!(
        !path.to_string_lossy().bytes().any(|b| b == 0),
        "write denied: target path contains NUL byte"
    );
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

    let mut cur = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;
    let mut remaining: Vec<std::ffi::OsString> = Vec::new();
    let mut missing_seen = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                cur.push(p.as_os_str());
            }
            Component::RootDir => {
                cur.push(comp.as_os_str());
                deepest_existing = Some(cur.clone());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                bail!(
                    "write denied: refusing unnormalized '..' component in '{}'",
                    path.display()
                );
            }
            Component::Normal(part) => {
                if missing_seen {
                    remaining.push(part.to_os_string());
                    continue;
                }
                cur.push(part);
                match std::fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            bail!(
                                "write denied: refusing to write through symlink '{}'",
                                cur.display()
                            );
                        }
                        if lumen_ai_runtime::host::is_dataless(&meta) {
                            bail!(
                                "write denied: '{}' is a cloud-only placeholder path",
                                cur.display()
                            );
                        }
                        #[cfg(windows)]
                        if lumen_ai_runtime::host::is_windows_reparse_point(
                            std::os::windows::fs::MetadataExt::file_attributes(&meta),
                        ) {
                            bail!(
                                "write denied: refusing to write through reparse point '{}'",
                                cur.display()
                            );
                        }
                        deepest_existing = Some(cur.clone());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        missing_seen = true;
                        remaining.push(part.to_os_string());
                    }
                    Err(err) => {
                        return Err(anyhow::Error::new(err).context(format!(
                            "write denied: failed to inspect ancestor '{}'",
                            cur.display()
                        )));
                    }
                }
            }
        }
    }

    let anchor = match deepest_existing {
        Some(p) => p,
        None => std::env::current_dir()
            .context("write denied: failed to resolve current working directory")?,
    };
    let mut resolved = std::fs::canonicalize(&anchor).with_context(|| {
        format!(
            "write denied: failed to canonicalize existing ancestor '{}'",
            anchor.display()
        )
    })?;
    for part in &remaining {
        resolved.push(part);
    }
    if is_blocked_agent_path(&resolved) {
        bail!(
            "write denied: resolved path '{}' is a protected credential or private Lumen secret path",
            resolved.display()
        );
    }
    if is_protected_system_path(&resolved) {
        bail!(
            "write denied: resolved path '{}' is inside a protected operating system directory",
            resolved.display()
        );
    }
    Ok(())
}

pub fn is_credential_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "auth.json"
            | "auth.json.lock"
            | "auth.lock"
            | "oauth_creds.json"
            | "google_accounts.json"
            | "credentials.json"
            | "credentials.yaml"
            | "credentials.yml"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
    ) || lower.starts_with("mcp-oauth-tokens")
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "pem" | "key" | "p12" | "pfx" | "kdbx"
                )
            })
}

pub fn is_blocked_direct_path(path: &Path) -> bool {
    if is_credential_filename(path) {
        return true;
    }
    for comp in path.components() {
        let Some(seg) = comp.as_os_str().to_str() else {
            continue;
        };
        let lower = seg.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            ".ssh" | ".aws" | ".gnupg" | "keychains" | "db_storage"
        ) {
            return true;
        }
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower == ".env" || lower.starts_with(".env.")
}

pub fn is_blocked_agent_path(path: &Path) -> bool {
    if is_blocked_direct_path(path) {
        return true;
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "provider-keys.json"
                | "mcp_servers.json"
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
            "/etc/sudoers.d",
            "/etc/passwd",
            "/etc/shadow",
            "/private/etc/sudoers",
            "/private/etc/sudoers.d",
            "/private/etc/passwd",
            "/private/etc/shadow",
        ];
        blocked.iter().any(|p| path.starts_with(p))
    }
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy().to_ascii_lowercase();
        let lower = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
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
        self.register_and_wait(run_id, approval_id, cancel, || {})
    }

    /// Registers a pending approval slot BEFORE invoking `on_registered` (e.g. emitting
    /// `AgentEvent::ApprovalRequired`), then blocks until `submit` resolves it or `cancel`
    /// becomes true. This eliminates the race where a fast UI/test thread calls `submit`
    /// immediately after receiving the event before the worker thread enters the wait loop.
    pub fn register_and_wait<F>(
        &self,
        run_id: &str,
        approval_id: &str,
        cancel: &AtomicBool,
        on_registered: F,
    ) -> Option<ResolvedApproval>
    where
        F: FnOnce(),
    {
        let key = (run_id.to_owned(), approval_id.to_owned());
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(key.clone(), PendingSlot { decision: None });
        }

        struct SlotCleanup<'a> {
            state: &'a Mutex<HashMap<(String, String), PendingSlot>>,
            key: (String, String),
            active: bool,
        }
        impl Drop for SlotCleanup<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.remove(&self.key);
                }
            }
        }

        let mut cleanup = SlotCleanup {
            state: &self.state,
            key: key.clone(),
            active: true,
        };
        on_registered();

        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.load(Ordering::Acquire) {
                guard.remove(&key);
                cleanup.active = false;
                return None;
            }
            if let Some(slot) = guard.get(&key)
                && let Some(dec) = slot.decision.clone()
            {
                guard.remove(&key);
                cleanup.active = false;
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

#[cfg(test)]
mod approval_broker_tests {
    use super::*;

    #[test]
    fn session_approval_state_for_run_enforces_ask_for_launcher_quick() {
        for requested in [
            ApprovalPolicy::Ask,
            ApprovalPolicy::AutoSafe,
            ApprovalPolicy::AutoAll,
        ] {
            assert_eq!(
                effective_policy_for_run(AgentRunMode::LauncherQuick, requested),
                ApprovalPolicy::Ask
            );
            let mut quick = SessionApprovalState::for_run(AgentRunMode::LauncherQuick, requested);
            assert_eq!(quick.policy, ApprovalPolicy::Ask);
            assert!(!quick.requires_approval(RiskLevel::L0, false));
            assert!(quick.requires_approval(RiskLevel::L1, false));
            assert!(quick.requires_approval(RiskLevel::L2, false));
            assert!(quick.requires_approval(RiskLevel::L2, true));

            // Granting AllowSession on L1 unlocks subsequent L1 writes without disabling L2 or handoff.
            quick.grant_session(RiskLevel::L1);
            assert!(!quick.requires_approval(RiskLevel::L1, false));
            assert!(quick.requires_approval(RiskLevel::L2, false));
            assert!(quick.requires_approval(RiskLevel::L2, true));
        }

        // WorkspaceAgent preserves the configured policy verbatim.
        assert_eq!(
            effective_policy_for_run(AgentRunMode::WorkspaceAgent, ApprovalPolicy::Ask),
            ApprovalPolicy::Ask
        );
        assert_eq!(
            effective_policy_for_run(AgentRunMode::WorkspaceAgent, ApprovalPolicy::AutoSafe),
            ApprovalPolicy::AutoSafe
        );
        assert_eq!(
            effective_policy_for_run(AgentRunMode::WorkspaceAgent, ApprovalPolicy::AutoAll),
            ApprovalPolicy::AutoAll
        );

        let ws_auto_safe =
            SessionApprovalState::for_run(AgentRunMode::WorkspaceAgent, ApprovalPolicy::AutoSafe);
        assert!(!ws_auto_safe.requires_approval(RiskLevel::L1, false));
        assert!(ws_auto_safe.requires_approval(RiskLevel::L2, false));

        let ws_auto_all =
            SessionApprovalState::for_run(AgentRunMode::WorkspaceAgent, ApprovalPolicy::AutoAll);
        assert!(!ws_auto_all.requires_approval(RiskLevel::L1, false));
        assert!(!ws_auto_all.requires_approval(RiskLevel::L2, false));
        assert!(ws_auto_all.requires_approval(RiskLevel::L2, true));
    }

    #[test]
    fn approval_broker_register_and_wait_handles_immediate_submit_before_wait() {
        let broker = ApprovalBroker::new();
        let cancel = AtomicBool::new(false);
        let resolved = broker.register_and_wait("run-1", "appr-1", &cancel, || {
            assert!(
                broker.submit(
                    "run-1",
                    "appr-1",
                    ApprovalDecisionKind::AllowSession,
                    Some("instant".to_owned()),
                ),
                "slot must already exist before emitting ApprovalRequired"
            );
        });
        let dec = resolved.expect("must return immediately resolved approval");
        assert_eq!(dec.decision, ApprovalDecisionKind::AllowSession);
        assert_eq!(dec.note.as_deref(), Some("instant"));
    }

    #[test]
    fn readonly_shell_blocks_powershell_zsh_process_sub_globs_sort_output_and_uniq_two_args() {
        let bypass_cases = [
            "echo (Remove-Item -Recurse -Force foo)",
            "echo ([IO.File]::WriteAllText('pwn','1'))",
            "cat =(touch /tmp/pwn)",
            "sort -o out in",
            "sort --output=out in",
            "sort --output out in",
            "sort -uo out in",
            "uniq in out",
            "uniq -c in out",
            "uniq -f 1 in out",
            "uniq - out",
            "cat ~/.ssh/id_*",
            "cat $HOME/.ssh/id_ed25519",
            "cat \"$HOME/.ssh/id_ed25519\"",
            "ls *.rs",
            "cat file?.txt",
            "cat file[0-9].txt",
            "cat ~/notes.txt",
            "/tmp/evil/git status",
            "awk 'BEGIN { system (\"touch /tmp/pwn\") }'",
            "awk '{print $1}' Cargo.toml",
            "sysctl -w kern.maxfiles=100",
            "sysctl -W kern.maxfiles",
            "sysctl kern.maxfiles=100",
            "sysctl -qw kern.maxfiles",
            "grep -f/Users/alice/.ssh/id_ed25519 foo.txt",
            "rg -f~/.aws/credentials foo",
            "rg '-f~/.aws/credentials' foo",
            "grep -f.env foo.txt",
        ];
        for cmd in bypass_cases {
            assert!(
                !is_readonly_shell_command_for_platform(cmd, false),
                "Unix must reject L0 for: {cmd}"
            );
            assert!(
                !is_readonly_shell_command_for_platform(cmd, true),
                "Windows must reject L0 for: {cmd}"
            );
            assert!(
                parse_direct_readonly_command(cmd).is_none(),
                "direct parser must reject: {cmd}"
            );
        }

        // Direct single-segment read-only binaries bypass the shell interpreter and stay L0 on both OSes.
        let direct = parse_direct_readonly_command("git -C /tmp/repo log --oneline -5")
            .expect("safe single-segment git command must parse for direct exec");
        assert_eq!(direct.program, "git");
        assert_eq!(
            direct.args,
            vec!["-C", "/tmp/repo", "log", "--oneline", "-5"]
        );
        assert!(is_readonly_shell_command_for_platform(
            "git status -s",
            true
        ));
        assert!(is_readonly_shell_command_for_platform(
            "rg -n 'TODO|FIXME' src",
            true
        ));
        assert!(is_readonly_shell_command_for_platform(
            "sort -u Cargo.toml",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "uniq -c Cargo.toml",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "sysctl -n hw.ncpu",
            false
        ));

        // Shell-channel commands (pipelines, &&, ||, PowerShell builtins) MUST stay L2 on Windows.
        assert!(!is_readonly_shell_command_for_platform(
            "cd /repo && git status",
            true
        ));
        assert!(!is_readonly_shell_command_for_platform(
            "ls -la | head -n 10",
            true
        ));
        assert!(!is_readonly_shell_command_for_platform("echo hello", true));
        // On Unix, benign pipelines without forbidden expansion syntax remain L0.
        assert!(is_readonly_shell_command_for_platform(
            "cd /repo && git status",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "ls -la | head -n 10",
            false
        ));

        // Unbounded full-home/root `find` stays L2 (prevents 30s timeout & CloudStorage walks),
        // while project-scoped or shallow `-maxdepth <= 2` `find` stays L0.
        assert!(!is_readonly_shell_command_for_platform(
            r#"find /Users/chenmin -type f \( -iname "*成都*" \) -newermt "2026-12-28 00:00:00" 2>/dev/null"#,
            false
        ));
        assert!(!is_readonly_shell_command_for_platform(
            "find ~ -name '*.pdf'",
            false
        ));
        assert!(!is_readonly_shell_command_for_platform(
            "find / -name foo",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "find /Users/chenmin -maxdepth 1 -type d",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "find /Users/chenmin/dev/projects/Lumen -name '*.rs'",
            false
        ));
        assert!(is_readonly_shell_command_for_platform(
            "find src -name '*.rs'",
            false
        ));
    }
}
