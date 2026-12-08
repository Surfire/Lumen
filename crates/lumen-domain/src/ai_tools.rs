//! Unified cross-platform AI coding tool catalog metadata and safe command builders
//! shared between macOS (`app/LauncherAITools.swift`) and Windows (`windows/src/ai_tools.rs`).

use crate::crypto::base64_encode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Category of an AI coding tool entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiToolCategory {
    /// Desktop IDE/editor that natively accepts a workspace folder argument/open-file event.
    DesktopWorkspaceApp,
    /// Desktop AI client that does not accept folder open-file events (copy path + activate).
    DesktopAppCopyPath,
    /// Interactive CLI or local web tool launched in a terminal inside the target directory.
    Cli,
}

/// Static cross-platform discovery metadata for a desktop AI tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DesktopAiToolSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub copies_path_instead_of_open_files: bool,
    pub macos_bundle_ids: &'static [&'static str],
    pub macos_fallback_app_names: &'static [&'static str],
    pub windows_relative_executables: &'static [&'static str],
    pub windows_path_fallbacks: &'static [&'static str],
}

impl DesktopAiToolSpec {
    pub const fn category(&self) -> AiToolCategory {
        if self.copies_path_instead_of_open_files {
            AiToolCategory::DesktopAppCopyPath
        } else {
            AiToolCategory::DesktopWorkspaceApp
        }
    }
}

/// Static cross-platform discovery metadata for an interactive AI CLI tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CliAiToolSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub unix_binary_names: &'static [&'static str],
    pub windows_binary_names: &'static [&'static str],
    pub arguments: &'static [&'static str],
}

/// Canonical desktop AI tools supported identically across macOS and Windows.
pub const DESKTOP_TOOL_CATALOG: &[DesktopAiToolSpec] = &[
    DesktopAiToolSpec {
        id: "antigravity-app",
        display_name: "Antigravity",
        copies_path_instead_of_open_files: true,
        macos_bundle_ids: &["com.google.antigravity"],
        macos_fallback_app_names: &["Antigravity.app"],
        windows_relative_executables: &[
            r"Programs\Antigravity\Antigravity.exe",
            r"Antigravity\Antigravity.exe",
        ],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "dsh-app",
        display_name: "DeepSeek Harness (DSH)",
        copies_path_instead_of_open_files: true,
        macos_bundle_ids: &["com.deepseek.dsh"],
        macos_fallback_app_names: &["DeepSeek Harness.app"],
        windows_relative_executables: &[
            r"Programs\DeepSeek Harness\DeepSeek Harness.exe",
            r"DeepSeek Harness\DeepSeek Harness.exe",
        ],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "claude-app",
        display_name: "Claude",
        copies_path_instead_of_open_files: true,
        macos_bundle_ids: &["com.anthropic.claudefordesktop"],
        macos_fallback_app_names: &["Claude.app"],
        windows_relative_executables: &[
            r"AnthropicClaude\claude.exe",
            r"Programs\Claude\Claude.exe",
        ],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "codex-app",
        display_name: "Codex",
        copies_path_instead_of_open_files: false,
        macos_bundle_ids: &["com.openai.codex"],
        macos_fallback_app_names: &["Codex.app"],
        windows_relative_executables: &[r"Programs\Codex\Codex.exe", r"Codex\Codex.exe"],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "cursor-app",
        display_name: "Cursor",
        copies_path_instead_of_open_files: false,
        macos_bundle_ids: &["com.todesktop.230313mzl4w4u92"],
        macos_fallback_app_names: &["Cursor.app"],
        windows_relative_executables: &[r"Programs\cursor\Cursor.exe", r"cursor\Cursor.exe"],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "vscode-app",
        display_name: "VS Code",
        copies_path_instead_of_open_files: false,
        macos_bundle_ids: &["com.microsoft.VSCode"],
        macos_fallback_app_names: &["Visual Studio Code.app"],
        windows_relative_executables: &[
            r"Programs\Microsoft VS Code\Code.exe",
            r"Microsoft VS Code\Code.exe",
        ],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "windsurf-app",
        display_name: "Windsurf",
        copies_path_instead_of_open_files: false,
        macos_bundle_ids: &["com.exafunction.windsurf"],
        macos_fallback_app_names: &["Windsurf.app"],
        windows_relative_executables: &[
            r"Programs\Windsurf\Windsurf.exe",
            r"Windsurf\Windsurf.exe",
        ],
        windows_path_fallbacks: &[],
    },
    DesktopAiToolSpec {
        id: "zed-app",
        display_name: "Zed",
        copies_path_instead_of_open_files: false,
        macos_bundle_ids: &["dev.zed.Zed"],
        macos_fallback_app_names: &["Zed.app"],
        windows_relative_executables: &[r"Programs\Zed\Zed.exe", r"Zed\Zed.exe"],
        windows_path_fallbacks: &["zed.exe", "zed.cmd"],
    },
];

/// Canonical CLI AI tools supported identically across macOS and Windows.
pub const CLI_TOOL_CATALOG: &[CliAiToolSpec] = &[
    CliAiToolSpec {
        id: "antigravity-cli",
        display_name: "Antigravity CLI (agy)",
        unix_binary_names: &["agy"],
        windows_binary_names: &["agy.exe", "agy.cmd", "agy.bat"],
        arguments: &[],
    },
    CliAiToolSpec {
        id: "claude-cli",
        display_name: "Claude Code (claude)",
        unix_binary_names: &["claude"],
        windows_binary_names: &["claude.exe", "claude.cmd", "claude.bat"],
        arguments: &[],
    },
    CliAiToolSpec {
        id: "codex-cli",
        display_name: "Codex CLI (codex)",
        unix_binary_names: &["codex"],
        windows_binary_names: &["codex.exe", "codex.cmd", "codex.bat"],
        arguments: &[],
    },
    CliAiToolSpec {
        id: "dsh-web",
        display_name: "DSH Web (dsh web)",
        unix_binary_names: &["dsh"],
        windows_binary_names: &["dsh.exe", "dsh.cmd", "dsh.bat"],
        arguments: &["web"],
    },
    CliAiToolSpec {
        id: "dsh-cli",
        display_name: "DSH CLI (dsh tui)",
        unix_binary_names: &["dsh"],
        windows_binary_names: &["dsh.exe", "dsh.cmd", "dsh.bat"],
        arguments: &["tui"],
    },
];

/// Looks up a desktop tool spec by stable ID.
pub fn find_desktop_tool(id: &str) -> Option<&'static DesktopAiToolSpec> {
    DESKTOP_TOOL_CATALOG.iter().find(|spec| spec.id == id)
}

/// Looks up a CLI tool spec by stable ID.
pub fn find_cli_tool(id: &str) -> Option<&'static CliAiToolSpec> {
    CLI_TOOL_CATALOG.iter().find(|spec| spec.id == id)
}

/// Returns the display name if desktop tool `tool_id` requires copying the project folder
/// path to the clipboard before activating the app.
pub fn desktop_tool_copies_path(tool_id: &str) -> Option<&'static str> {
    find_desktop_tool(tool_id)
        .filter(|spec| spec.copies_path_instead_of_open_files)
        .map(|spec| spec.display_name)
}

/// Resolves a target project directory: directories map to themselves; regular files map to parent.
pub fn target_directory(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Strict POSIX single-quote escaping; safe against spaces, CJK, quotes, `$()`, and backticks.
pub fn posix_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Builds a self-cleaning macOS/POSIX login zsh launcher script that enters `directory`
/// and `exec`s `executable` with `arguments`.
pub fn build_posix_launch_script(directory: &str, executable: &str, arguments: &[&str]) -> String {
    let dir_arg = posix_single_quoted(directory);
    let exe_arg = posix_single_quoted(executable);
    let exec_line = if arguments.is_empty() {
        format!("exec {exe_arg}")
    } else {
        let extra = arguments
            .iter()
            .map(|a| posix_single_quoted(a))
            .collect::<Vec<_>>()
            .join(" ");
        format!("exec {exe_arg} {extra}")
    };
    format!(
        "#!/bin/zsh -l\nrm -f -- \"$0\"\nexport PATH=\"/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$HOME/.cargo/bin:$PATH\"\ncd {dir_arg} || exit 1\n{exec_line}\n"
    )
}

/// Strict PowerShell single-quote escaping (`'` -> `''`).
pub fn ps_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Builds a PowerShell command string that enters `directory` and runs `executable` with `arguments`.
pub fn build_powershell_command(directory: &str, executable: &str, arguments: &[&str]) -> String {
    let dir_q = ps_single_quoted(directory);
    let exe_q = ps_single_quoted(executable);
    if arguments.is_empty() {
        format!("Set-Location -LiteralPath {dir_q}; & {exe_q}")
    } else {
        let joined = arguments
            .iter()
            .map(|a| ps_single_quoted(a))
            .collect::<Vec<_>>()
            .join(" ");
        format!("Set-Location -LiteralPath {dir_q}; & {exe_q} {joined}")
    }
}

/// Encodes a PowerShell command string as UTF-16LE Base64 for `-EncodedCommand`
/// (eliminating `;` splitting in `wt.exe` and shell injection).
pub fn encode_powershell_utf16le_base64(command: &str) -> String {
    let mut utf16_bytes = Vec::with_capacity(command.len() * 2);
    for unit in command.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&utf16_bytes)
}

/// Builds a ready-to-pass PowerShell `-EncodedCommand` payload.
pub fn build_encoded_powershell_command(
    directory: &str,
    executable: &str,
    arguments: &[&str],
) -> String {
    let cmd = build_powershell_command(directory, executable, arguments);
    encode_powershell_utf16le_base64(&cmd)
}
