//! Tool registry for Lumen's Pi-style Rust agent (7 core + 2 personal tools + optional MCP tools).

pub mod fs;
pub mod mcp;
pub mod personal;
pub mod search;
pub mod system;
pub use lumen_agent::web;

use crate::agent::{
    policy::is_allowed_headless_readonly_tool,
    provider::ToolSchema,
    types::{AgentRunMode, WebSearchConfig},
};
use serde_json::json;

pub fn all_tool_schemas() -> Vec<ToolSchema> {
    vec![
        ToolSchema {
            name: "lumen_search".to_owned(),
            description: "Instant (~20ms) indexed search across the user's local and cloud-metadata files by filename, pinyin, full-text, quantized semantic vectors, or local image index (read-only, zero cloud download). Returns modified timestamps and sizes, and natively supports date filters (time:24h, time:today, time:7d, time:YYYY-MM-DD..YYYY-MM-DD) and sorting (time:desc, size:desc). Always use this instead of shell find/mdfind/Get-ChildItem for locating or counting files.".to_owned(),
            parameters: search::schema(),
        },
        ToolSchema {
            name: "read_file".to_owned(),
            description: "Safely read a local resident text, code, Office (.docx/.xlsx/.pptx), RTF, PDF (with line/page selection and scanned PDF fallback), or local image (multimodal). Skips cloud-only placeholders and blocks credential files.".to_owned(),
            parameters: fs::read_file_schema(),
        },
        ToolSchema {
            name: "list_dir".to_owned(),
            description: "List files and subdirectories in a local directory without following symlinks or downloading cloud-only placeholders.".to_owned(),
            parameters: fs::list_dir_schema(),
        },
        ToolSchema {
            name: "system_inspect".to_owned(),
            description: "Inspect local OS, architecture, shell, proxy status, and installed package managers / developer tools (brew, winget, git, python3, uv, node, cargo, etc.) read-only.".to_owned(),
            parameters: system::schema(),
        },
        ToolSchema {
            name: "write_file".to_owned(),
            description: "Create a new UTF-8 file or overwrite an existing local file (requires user approval with diff preview; backs up existing files automatically).".to_owned(),
            parameters: fs::write_file_schema(),
        },
        ToolSchema {
            name: "edit_file".to_owned(),
            description: "Apply a surgical single-hunk or atomic multi-hunk (`edits`) exact search-and-replace edit to an existing UTF-8 text, code, or config file (requires user approval with diff preview; backs up original automatically).".to_owned(),
            parameters: fs::edit_file_schema(),
        },
        ToolSchema {
            name: "run_shell".to_owned(),
            description: "Run a local shell command (zsh on macOS, PowerShell on Windows) to execute code, tests, scripts, or install/configure software (requires explicit user approval). Prefer non-interactive flags for package installs. NEVER use run_shell (`find`, `mdfind`, `ls -R`, `Get-ChildItem -Recurse`) to scan home/user directories or run a redundant fallback `find` in parallel with `lumen_search`—`lumen_search` already covers the index in ~20ms without touching cloud storage.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command line to execute." },
                    "cwd": { "type": "string", "description": "Optional working directory (defaults to session workspace or home)." },
                    "timeout_secs": { "type": "integer", "minimum": 5, "maximum": 600, "description": "Optional timeout in seconds (default 30s; 300s auto-suggested for package installs)." }
                },
                "required": ["command"]
            }),
        },
        ToolSchema {
            name: "update_memory".to_owned(),
            description: "Propose a durable update to the user's editable personal MEMORY.md file (preferences, environment setup, conventions). Requires user approval.".to_owned(),
            parameters: personal::update_memory_schema(),
        },
        ToolSchema {
            name: "save_workflow".to_owned(),
            description: "Save a proven multi-step procedure as a reusable Markdown skill or export a deterministic script into Lumen's native script commands. Requires user approval.".to_owned(),
            parameters: personal::save_workflow_schema(),
        },
    ]
}

/// Builds the active tool schema list for `mode` and optional `web_cfg`.
///
/// - `web_search` is exposed ONLY when `web_cfg.enabled && !web_cfg.provider.trim().is_empty()`.
/// - `web_fetch` is exposed ONLY when `web_cfg.enabled || web_cfg.allow_web_fetch`.
/// - `HeadlessReadonly` hard-filters schemas through [`is_allowed_headless_readonly_tool`],
///   stripping `run_shell` and all L1/L2 tools.
pub fn tool_schemas_for_run(
    mode: AgentRunMode,
    web_cfg: Option<&WebSearchConfig>,
) -> Vec<ToolSchema> {
    let mut schemas = all_tool_schemas();
    if web_cfg.is_some_and(WebSearchConfig::search_enabled) {
        schemas.push(ToolSchema {
            name: "web_search".to_owned(),
            description: "Search the public web using the user's configured search API (read-only). Use for external documentation, release notes, or current web facts not present in local files.".to_owned(),
            parameters: web::web_search_schema(),
        });
    }
    if web_cfg.is_some_and(WebSearchConfig::fetch_enabled) {
        schemas.push(ToolSchema {
            name: "web_fetch".to_owned(),
            description: "Fetch a public http:// or https:// web page and extract clean readable Markdown/text (read-only; blocks loopback, private LAN, and cloud metadata IPs).".to_owned(),
            parameters: web::web_fetch_schema(),
        });
    }
    if mode == AgentRunMode::HeadlessReadonly {
        schemas.retain(|s| is_allowed_headless_readonly_tool(&s.name, web_cfg));
    }
    schemas
}
