//! `system_inspect` tool (L0 ReadOnly): structured local environment, package manager,
//! and developer toolchain probe without invoking arbitrary shell commands.

use crate::agent::policy::user_home_dir;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn execute_system_inspect(workspace_dir: Option<&Path>, args: &Value) -> Result<String> {
    let extra_tools: Vec<String> = args
        .get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 32
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                })
                .take(8)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let default_tools: &[(&str, &[&str])] = if cfg!(windows) {
        &[
            ("winget", &["--version"]),
            ("scoop", &["--version"]),
            ("choco", &["--version"]),
            ("git", &["--version"]),
            ("python", &["--version"]),
            ("uv", &["--version"]),
            ("node", &["--version"]),
            ("npm", &["--version"]),
            ("cargo", &["--version"]),
            ("pwsh", &["--version"]),
        ]
    } else {
        &[
            ("brew", &["--version"]),
            ("git", &["--version"]),
            ("python3", &["--version"]),
            ("uv", &["--version"]),
            ("node", &["--version"]),
            ("npm", &["--version"]),
            ("pnpm", &["--version"]),
            ("cargo", &["--version"]),
            ("rustc", &["--version"]),
            ("docker", &["--version"]),
        ]
    };

    let mut installed = serde_json::Map::new();
    for (bin, probe_args) in default_tools {
        if let Some(ver) = probe_binary(bin, probe_args) {
            installed.insert((*bin).to_owned(), Value::String(ver));
        } else {
            installed.insert((*bin).to_owned(), Value::Null);
        }
    }
    for bin in &extra_tools {
        if !installed.contains_key(bin) {
            let val = probe_binary(bin, &["--version"])
                .map(Value::String)
                .unwrap_or(Value::Null);
            installed.insert(bin.clone(), val);
        }
    }

    let home = user_home_dir().map(|p| p.to_string_lossy().into_owned());
    let shell = if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".to_owned())
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned())
    };
    let proxy_configured = [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));

    let report = json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "memory_gib": crate::effective_memory_gib(),
        "shell": shell,
        "home_dir": home,
        "workspace_dir": workspace_dir.map(|p| p.to_string_lossy().into_owned()),
        "proxy_env_configured": proxy_configured,
        "tools": installed,
    });
    Ok(serde_json::to_string_pretty(&report)?)
}

fn probe_binary(bin: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Ensure common macOS Homebrew paths are discoverable when launched from GUI .app bundle.
    #[cfg(target_os = "macos")]
    {
        let existing = std::env::var("PATH").unwrap_or_default();
        let augmented = if existing.contains("/opt/homebrew/bin") {
            existing
        } else {
            format!("/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:{existing}")
        };
        cmd.env("PATH", augmented);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout)
    } else {
        String::from_utf8_lossy(&out.stderr)
    };
    text.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(120).collect())
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tools": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional list of additional CLI tool names to probe with --version (max 8)."
            }
        }
    })
}
