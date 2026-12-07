//! Lazy discovery and directory launch helpers for AI coding tools (desktop & CLI).
//!
//! Mirrors macOS `app/LauncherAITools.swift`: never called on the search hot path;
//! invoked only when building context menus or executing an explicit `open_in_ai:*` action.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiToolKind {
    DesktopApp {
        executable: PathBuf,
        copies_path_instead_of_open_files: bool,
    },
    Cli {
        executable: PathBuf,
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiTool {
    pub id: String,
    pub display_name: String,
    pub kind: AiToolKind,
}

struct DesktopSpec {
    id: &'static str,
    display_name: &'static str,
    relative_candidates: &'static [&'static str],
    fallback_path_binaries: &'static [&'static str],
    copies_path_instead_of_open_files: bool,
}

struct CliSpec {
    id: &'static str,
    display_name: &'static str,
    binary_names: &'static [&'static str],
    args: &'static [&'static str],
}

const DESKTOP_SPECS: &[DesktopSpec] = &[
    DesktopSpec {
        id: "antigravity-app",
        display_name: "Antigravity",
        relative_candidates: &[
            r"Programs\Antigravity\Antigravity.exe",
            r"Antigravity\Antigravity.exe",
        ],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: true,
    },
    DesktopSpec {
        id: "claude-app",
        display_name: "Claude",
        relative_candidates: &[r"AnthropicClaude\claude.exe", r"Programs\Claude\Claude.exe"],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: true,
    },
    DesktopSpec {
        id: "codex-app",
        display_name: "Codex",
        relative_candidates: &[r"Programs\Codex\Codex.exe", r"Codex\Codex.exe"],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: false,
    },
    DesktopSpec {
        id: "dsh-app",
        display_name: "DeepSeek Harness (DSH)",
        relative_candidates: &[
            r"Programs\DeepSeek Harness\DeepSeek Harness.exe",
            r"DeepSeek Harness\DeepSeek Harness.exe",
        ],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: true,
    },
    DesktopSpec {
        id: "cursor-app",
        display_name: "Cursor",
        relative_candidates: &[r"Programs\cursor\Cursor.exe", r"cursor\Cursor.exe"],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: false,
    },
    DesktopSpec {
        id: "vscode-app",
        display_name: "VS Code",
        relative_candidates: &[
            r"Programs\Microsoft VS Code\Code.exe",
            r"Microsoft VS Code\Code.exe",
        ],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: false,
    },
    DesktopSpec {
        id: "windsurf-app",
        display_name: "Windsurf",
        relative_candidates: &[r"Programs\Windsurf\Windsurf.exe", r"Windsurf\Windsurf.exe"],
        fallback_path_binaries: &[],
        copies_path_instead_of_open_files: false,
    },
    DesktopSpec {
        id: "zed-app",
        display_name: "Zed",
        relative_candidates: &[r"Programs\Zed\Zed.exe", r"Zed\Zed.exe"],
        fallback_path_binaries: &["zed.exe", "zed.cmd"],
        copies_path_instead_of_open_files: false,
    },
];

const CLI_SPECS: &[CliSpec] = &[
    CliSpec {
        id: "antigravity-cli",
        display_name: "Antigravity CLI (agy)",
        binary_names: &["agy.exe", "agy.cmd", "agy.bat"],
        args: &[],
    },
    CliSpec {
        id: "claude-cli",
        display_name: "Claude Code (claude)",
        binary_names: &["claude.exe", "claude.cmd", "claude.bat"],
        args: &[],
    },
    CliSpec {
        id: "codex-cli",
        display_name: "Codex CLI (codex)",
        binary_names: &["codex.exe", "codex.cmd", "codex.bat"],
        args: &[],
    },
    CliSpec {
        id: "dsh-web",
        display_name: "DSH Web (dsh web)",
        binary_names: &["dsh.exe", "dsh.cmd", "dsh.bat"],
        args: &["web"],
    },
    CliSpec {
        id: "dsh-cli",
        display_name: "DSH CLI (dsh tui)",
        binary_names: &["dsh.exe", "dsh.cmd", "dsh.bat"],
        args: &["tui"],
    },
];

/// Discover installed AI desktop apps and CLIs using standard Windows install roots and `PATH`.
pub fn discover_installed() -> Vec<AiTool> {
    let mut app_roots = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                app_roots.push(PathBuf::from(trimmed));
            }
        }
    }
    let path_dirs = collect_path_dirs(std::env::var_os("PATH").as_deref());
    discover_in_roots(&app_roots, &path_dirs)
}

pub fn discover_in_roots(app_roots: &[PathBuf], path_dirs: &[PathBuf]) -> Vec<AiTool> {
    let mut tools = Vec::new();

    for spec in DESKTOP_SPECS {
        if let Some(exe) = find_desktop_exe(spec, app_roots)
            .or_else(|| find_cli_exe(spec.fallback_path_binaries, path_dirs))
        {
            tools.push(AiTool {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                kind: AiToolKind::DesktopApp {
                    executable: exe,
                    copies_path_instead_of_open_files: spec.copies_path_instead_of_open_files,
                },
            });
        }
    }

    for spec in CLI_SPECS {
        if let Some(exe) = find_cli_exe(spec.binary_names, path_dirs) {
            tools.push(AiTool {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                kind: AiToolKind::Cli {
                    executable: exe,
                    args: spec.args.iter().map(|s| (*s).to_string()).collect(),
                },
            });
        }
    }

    tools
}

fn collect_path_dirs(path_env: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut dirs = Vec::new();
    if let Some(raw) = path_env {
        for dir in std::env::split_paths(raw) {
            if !dir.as_os_str().is_empty() && seen.insert(dir.clone()) {
                dirs.push(dir);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            for rel in [r".local\bin", r".cargo\bin", r"AppData\Roaming\npm"] {
                let candidate = PathBuf::from(trimmed).join(rel);
                if seen.insert(candidate.clone()) {
                    dirs.push(candidate);
                }
            }
        }
    }
    dirs
}

fn find_desktop_exe(spec: &DesktopSpec, app_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in app_roots {
        for rel in spec.relative_candidates {
            let normalized_rel = rel.replace('\\', std::path::MAIN_SEPARATOR_STR);
            let candidate = root.join(normalized_rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_cli_exe(names: &[&str], path_dirs: &[PathBuf]) -> Option<PathBuf> {
    for name in names {
        for dir in path_dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolve the target project directory: directories map to themselves; regular files map to their parent.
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

/// Strict PowerShell single-quote escaping (`'` -> `''`).
pub fn ps_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Build the PowerShell command line that enters `dir` and launches `executable` with `args`.
pub fn build_powershell_command(dir: &Path, executable: &Path, args: &[String]) -> String {
    let dir_q = ps_single_quoted(&dir.to_string_lossy());
    let exe_q = ps_single_quoted(&executable.to_string_lossy());
    if args.is_empty() {
        format!("Set-Location -LiteralPath {dir_q}; & {exe_q}")
    } else {
        let joined_args = args
            .iter()
            .map(|a| ps_single_quoted(a))
            .collect::<Vec<_>>()
            .join(" ");
        format!("Set-Location -LiteralPath {dir_q}; & {exe_q} {joined_args}")
    }
}

/// Returns whether desktop tool `id` requires copying the project folder path to the clipboard
/// before activating the desktop app (mirrors macOS `desktopAppCopyPath`).
pub fn desktop_tool_copies_path(tool_id: &str) -> Option<&'static str> {
    DESKTOP_SPECS
        .iter()
        .find(|spec| spec.id == tool_id && spec.copies_path_instead_of_open_files)
        .map(|spec| spec.display_name)
}

/// Encodes a PowerShell command string as UTF-16LE Base64 for `-EncodedCommand`.
/// Avoids Windows Terminal (`wt.exe`) splitting on `;` and eliminates shell quote/variable injection.
pub fn encode_powershell_command_utf16le_base64(command: &str) -> String {
    let mut utf16_bytes = Vec::with_capacity(command.len() * 2);
    for unit in command.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    crate::apps::base64_encode(&utf16_bytes)
}

/// Builds a `-EncodedCommand` payload that enters `dir` and launches `executable` with `args`.
pub fn build_encoded_powershell_command(dir: &Path, executable: &Path, args: &[String]) -> String {
    let cmd = build_powershell_command(dir, executable, args);
    encode_powershell_command_utf16le_base64(&cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_finds_desktop_and_cli_tools_in_custom_roots() {
        let root = std::env::temp_dir().join(format!("lumen-ai-tools-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app_root = root.join("LocalAppData");
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(app_root.join("Programs").join("Antigravity")).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(
            app_root
                .join("Programs")
                .join("Antigravity")
                .join("Antigravity.exe"),
            b"stub",
        )
        .unwrap();
        std::fs::write(bin_dir.join("claude.cmd"), b"@echo off\n").unwrap();
        std::fs::write(bin_dir.join("dsh.exe"), b"stub").unwrap();

        let tools = discover_in_roots(&[app_root], &[bin_dir]);
        let ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["antigravity-app", "claude-cli", "dsh-web", "dsh-cli"]
        );
        if let AiToolKind::Cli { args, .. } = &tools[3].kind {
            assert_eq!(args, &vec!["tui".to_string()]);
        } else {
            panic!("expected dsh-cli to be Cli kind");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn powershell_quoting_escapes_single_quotes_and_spaces() {
        let cmd = build_powershell_command(
            Path::new(r"C:\Users\alice\项目'A $env:PATH"),
            Path::new(r"C:\Tools\dsh.exe"),
            &["tui".to_string()],
        );
        assert_eq!(
            cmd,
            r"Set-Location -LiteralPath 'C:\Users\alice\项目''A $env:PATH'; & 'C:\Tools\dsh.exe' 'tui'"
        );

        // EncodedCommand payload must contain zero `;`, quotes, or whitespace (safe for `wt.exe`).
        let encoded = build_encoded_powershell_command(
            Path::new(r"C:\Users\alice\项目'A $env:PATH"),
            Path::new(r"C:\Tools\dsh.exe"),
            &["tui".to_string()],
        );
        assert!(!encoded.is_empty());
        assert!(!encoded.contains(';'));
        assert!(!encoded.contains('"'));
        assert!(!encoded.contains('\''));
        assert!(!encoded.chars().any(char::is_whitespace));
        assert_eq!(
            desktop_tool_copies_path("antigravity-app"),
            Some("Antigravity")
        );
        assert_eq!(desktop_tool_copies_path("claude-app"), Some("Claude"));
        assert_eq!(desktop_tool_copies_path("vscode-app"), None);
    }

    #[test]
    fn target_directory_resolves_file_to_parent() {
        let root = std::env::temp_dir().join(format!("lumen-ai-tools-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("README.md");
        std::fs::write(&file, b"hi").unwrap();

        assert_eq!(target_directory(&root).as_deref(), Some(root.as_path()));
        assert_eq!(target_directory(&file).as_deref(), Some(root.as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_detects_zed_in_app_roots_and_path_fallback() {
        let root = std::env::temp_dir().join(format!("lumen-ai-tools-zed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app_root = root.join("LocalAppData");
        let path_dir = root.join("bin");
        std::fs::create_dir_all(app_root.join("Programs").join("Zed")).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();
        std::fs::write(
            app_root.join("Programs").join("Zed").join("Zed.exe"),
            b"stub",
        )
        .unwrap();

        let tools_app = discover_in_roots(&[app_root], &[]);
        let zed_app = tools_app
            .iter()
            .find(|t| t.id == "zed-app")
            .expect("zed-app discovered in Programs\\Zed");
        assert_eq!(zed_app.display_name, "Zed");
        assert!(matches!(
            zed_app.kind,
            AiToolKind::DesktopApp {
                copies_path_instead_of_open_files: false,
                ..
            }
        ));
        assert_eq!(desktop_tool_copies_path("zed-app"), None);

        std::fs::write(path_dir.join("zed.cmd"), b"@echo off\n").unwrap();
        let tools_path = discover_in_roots(&[], &[path_dir]);
        assert!(tools_path.iter().any(|t| {
            t.id == "zed-app"
                && t.display_name == "Zed"
                && matches!(
                    t.kind,
                    AiToolKind::DesktopApp {
                        copies_path_instead_of_open_files: false,
                        ..
                    }
                )
        }));

        let _ = std::fs::remove_dir_all(&root);
    }
}
