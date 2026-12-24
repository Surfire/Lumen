//! Developer-only example for #96. Only this binary can be the worker.
//! See docs/plan/PLUGIN_PROTOCOL.md for the proposed third-party threat model.

use anyhow::{Context, Result, bail, ensure};
use lumen::agent::{
    provider::{HttpStreamOutcome, HttpStreamRequest, HttpTransport},
    tools::mcp::{DiscoveredMcpTool, McpServerConfig, call_mcp_tool},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Read, Write},
    sync::atomic::AtomicBool,
};

const MANIFEST: &str = include_str!("manifest.json");
const MAX_INPUT: usize = 4096;
// The JSON encoding can expand each control byte to a six-byte escape.
const MAX_FRAME: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    protocol: u8,
    id: String,
    version: String,
    command: String,
    title: String,
    permissions: Vec<String>,
    result: String,
    timeout_secs: u64,
}

impl Manifest {
    fn parse(raw: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(raw)?;
        ensure!(
            manifest.protocol == 1
                && manifest.id == "org.lumen.example.text"
                && manifest.version == "0.1.0"
                && manifest.command == "text_stats"
                && manifest.result == "text_stats"
                && manifest.permissions == ["input.text"]
                && (1..=5).contains(&manifest.timeout_secs),
            "unsupported command manifest"
        );
        Ok(manifest)
    }

    fn tool(self) -> Result<DiscoveredMcpTool> {
        let exe = env::current_exe()?;
        let server = McpServerConfig {
            name: self.id.clone(),
            command: Some(
                exe.to_str()
                    .context("non-UTF-8 executable path")?
                    .to_owned(),
            ),
            args: vec!["worker".into()],
            transport: Some("stdio".into()),
            enabled: true,
            timeout_secs: Some(self.timeout_secs),
            env: Default::default(),
            headers: Default::default(),
            url: None,
            cwd: None,
            trust_readonly_hint: false,
        };
        // Static registration avoids discovery and a second process per invocation.
        Ok(DiscoveredMcpTool {
            exposed_name: self.command.clone(),
            server_name: self.id,
            original_name: self.command,
            description: self.title,
            input_schema: json!({
                "type":"object", "required":["text"], "additionalProperties":false,
                "properties":{"text":{"type":"string"}}
            }),
            read_only_hint: false,
            destructive_hint: None,
            server,
        })
    }
}

// There is no HTTP transport in this prototype. This restricts the host dispatch
// surface. It does not sandbox a native child process.
struct StdioOnly;
impl HttpTransport for StdioOnly {
    fn post_stream(
        &self,
        _: &HttpStreamRequest,
        _: &AtomicBool,
        _: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        bail!("network transport disabled")
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stats {
    characters: usize,
    lines: usize,
}

fn invoke(manifest: Manifest, input: impl Read, cancel: &AtomicBool) -> Result<Stats> {
    let mut text = String::new();
    input.take(MAX_INPUT as u64 + 1).read_to_string(&mut text)?;
    ensure!(text.len() <= MAX_INPUT, "input exceeds 4096 bytes");
    let tool = manifest.tool()?;
    let result = call_mcp_tool(&tool, &json!({"text": text}), &StdioOnly, cancel)?;
    ensure!(
        !result.is_error && result.images.is_empty() && result.text.len() <= 128,
        "invalid command result"
    );
    let stats: Stats = serde_json::from_str(&result.text)?;
    ensure!(
        stats.lines <= stats.characters && stats.characters <= text.len(),
        "invalid counts"
    );
    Ok(stats)
}

fn receive(input: &mut impl BufRead, method: &str) -> Result<Value> {
    let mut line = Vec::new();
    input
        .take(MAX_FRAME as u64 + 1)
        .read_until(b'\n', &mut line)?;
    ensure!(
        line.len() <= MAX_FRAME && line.last() == Some(&b'\n'),
        "oversize or incomplete frame"
    );
    let frame: Value = serde_json::from_slice(&line)?;
    ensure!(
        frame["jsonrpc"] == "2.0" && frame["method"] == method,
        "unexpected RPC"
    );
    Ok(frame)
}

fn respond(output: &mut impl Write, request: &Value, result: Value) -> Result<()> {
    let id = request["id"]
        .as_u64()
        .context("missing numeric request ID")?;
    writeln!(
        output,
        "{}",
        json!({"jsonrpc":"2.0", "id":id, "result":result})
    )?;
    output.flush()?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    text: String,
}

fn serve(manifest: Manifest, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let init = receive(&mut input, "initialize")?;
    let version = &init["params"]["protocolVersion"];
    ensure!(version == "2024-11-05", "unsupported MCP version");
    respond(
        &mut output,
        &init,
        json!({
            "protocolVersion":version, "capabilities":{"tools":{}},
            "serverInfo":{"name":manifest.id, "version":manifest.version}
        }),
    )?;
    let ack = receive(&mut input, "notifications/initialized")?;
    ensure!(ack.get("id").is_none(), "expected notification");
    let request = receive(&mut input, "tools/call")?;
    ensure!(
        request["params"]["name"] == manifest.command,
        "unknown command"
    );
    let args: Arguments = serde_json::from_value(request["params"]["arguments"].clone())?;
    ensure!(args.text.len() <= MAX_INPUT, "input too long");
    let stats = Stats {
        characters: args.text.chars().count(),
        lines: args.text.lines().count(),
    };
    respond(
        &mut output,
        &request,
        json!({
            "content":[{"type":"text", "text":serde_json::to_string(&stats)?}]
        }),
    )
}

fn main() -> Result<()> {
    let manifest = Manifest::parse(MANIFEST)?;
    // The operator grants a single invocation independently of the plugin
    // manifest and the data supplied over stdin.
    let mut args = env::args_os().skip(1);
    match (args.next().as_deref().and_then(|s| s.to_str()), args.next()) {
        (Some("worker"), None) => serve(manifest, io::stdin().lock(), io::stdout().lock()),
        (Some("grant-text"), None) => {
            let stats = invoke(manifest, io::stdin().lock(), &AtomicBool::new(false))?;
            println!("{}", serde_json::to_string(&stats)?);
            Ok(())
        }
        _ => bail!("permission denied: use grant-text to authorize one text_stats invocation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_additional_permissions_launch_overrides_or_unknown_versions() {
        for (key, value) in [
            ("permissions", json!(["input.text", "clipboard.read"])),
            ("timeout_secs", json!(0)),
            ("timeout_secs", json!(6)),
            ("protocol", json!(2)),
            ("command", json!("open_file")),
            ("executable", json!("another-binary")),
            ("result", json!("html")),
        ] {
            let mut config: Value = serde_json::from_str(MANIFEST).unwrap();
            config[key] = value;
            assert!(Manifest::parse(&config.to_string()).is_err(), "{key}");
        }
    }

    #[test]
    fn untrusted_results_cannot_supply_actions_or_markup() {
        for raw in [
            r#"{"characters":1,"lines":1,"action":"open"}"#,
            r#"{"characters":"<img>","lines":1}"#,
            r#"{"characters":1,"lines":-1}"#,
        ] {
            assert!(serde_json::from_str::<Stats>(raw).is_err());
        }
    }
}
