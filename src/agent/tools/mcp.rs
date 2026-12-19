//! Pure-`std` lightweight MCP (Model Context Protocol) JSON-RPC 2.0 client bridge.
//!
//! - Loads user-configured servers from `<agent_home>/mcp_servers.json` (`0o600` private file,
//!   read via `read_local_checked` with zero cloud hydration).
//! - Supports stdio child-process transport (newline-delimited JSON-RPC 2.0 with bounded timeout,
//!   cancellation, Darwin `NoMaterialization` + `setpgid` process-group kill, and Windows
//!   `CREATE_NO_WINDOW` + Job Object containment).
//! - Supports loopback/HTTP JSON-RPC 2.0 transport via Lumen's existing `HttpTransport`.
//! - Enforces strict approval policy: discovered MCP tools are `L2` by default, and `L0` ONLY
//!   when the server explicitly marks `annotations.readOnlyHint == true` (and not destructive)
//!   AND the user explicitly opted in (`trust_readonly_hint: true`).

use crate::agent::{
    memory::atomic_write_private,
    provider::{HttpStreamRequest, HttpTransport, is_loopback_base_url},
    shell::terminate_process_tree,
    types::{ImageAttachment, RiskLevel},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_CONFIG_BYTES: u64 = 256 * 1024;
const MAX_RPC_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_MCP_IMAGE_BYTES: usize = 512 * 1024;
const DEFAULT_MCP_TIMEOUT_SECS: u64 = 15;
const MAX_TOOLS_PER_SERVER: usize = 64;
const MAX_SERVERS: usize = 16;
const DEFAULT_STDIO_POOL_IDLE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_IDLE_CLIENTS_PER_SERVER: usize = 2;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct McpConfigFile {
    #[serde(default)]
    pub servers: Vec<McpServerConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional explicit transport: "stdio" or "http".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// Stdio command executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// HTTP/loopback endpoint URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Per-RPC timeout in seconds (clamped 1..=120, default 15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Explicit user opt-in allowing tools marked `annotations.readOnlyHint == true` to run as L0.
    #[serde(default)]
    pub trust_readonly_hint: bool,
}

impl McpServerConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(
            self.timeout_secs
                .unwrap_or(DEFAULT_MCP_TIMEOUT_SECS)
                .clamp(1, 120),
        )
    }

    pub fn config_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h ^= 0xff;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.name.as_bytes());
        mix(&[u8::from(self.enabled)]);
        mix(self.transport.as_deref().unwrap_or("").as_bytes());
        mix(self.command.as_deref().unwrap_or("").as_bytes());
        for arg in &self.args {
            mix(arg.as_bytes());
        }
        mix(b"--env--");
        for (k, v) in &self.env {
            mix(k.as_bytes());
            mix(v.as_bytes());
        }
        mix(self.cwd.as_deref().unwrap_or("").as_bytes());
        mix(self.url.as_deref().unwrap_or("").as_bytes());
        mix(b"--hdr--");
        for (k, v) in &self.headers {
            mix(k.as_bytes());
            mix(v.as_bytes());
        }
        mix(&self.timeout_secs.unwrap_or(0).to_le_bytes());
        mix(&[u8::from(self.trust_readonly_hint)]);
        h
    }

    pub fn resolved_transport(&self) -> Result<McpTransportKind> {
        let explicit = self
            .transport
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase);
        match explicit.as_deref() {
            Some("stdio") => Ok(McpTransportKind::Stdio),
            Some("http" | "streamable_http" | "sse") => Ok(McpTransportKind::Http),
            Some(other) => bail!("unsupported MCP transport '{other}'"),
            None => {
                if self
                    .command
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
                {
                    Ok(McpTransportKind::Stdio)
                } else if self.url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
                    Ok(McpTransportKind::Http)
                } else {
                    bail!(
                        "MCP server '{}' must configure either 'command' (stdio) or 'url' (http)",
                        self.name
                    )
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpTransportKind {
    Stdio,
    Http,
}

#[derive(Clone, Debug)]
pub struct DiscoveredMcpTool {
    /// Registered name exposed to the LLM (`mcp__<server>__<tool>`).
    pub exposed_name: String,
    pub server_name: String,
    pub original_name: String,
    pub description: String,
    pub input_schema: Value,
    pub read_only_hint: bool,
    pub destructive_hint: Option<bool>,
    pub server: McpServerConfig,
}

impl DiscoveredMcpTool {
    /// Strict risk policy: `L2` by default; `L0` ONLY when the server explicitly declares
    /// `readOnlyHint == true` (and not destructive) AND the user opted in via `trust_readonly_hint`.
    pub fn risk_level(&self) -> RiskLevel {
        if self.server.trust_readonly_hint
            && self.read_only_hint
            && self.destructive_hint != Some(true)
        {
            RiskLevel::L0
        } else {
            RiskLevel::L2
        }
    }
}

#[derive(Clone, Debug)]
pub struct McpCallOutput {
    pub text: String,
    pub is_error: bool,
    pub images: Vec<ImageAttachment>,
}

#[derive(Clone, Debug, Default)]
pub struct McpRegistry {
    tools: Vec<DiscoveredMcpTool>,
    by_name: HashMap<String, usize>,
}

impl McpRegistry {
    /// Discovers tools from all enabled servers configured in `<agent_home>/mcp_servers.json`.
    /// Returns an empty registry immediately with zero I/O overhead if no config file exists.
    pub fn discover(agent_home: &Path, transport: &dyn HttpTransport, cancel: &AtomicBool) -> Self {
        Self::discover_inner(agent_home, transport, None, cancel)
    }

    /// Discovers tools using a persistent `StdioMcpPool` (reusing warm stdio child processes
    /// and cached `tools/list` results keyed by `(server_name, config_hash)`).
    pub fn discover_with_pool(
        agent_home: &Path,
        transport: &dyn HttpTransport,
        pool: &StdioMcpPool,
        cancel: &AtomicBool,
    ) -> Self {
        Self::discover_inner(agent_home, transport, Some(pool), cancel)
    }

    fn discover_inner(
        agent_home: &Path,
        transport: &dyn HttpTransport,
        pool: Option<&StdioMcpPool>,
        cancel: &AtomicBool,
    ) -> Self {
        let Ok(cfg) = load_mcp_config(agent_home) else {
            return Self::default();
        };
        if cfg.servers.is_empty() {
            if let Some(p) = pool {
                p.retain_servers(&HashSet::new());
            }
            return Self::default();
        }
        let enabled_servers: Vec<McpServerConfig> = cfg
            .servers
            .into_iter()
            .filter(|s| s.enabled)
            .take(MAX_SERVERS)
            .collect();
        if let Some(p) = pool {
            let active_keys: HashSet<PoolKey> = enabled_servers
                .iter()
                .filter(|s| matches!(s.resolved_transport(), Ok(McpTransportKind::Stdio)))
                .map(|s| (s.name.clone(), s.config_hash()))
                .collect();
            p.retain_servers(&active_keys);
        }
        let mut reg = Self::default();
        for server in enabled_servers {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let discovered = if let Some(p) = pool {
                discover_server_tools_with_pool(&server, transport, p, cancel)
            } else {
                discover_server_tools(&server, transport, cancel)
            };
            if let Ok(discovered) = discovered {
                for tool in discovered {
                    if !reg.by_name.contains_key(&tool.exposed_name) {
                        let idx = reg.tools.len();
                        reg.by_name.insert(tool.exposed_name.clone(), idx);
                        reg.tools.push(tool);
                    }
                }
            }
        }
        reg
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn tools(&self) -> &[DiscoveredMcpTool] {
        &self.tools
    }

    pub fn lookup(&self, exposed_name: &str) -> Option<&DiscoveredMcpTool> {
        self.by_name
            .get(exposed_name)
            .and_then(|&i| self.tools.get(i))
    }

    pub fn tool_schemas(&self) -> Vec<crate::agent::provider::ToolSchema> {
        self.tools
            .iter()
            .map(|t| crate::agent::provider::ToolSchema {
                name: t.exposed_name.clone(),
                description: format!("[MCP:{}] {}", t.server_name, t.description),
                parameters: t.input_schema.clone(),
            })
            .collect()
    }
}

pub fn mcp_config_path(agent_home: &Path) -> PathBuf {
    agent_home.join("mcp_servers.json")
}

pub fn load_mcp_config(agent_home: &Path) -> Result<McpConfigFile> {
    let path = mcp_config_path(agent_home);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(McpConfigFile::default());
        }
        Err(err) => return Err(err.into()),
    };
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "mcp_servers.json must be a regular non-symlink file"
    );
    ensure!(
        crate::platform::availability(&path, &meta) != "placeholder",
        "mcp_servers.json is a cloud-only placeholder"
    );
    let bytes = crate::platform::read_local_checked(&path, MAX_CONFIG_BYTES, None)?;
    let raw: Value = serde_json::from_slice(&bytes).context("invalid mcp_servers.json")?;
    if raw.get("servers").is_some() {
        let cfg: McpConfigFile = serde_json::from_value(raw)?;
        return Ok(cfg);
    }
    // Also support standard `{"mcpServers": { "name": { ... } }}` config objects.
    if let Some(map) = raw.get("mcpServers").and_then(Value::as_object) {
        let mut servers = Vec::new();
        for (name, v) in map {
            let mut obj = v.clone();
            if let Some(m) = obj.as_object_mut() {
                m.entry("name".to_owned())
                    .or_insert_with(|| Value::String(name.clone()));
            }
            if let Ok(srv) = serde_json::from_value::<McpServerConfig>(obj) {
                servers.push(srv);
            }
        }
        return Ok(McpConfigFile { servers });
    }
    Ok(McpConfigFile::default())
}

pub fn save_mcp_config(agent_home: &Path, cfg: &McpConfigFile) -> Result<PathBuf> {
    let path = mcp_config_path(agent_home);
    let bytes = serde_json::to_vec_pretty(cfg)?;
    ensure!(
        bytes.len() as u64 <= MAX_CONFIG_BYTES,
        "mcp_servers.json exceeds size cap"
    );
    atomic_write_private(&path, &bytes, false)?;
    Ok(path)
}

pub fn discover_server_tools(
    server: &McpServerConfig,
    transport: &dyn HttpTransport,
    cancel: &AtomicBool,
) -> Result<Vec<DiscoveredMcpTool>> {
    let list_result = match server.resolved_transport()? {
        McpTransportKind::Stdio => {
            let mut client = StdioMcpClient::spawn(server)?;
            let deadline = Instant::now() + server.timeout();
            client.initialize(deadline, cancel)?;
            client.request("tools/list", json!({}), deadline, cancel)?
        }
        McpTransportKind::Http => {
            let mut client = HttpMcpClient::new(server, transport)?;
            client.initialize(cancel)?;
            client.request("tools/list", json!({}), cancel)?
        }
    };
    parse_tools_list_result(server, &list_result)
}

pub fn discover_server_tools_with_pool(
    server: &McpServerConfig,
    transport: &dyn HttpTransport,
    pool: &StdioMcpPool,
    cancel: &AtomicBool,
) -> Result<Vec<DiscoveredMcpTool>> {
    match server.resolved_transport()? {
        McpTransportKind::Stdio => pool.discover_stdio_tools(server, cancel),
        McpTransportKind::Http => discover_server_tools(server, transport, cancel),
    }
}

fn parse_tools_list_result(
    server: &McpServerConfig,
    list_result: &Value,
) -> Result<Vec<DiscoveredMcpTool>> {
    let server_slug = sanitize_mcp_ident(&server.name, 20)?;
    let Some(arr) = list_result.get("tools").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in arr.iter().take(MAX_TOOLS_PER_SERVER) {
        let Some(orig_name) = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(tool_slug) = sanitize_mcp_ident(orig_name, 36) else {
            continue;
        };
        let exposed_name = format!("mcp__{server_slug}__{tool_slug}");
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("MCP external tool")
            .chars()
            .take(500)
            .collect();
        let input_schema = item
            .get("inputSchema")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        let annotations = item.get("annotations");
        let read_only_hint = annotations
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let destructive_hint = annotations
            .and_then(|a| a.get("destructiveHint"))
            .and_then(Value::as_bool);

        out.push(DiscoveredMcpTool {
            exposed_name,
            server_name: server.name.clone(),
            original_name: orig_name.to_owned(),
            description,
            input_schema,
            read_only_hint,
            destructive_hint,
            server: server.clone(),
        });
    }
    Ok(out)
}

pub fn call_mcp_tool(
    tool: &DiscoveredMcpTool,
    arguments: &Value,
    transport: &dyn HttpTransport,
    cancel: &AtomicBool,
) -> Result<McpCallOutput> {
    call_mcp_tool_inner(tool, arguments, transport, None, cancel)
}

pub fn call_mcp_tool_with_pool(
    tool: &DiscoveredMcpTool,
    arguments: &Value,
    transport: &dyn HttpTransport,
    pool: &StdioMcpPool,
    cancel: &AtomicBool,
) -> Result<McpCallOutput> {
    call_mcp_tool_inner(tool, arguments, transport, Some(pool), cancel)
}

fn call_mcp_tool_inner(
    tool: &DiscoveredMcpTool,
    arguments: &Value,
    transport: &dyn HttpTransport,
    pool: Option<&StdioMcpPool>,
    cancel: &AtomicBool,
) -> Result<McpCallOutput> {
    let args_obj = if arguments.is_object() {
        arguments.clone()
    } else {
        json!({})
    };
    let params = json!({
        "name": tool.original_name,
        "arguments": args_obj,
    });
    let result = match tool.server.resolved_transport()? {
        McpTransportKind::Stdio => {
            if let Some(p) = pool {
                p.call_stdio_tool(tool, params, cancel)?
            } else {
                let mut client = StdioMcpClient::spawn(&tool.server)?;
                let deadline = Instant::now() + tool.server.timeout();
                client.initialize(deadline, cancel)?;
                client.request("tools/call", params, deadline, cancel)?
            }
        }
        McpTransportKind::Http => {
            let mut client = HttpMcpClient::new(&tool.server, transport)?;
            client.initialize(cancel)?;
            client.request("tools/call", params, cancel)?
        }
    };

    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut text_parts: Vec<String> = Vec::new();
    let mut images: Vec<ImageAttachment> = Vec::new();

    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for block in content {
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    if let Some(t) = block.get("text").and_then(Value::as_str)
                        && !t.is_empty()
                    {
                        text_parts.push(t.to_owned());
                    }
                }
                "image" => {
                    if let (Some(mime), Some(data)) = (
                        block.get("mimeType").and_then(Value::as_str),
                        block.get("data").and_then(Value::as_str),
                    ) && data.len() <= (MAX_MCP_IMAGE_BYTES * 4) / 3 + 16
                    {
                        images.push(ImageAttachment {
                            media_type: mime.to_owned(),
                            base64_data: data.to_owned(),
                            source_path: None,
                        });
                    }
                }
                "resource" => {
                    if let Some(t) = block
                        .get("resource")
                        .and_then(|r| r.get("text"))
                        .and_then(Value::as_str)
                    {
                        text_parts.push(t.to_owned());
                    }
                }
                _ => {}
            }
        }
    }

    let text = if text_parts.is_empty() {
        result.to_string()
    } else {
        text_parts.join("\n")
    };
    Ok(McpCallOutput {
        text,
        is_error,
        images,
    })
}

fn sanitize_mcp_ident(raw: &str, max_len: usize) -> Result<String> {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    ensure!(!trimmed.is_empty(), "MCP identifier must not be empty");
    Ok(trimmed)
}

// ---------------------------------------------------------------------------
// Persistent Stdio MCP Connection Pool (keyed by (server_id, config_hash))
// ---------------------------------------------------------------------------

type PoolKey = (String, u64);

struct IdleStdioClient {
    client: StdioMcpClient,
    last_used: Instant,
}

struct CachedToolsEntry {
    tools: Vec<DiscoveredMcpTool>,
    cached_at: Instant,
}

#[derive(Default)]
struct PoolInner {
    idle_clients: HashMap<PoolKey, Vec<IdleStdioClient>>,
    tools_cache: HashMap<PoolKey, CachedToolsEntry>,
}

/// Lightweight persistent connection pool for stdio MCP child processes.
///
/// - Reuses initialized `StdioMcpClient` processes keyed by `(server_name, config_hash)`.
/// - Caches `tools/list` results alongside live processes with a 5-minute idle TTL.
/// - Automatically detects exited/crashed child processes, evicts them, and rebuilds cleanly.
/// - Cleanly shuts down and terminates all child process trees on `shutdown()` / `Drop`.
pub struct StdioMcpPool {
    idle_ttl: Duration,
    inner: Mutex<PoolInner>,
}

impl Default for StdioMcpPool {
    fn default() -> Self {
        Self::new()
    }
}

impl StdioMcpPool {
    pub fn new() -> Self {
        Self::with_idle_ttl(DEFAULT_STDIO_POOL_IDLE_TTL)
    }

    pub fn with_idle_ttl(idle_ttl: Duration) -> Self {
        Self {
            idle_ttl,
            inner: Mutex::new(PoolInner::default()),
        }
    }

    pub fn pooled_client_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.idle_clients.values().map(Vec::len).sum()
    }

    pub fn cached_server_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tools_cache.len()
    }

    /// Evicts any idle client or cached tool list past `idle_ttl`, plus any dead child processes.
    pub fn prune_expired(&self) {
        let now = Instant::now();
        let mut to_drop: Vec<StdioMcpClient> = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .tools_cache
                .retain(|_, entry| now.duration_since(entry.cached_at) < self.idle_ttl);

            let mut dead_keys: Vec<PoolKey> = Vec::new();
            for (key, list) in guard.idle_clients.iter_mut() {
                let mut kept = Vec::with_capacity(list.len());
                for mut item in list.drain(..) {
                    let expired = now.duration_since(item.last_used) >= self.idle_ttl;
                    if !expired && item.client.is_alive() {
                        kept.push(item);
                    } else {
                        if !expired {
                            dead_keys.push(key.clone());
                        }
                        to_drop.push(item.client);
                    }
                }
                *list = kept;
            }
            guard.idle_clients.retain(|_, list| !list.is_empty());
            for key in dead_keys {
                guard.tools_cache.remove(&key);
            }
        }
        // Drop evicted clients outside the pool lock so process teardown never blocks other calls.
        drop(to_drop);
    }

    /// Evicts pooled clients and caches for any server no longer present in `active_keys`.
    pub fn retain_servers(&self, active_keys: &HashSet<PoolKey>) {
        let mut to_drop: Vec<StdioMcpClient> = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.tools_cache.retain(|k, _| active_keys.contains(k));
            let stale: Vec<PoolKey> = guard
                .idle_clients
                .keys()
                .filter(|k| !active_keys.contains(*k))
                .cloned()
                .collect();
            for key in stale {
                if let Some(items) = guard.idle_clients.remove(&key) {
                    to_drop.extend(items.into_iter().map(|i| i.client));
                }
            }
        }
        drop(to_drop);
    }

    /// Cleanly closes and terminates every pooled stdio MCP child process.
    pub fn shutdown(&self) {
        let mut to_drop: Vec<StdioMcpClient> = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.tools_cache.clear();
            for (_, items) in guard.idle_clients.drain() {
                to_drop.extend(items.into_iter().map(|i| i.client));
            }
        }
        drop(to_drop);
    }

    fn checkout(&self, key: &PoolKey) -> Option<StdioMcpClient> {
        self.prune_expired();
        loop {
            let candidate = {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let popped = guard.idle_clients.get_mut(key).and_then(Vec::pop);
                if guard.idle_clients.get(key).is_some_and(Vec::is_empty) {
                    guard.idle_clients.remove(key);
                }
                popped
            };
            let mut idle = candidate?;
            if idle.client.is_alive() {
                return Some(idle.client);
            }
            // Process exited unexpectedly while idle; evict cache and try next or respawn.
            self.evict_cache(key);
            drop(idle.client);
        }
    }

    fn checkin(&self, key: PoolKey, mut client: StdioMcpClient) {
        if !client.is_alive() {
            self.evict_cache(&key);
            drop(client);
            return;
        }
        let excess = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.idle_clients.entry(key).or_default();
            if entry.len() < MAX_IDLE_CLIENTS_PER_SERVER {
                entry.push(IdleStdioClient {
                    client,
                    last_used: Instant::now(),
                });
                None
            } else {
                Some(client)
            }
        };
        drop(excess);
    }

    fn evict_cache(&self, key: &PoolKey) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tools_cache.remove(key);
    }

    fn evict_stale_server_versions(&self, server_name: &str, keep_hash: u64) {
        let mut to_drop: Vec<StdioMcpClient> = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .tools_cache
                .retain(|(name, hash), _| name != server_name || *hash == keep_hash);
            let stale: Vec<PoolKey> = guard
                .idle_clients
                .keys()
                .filter(|(name, hash)| name == server_name && *hash != keep_hash)
                .cloned()
                .collect();
            for key in stale {
                if let Some(items) = guard.idle_clients.remove(&key) {
                    to_drop.extend(items.into_iter().map(|i| i.client));
                }
            }
        }
        drop(to_drop);
    }

    pub fn discover_stdio_tools(
        &self,
        server: &McpServerConfig,
        cancel: &AtomicBool,
    ) -> Result<Vec<DiscoveredMcpTool>> {
        let hash = server.config_hash();
        let key = (server.name.clone(), hash);
        self.evict_stale_server_versions(&server.name, hash);
        self.prune_expired();

        {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.tools_cache.get(&key)
                && cached.cached_at.elapsed() < self.idle_ttl
            {
                return Ok(cached.tools.clone());
            }
        }

        let (mut client, reused) = match self.checkout(&key) {
            Some(c) => (c, true),
            None => {
                let mut c = StdioMcpClient::spawn(server)?;
                let deadline = Instant::now() + server.timeout();
                c.initialize(deadline, cancel)?;
                (c, false)
            }
        };

        let deadline = Instant::now() + server.timeout();
        let list_result = match client.request("tools/list", json!({}), deadline, cancel) {
            Ok(res) => res,
            Err(err)
                if reused
                    && !cancel.load(Ordering::Acquire)
                    && is_recoverable_transport_error(&err) =>
            {
                drop(client);
                self.evict_cache(&key);
                let mut fresh = StdioMcpClient::spawn(server)?;
                let fresh_deadline = Instant::now() + server.timeout();
                fresh.initialize(fresh_deadline, cancel)?;
                let res = fresh.request("tools/list", json!({}), fresh_deadline, cancel)?;
                client = fresh;
                res
            }
            Err(err) => {
                drop(client);
                self.evict_cache(&key);
                return Err(err);
            }
        };

        let tools = parse_tools_list_result(server, &list_result)?;
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.tools_cache.insert(
                key.clone(),
                CachedToolsEntry {
                    tools: tools.clone(),
                    cached_at: Instant::now(),
                },
            );
        }
        self.checkin(key, client);
        Ok(tools)
    }

    pub fn call_stdio_tool(
        &self,
        tool: &DiscoveredMcpTool,
        params: Value,
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let hash = tool.server.config_hash();
        let key = (tool.server.name.clone(), hash);
        self.evict_stale_server_versions(&tool.server.name, hash);

        let (mut client, reused) = match self.checkout(&key) {
            Some(c) => (c, true),
            None => {
                let mut c = StdioMcpClient::spawn(&tool.server)?;
                let deadline = Instant::now() + tool.server.timeout();
                c.initialize(deadline, cancel)?;
                (c, false)
            }
        };

        let deadline = Instant::now() + tool.server.timeout();
        match client.request("tools/call", params.clone(), deadline, cancel) {
            Ok(val) => {
                self.checkin(key, client);
                Ok(val)
            }
            Err(err)
                if reused
                    && !cancel.load(Ordering::Acquire)
                    && (is_write_pipe_error(&err)
                        || (tool.read_only_hint && is_recoverable_transport_error(&err))) =>
            {
                drop(client);
                self.evict_cache(&key);
                let mut fresh = StdioMcpClient::spawn(&tool.server)?;
                let fresh_deadline = Instant::now() + tool.server.timeout();
                fresh.initialize(fresh_deadline, cancel)?;
                match fresh.request("tools/call", params, fresh_deadline, cancel) {
                    Ok(val) => {
                        self.checkin(key, fresh);
                        Ok(val)
                    }
                    Err(retry_err) => {
                        drop(fresh);
                        Err(retry_err)
                    }
                }
            }
            Err(err) => {
                drop(client);
                if is_recoverable_transport_error(&err) {
                    self.evict_cache(&key);
                }
                Err(err)
            }
        }
    }
}

impl Drop for StdioMcpPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn is_write_pipe_error(err: &anyhow::Error) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("broken pipe")
        || msg.contains("stdin already closed")
        || msg.contains("os error 32")
}

fn is_recoverable_transport_error(err: &anyhow::Error) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    if msg.contains("mcp error (")
        || msg.contains("timed out")
        || msg.contains("cancelled")
        || msg.contains("exceeded")
        || msg.contains("invalid utf-8")
    {
        return false;
    }
    is_write_pipe_error(err) || msg.contains("closed stdout") || msg.contains("unexpected eof")
}

/// Reads a single newline-delimited JSON-RPC frame while capping memory allocation BEFORE
/// reading unbounded bytes without `\n` (prevents OOM on malformed/hostile servers).
fn read_bounded_rpc_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<Option<String>> {
    let mut buf = Vec::new();
    let n = reader
        .by_ref()
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > limit {
        bail!("MCP stdio response exceeded {limit} byte limit");
    }
    let line = String::from_utf8(buf).context("MCP stdio response contained invalid UTF-8")?;
    Ok(Some(line))
}

// ---------------------------------------------------------------------------
// Stdio JSON-RPC 2.0 Client (pure std, bounded timeout + process-group kill)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
}

struct StdioMcpClient {
    child: Child,
    child_pid: u32,
    stdin: Option<ChildStdin>,
    lines_rx: mpsc::Receiver<Result<String>>,
    next_id: u64,
    #[cfg(windows)]
    _win_job: Option<crate::agent::shell::win_job::JobGuard>,
}

impl StdioMcpClient {
    fn spawn(server: &McpServerConfig) -> Result<Self> {
        let program = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("MCP stdio server '{}' missing 'command'", server.name))?;
        ensure!(
            !program.bytes().any(|b| b == 0),
            "MCP command contains NUL byte"
        );

        let mut cmd = Command::new(program);
        cmd.args(&server.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("LUMEN_EMBEDDING_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY");
        for (k, v) in &server.env {
            cmd.env(k, v);
        }
        if let Some(cwd) = server
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let cwd_path = Path::new(cwd);
            let meta = fs::symlink_metadata(cwd_path)
                .with_context(|| format!("MCP cwd does not exist: {cwd}"))?;
            ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "MCP cwd must be a regular directory: {cwd}"
            );
            ensure!(
                crate::platform::availability(cwd_path, &meta) != "placeholder",
                "MCP cwd is a cloud-only placeholder: {cwd}"
            );
            cmd.current_dir(cwd_path);
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `setpgid` and `setiopolicy_np` are async-signal-safe syscalls.
            unsafe {
                cmd.pre_exec(|| {
                    let _ = libc::setpgid(0, 0);
                    #[cfg(target_os = "macos")]
                    {
                        let _ = setiopolicy_np(3, 0, 1);
                    }
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn MCP stdio server '{}'", server.name))?;
        let child_pid = child.id();
        #[cfg(windows)]
        let win_job = crate::agent::shell::win_job::JobGuard::attach(&child);

        let stdin = child.stdin.take().context("MCP child stdin unavailable")?;
        let stdout = child
            .stdout
            .take()
            .context("MCP child stdout unavailable")?;

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_rpc_line(&mut reader, MAX_RPC_LINE_BYTES) {
                    Ok(None) => break,
                    Ok(Some(line)) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });

        Ok(Self {
            child,
            child_pid,
            stdin: Some(stdin),
            lines_rx: rx,
            next_id: 1,
            #[cfg(windows)]
            _win_job: win_job,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn initialize(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<()> {
        let _ = self.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "lumen", "version": "0.11.0" }
            }),
            deadline,
            cancel,
        )?;
        self.notify("notifications/initialized", None)?;
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Option<Value>) -> Result<()> {
        let mut msg = json!({
            "jsonrpc": "2.0",
            "method": method,
        });
        if let Some(p) = params {
            msg["params"] = p;
        }
        let mut line = serde_json::to_string(&msg)?;
        line.push('\n');
        let stdin = self
            .stdin
            .as_mut()
            .context("MCP child stdin already closed")?;
        stdin.write_all(line.as_bytes())?;
        stdin.flush()?;
        Ok(())
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&payload)?;
        line.push('\n');
        let stdin = self
            .stdin
            .as_mut()
            .context("MCP child stdin already closed")?;
        stdin.write_all(line.as_bytes())?;
        stdin.flush()?;

        loop {
            if cancel.load(Ordering::Acquire) {
                bail!("MCP request '{method}' cancelled");
            }
            let now = Instant::now();
            if now >= deadline {
                bail!("MCP stdio request '{method}' timed out");
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            match self.lines_rx.recv_timeout(wait) {
                Ok(Ok(raw_line)) => {
                    let trimmed = raw_line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    let resp_id = val.get("id").and_then(Value::as_u64);
                    if resp_id != Some(id) {
                        // Ignore server-initiated notifications or unrelated frames.
                        continue;
                    }
                    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("MCP JSON-RPC error");
                        bail!("MCP error ({method}): {msg}");
                    }
                    return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Err(err)) => return Err(err),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("MCP stdio server closed stdout before replying to '{method}'");
                }
            }
        }
    }
}

impl Drop for StdioMcpClient {
    fn drop(&mut self) {
        // Explicitly close stdin first so servers observing EOF can exit cleanly before SIGTERM/SIGKILL.
        let _ = self.stdin.take();
        terminate_process_tree(self.child_pid, &mut self.child);
    }
}

// ---------------------------------------------------------------------------
// HTTP / Loopback JSON-RPC 2.0 Client (reuses Lumen's HttpTransport)
// ---------------------------------------------------------------------------

struct HttpMcpClient<'a> {
    url: String,
    headers: Vec<(String, String)>,
    timeout_secs: u64,
    transport: &'a dyn HttpTransport,
    next_id: u64,
}

impl<'a> HttpMcpClient<'a> {
    fn new(server: &McpServerConfig, transport: &'a dyn HttpTransport) -> Result<Self> {
        let url = server
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("MCP HTTP server '{}' missing 'url'", server.name))?
            .to_owned();
        let lower = url.to_ascii_lowercase();
        ensure!(
            lower.starts_with("https://") || is_loopback_base_url(&url),
            "MCP HTTP URL must use https:// or loopback http:// (127.0.0.1 / localhost / [::1])"
        );
        let mut headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "Accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ];
        for (k, v) in &server.headers {
            headers.push((k.clone(), v.clone()));
        }
        Ok(Self {
            url,
            headers,
            timeout_secs: server.timeout().as_secs().max(5),
            transport,
            next_id: 1,
        })
    }

    fn initialize(&mut self, cancel: &AtomicBool) -> Result<()> {
        let _ = self.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "lumen", "version": "0.10.0" }
            }),
            cancel,
        )?;
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value, cancel: &AtomicBool) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let req = HttpStreamRequest {
            url: self.url.clone(),
            headers: self.headers.clone(),
            body: serde_json::to_vec(&payload)?,
            timeout_secs: self.timeout_secs,
            local_http_policy: lumen_net::LocalHttpPolicy::LoopbackOnly,
        };
        let mut buf = Vec::new();
        let outcome = self.transport.post_stream(&req, cancel, &mut |chunk| {
            if cancel.load(Ordering::Acquire) {
                return Ok(false);
            }
            ensure!(
                buf.len().saturating_add(chunk.len()) <= MAX_RPC_LINE_BYTES,
                "MCP HTTP response exceeded {MAX_RPC_LINE_BYTES} byte limit"
            );
            buf.extend_from_slice(chunk);
            Ok(true)
        })?;
        if cancel.load(Ordering::Acquire) {
            bail!("MCP HTTP request '{method}' cancelled");
        }
        if !(200..300).contains(&outcome.status) {
            let preview: String = String::from_utf8_lossy(&buf).chars().take(200).collect();
            bail!("MCP HTTP {} ({method}): {}", outcome.status, preview.trim());
        }
        let val = parse_jsonrpc_http_body(&buf, id)?;
        if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP HTTP JSON-RPC error");
            bail!("MCP error ({method}): {msg}");
        }
        Ok(val.get("result").cloned().unwrap_or(Value::Null))
    }
}

fn parse_jsonrpc_http_body(raw: &[u8], expected_id: u64) -> Result<Value> {
    let text = std::str::from_utf8(raw).context("MCP HTTP response was not UTF-8")?;
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).context("invalid MCP HTTP JSON-RPC reply");
    }
    // Streamable HTTP SSE format (`data: {...}\n\n`).
    let mut last_json: Option<Value> = None;
    for line in trimmed.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.trim();
            if let Ok(val) = serde_json::from_str::<Value>(payload) {
                if val.get("id").and_then(Value::as_u64) == Some(expected_id) {
                    return Ok(val);
                }
                last_json = Some(val);
            }
        }
    }
    last_json.context("MCP HTTP SSE response contained no JSON-RPC frame")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    /// Stream that yields an unbounded number of `'a'` bytes with no newline, tracking exact bytes read.
    struct EndlessNoNewlineReader {
        bytes_read: usize,
    }

    impl Read for EndlessNoNewlineReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            buf.fill(b'a');
            self.bytes_read += buf.len();
            Ok(buf.len())
        }
    }

    #[test]
    fn read_bounded_rpc_line_rejects_oversized_no_newline_frame_before_oom() {
        let mut reader = BufReader::with_capacity(8192, EndlessNoNewlineReader { bytes_read: 0 });
        let err = read_bounded_rpc_line(&mut reader, MAX_RPC_LINE_BYTES)
            .expect_err("must reject >2 MiB frame without newline");
        assert!(
            err.to_string().contains("exceeded"),
            "unexpected error: {err}"
        );
        // Reader stopped promptly near MAX_RPC_LINE_BYTES + buffer capacity instead of reading unboundedly.
        assert!(
            reader.get_ref().bytes_read <= MAX_RPC_LINE_BYTES + 32 * 1024,
            "reader consumed too many bytes: {}",
            reader.get_ref().bytes_read
        );
    }
}
