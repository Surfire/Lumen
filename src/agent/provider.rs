//! Unified LLM streaming provider adapter (OpenAI Chat Completions + Anthropic Messages)
//! over a minimal pluggable `HttpTransport`.
//!
//! - Loopback (`http://127.0.0.1`, `http://localhost`, `http://[::1]`) is handled directly
//!   by pure-std Rust TCP streaming (zero extra crates).
//! - Remote `https://` is delegated to the native OS transport callback (`URLSession` on macOS,
//!   `WinHTTP` on Windows) so system proxies, PAC scripts, and enterprise root CAs work natively.

use crate::agent::{
    compaction::ModelMessage,
    types::{AgentProviderConfig, ProviderApiFormat, ThinkingLevel, TokenUsage, ToolCallSpec},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 90;

#[derive(Clone, Debug)]
pub struct HttpStreamRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_secs: u64,
}

#[derive(Clone, Debug)]
pub struct HttpStreamOutcome {
    pub status: u16,
    pub content_type: Option<String>,
}

/// Pluggable streaming HTTP POST transport.
pub trait HttpTransport: Send + Sync {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome>;
}

/// Routes loopback `http://` to built-in pure-std TCP streaming and remote `https://`
/// to an optional native host transport (`URLSession` / `WinHTTP`).
pub struct HybridHttpTransport {
    remote: Option<Arc<dyn HttpTransport>>,
}

impl HybridHttpTransport {
    pub fn new(remote: Option<Arc<dyn HttpTransport>>) -> Self {
        Self { remote }
    }
}

impl HttpTransport for HybridHttpTransport {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let lower = req.url.trim().to_ascii_lowercase();
        if lower.starts_with("http://") {
            return loopback_post_stream(req, cancel, on_chunk);
        }
        if lower.starts_with("https://") {
            let Some(remote) = &self.remote else {
                bail!("HTTPS provider requires native host transport (URLSession / WinHTTP)");
            };
            return remote.post_stream(req, cancel, on_chunk);
        }
        bail!("unsupported provider URL scheme; use https:// or loopback http://");
    }
}

#[derive(Clone, Debug)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, Default)]
pub struct ModelTurnResult {
    pub text: String,
    pub thinking: String,
    pub tool_calls: Vec<ToolCallSpec>,
    pub finish_reason: Option<String>,
    pub usage: Option<TokenUsage>,
}

pub enum StreamDelta<'a> {
    Text(&'a str),
    Thinking(&'a str),
}

pub fn is_loopback_base_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let host = if let Some(after) = authority.strip_prefix('[') {
            after.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        return matches!(host, "127.0.0.1" | "localhost" | "::1");
    }
    false
}

pub fn normalize_provider_endpoint(
    base_url: &str,
    api_format: ProviderApiFormat,
) -> Result<String> {
    let trimmed = base_url.trim();
    ensure!(!trimmed.is_empty(), "provider base URL must not be empty");
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace()),
        "provider base URL contains invalid characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "provider base URL must not contain query or fragment"
    );
    let lower = trimmed.to_ascii_lowercase();
    let is_https = lower.starts_with("https://");
    let is_loopback = is_loopback_base_url(trimmed);
    ensure!(
        is_https || is_loopback,
        "provider URL must use https:// or loopback http:// (127.0.0.1 / localhost / [::1])"
    );

    let without_trailing = trimmed.trim_end_matches('/');
    match api_format {
        ProviderApiFormat::OpenAiChat => {
            if without_trailing.ends_with("/chat/completions") {
                Ok(without_trailing.to_owned())
            } else if without_trailing.ends_with("/v1")
                || without_trailing.contains("/v1/")
                || without_trailing.ends_with("/openai")
            {
                Ok(format!("{without_trailing}/chat/completions"))
            } else {
                Ok(format!("{without_trailing}/v1/chat/completions"))
            }
        }
        ProviderApiFormat::AnthropicMessages => {
            if without_trailing.ends_with("/messages") {
                Ok(without_trailing.to_owned())
            } else if without_trailing.ends_with("/v1") {
                Ok(format!("{without_trailing}/messages"))
            } else {
                Ok(format!("{without_trailing}/v1/messages"))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn stream_model_turn(
    transport: &dyn HttpTransport,
    provider: &AgentProviderConfig,
    system_prompt: &str,
    history: &[ModelMessage],
    tools: &[ToolSchema],
    thinking_level: ThinkingLevel,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<ModelTurnResult> {
    let model = provider.model.trim();
    ensure!(!model.is_empty(), "provider model must not be empty");
    let url = normalize_provider_endpoint(&provider.base_url, provider.api_format)?;

    match provider.api_format {
        ProviderApiFormat::OpenAiChat => stream_openai_turn(
            transport,
            &url,
            provider,
            system_prompt,
            history,
            tools,
            thinking_level,
            cancel,
            on_delta,
        ),
        ProviderApiFormat::AnthropicMessages => stream_anthropic_turn(
            transport,
            &url,
            provider,
            system_prompt,
            history,
            tools,
            thinking_level,
            cancel,
            on_delta,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_openai_turn(
    transport: &dyn HttpTransport,
    url: &str,
    provider: &AgentProviderConfig,
    system_prompt: &str,
    history: &[ModelMessage],
    tools: &[ToolSchema],
    thinking_level: ThinkingLevel,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<ModelTurnResult> {
    let mut messages = Vec::with_capacity(history.len() + 1);
    messages.push(json!({
        "role": "system",
        "content": system_prompt,
    }));
    for m in history {
        if m.role == "assistant" && !m.tool_calls.is_empty() {
            let calls: Vec<Value> = m
                .tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": {
                            "name": c.name,
                            "arguments": c.arguments,
                        }
                    })
                })
                .collect();
            let content_val = if m.content.is_empty() {
                Value::Null
            } else {
                Value::String(m.content.clone())
            };
            messages.push(json!({
                "role": "assistant",
                "content": content_val,
                "tool_calls": calls,
            }));
        } else if m.role == "tool" {
            messages.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                "content": m.content,
            }));
        } else {
            messages.push(json!({
                "role": m.role,
                "content": m.content,
            }));
        }
    }

    let mut payload = json!({
        "model": provider.model.trim(),
        "messages": messages,
        "stream": true,
    });
    if !tools.is_empty() {
        let tool_defs: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        payload["tools"] = Value::Array(tool_defs);
        payload["tool_choice"] = Value::String("auto".to_owned());
    }
    match thinking_level {
        ThinkingLevel::Auto => {}
        ThinkingLevel::Off => {
            payload["reasoning_effort"] = Value::String("none".to_owned());
            if is_loopback_base_url(&provider.base_url) {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": false });
            }
        }
        ThinkingLevel::Low => {
            payload["reasoning_effort"] = Value::String("low".to_owned());
            if is_loopback_base_url(&provider.base_url) {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": true });
            }
        }
        ThinkingLevel::Medium => {
            payload["reasoning_effort"] = Value::String("medium".to_owned());
            if is_loopback_base_url(&provider.base_url) {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": true });
            }
        }
        ThinkingLevel::High => {
            payload["reasoning_effort"] = Value::String("high".to_owned());
            if is_loopback_base_url(&provider.base_url) {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": true });
            }
        }
    }

    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        (
            "Accept".to_owned(),
            "text/event-stream, application/json".to_owned(),
        ),
    ];
    if let Some(key) = provider
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        headers.push(("Authorization".to_owned(), format!("Bearer {key}")));
    }

    let req = HttpStreamRequest {
        url: url.to_owned(),
        headers,
        body: serde_json::to_vec(&payload)?,
        timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
    };

    let mut sse = SseParser::new();
    let mut think_splitter = ThinkTagSplitter::new();
    let mut sniffing_sse: Option<bool> = None;
    let mut raw_buf = Vec::new();
    let mut total_bytes = 0usize;
    let mut out = ModelTurnResult::default();
    let mut partial_calls: BTreeMap<usize, ToolCallSpec> = BTreeMap::new();
    let mut done_seen = false;

    let outcome = transport.post_stream(&req, cancel, &mut |chunk| {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        total_bytes = total_bytes.saturating_add(chunk.len());
        ensure!(
            total_bytes <= MAX_RESPONSE_BYTES,
            "provider response exceeded {MAX_RESPONSE_BYTES} byte limit"
        );
        if sniffing_sse.is_none() {
            if let Some(first) = chunk
                .iter()
                .copied()
                .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                let is_sse = first != b'{';
                sniffing_sse = Some(is_sse);
                if is_sse && !raw_buf.is_empty() {
                    let prefix = std::mem::take(&mut raw_buf);
                    sse.push(&prefix);
                }
            } else {
                raw_buf.extend_from_slice(chunk);
                return Ok(true);
            }
        }

        if sniffing_sse == Some(false) {
            raw_buf.extend_from_slice(chunk);
            return Ok(true);
        }

        for event in sse.push(chunk) {
            if process_openai_sse_event(
                &event.data,
                &mut out,
                &mut partial_calls,
                &mut think_splitter,
                &mut done_seen,
                on_delta,
            )? {
                return Ok(false);
            }
        }
        Ok(true)
    })?;

    if cancel.load(Ordering::Acquire) {
        return Ok(out);
    }

    if !(200..300).contains(&outcome.status) {
        let preview = sanitize_error_body(&raw_buf);
        bail!("HTTP {}: {}", outcome.status, preview);
    }

    if sniffing_sse == Some(false) {
        parse_openai_json_reply(&raw_buf, &mut out, on_delta)?;
    } else if !done_seen && let Some(tail) = sse.finish() {
        let _ = process_openai_sse_event(
            &tail.data,
            &mut out,
            &mut partial_calls,
            &mut think_splitter,
            &mut done_seen,
            on_delta,
        )?;
    }
    think_splitter.finish(&mut out, on_delta);

    if !partial_calls.is_empty() {
        out.tool_calls = partial_calls.into_values().collect();
    }
    Ok(out)
}

fn process_openai_sse_event(
    data: &[u8],
    out: &mut ModelTurnResult,
    partial_calls: &mut BTreeMap<usize, ToolCallSpec>,
    think_splitter: &mut ThinkTagSplitter,
    done_seen: &mut bool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<bool> {
    if data == b"[DONE]" {
        *done_seen = true;
        return Ok(true);
    }
    let val: Value = serde_json::from_slice(data).context("invalid OpenAI SSE JSON chunk")?;
    if let Some(usage) = val.get("usage")
        && let (Some(p), Some(c)) = (
            usage.get("prompt_tokens").and_then(Value::as_u64),
            usage.get("completion_tokens").and_then(Value::as_u64),
        )
    {
        out.usage = Some(TokenUsage {
            prompt_tokens: p,
            completion_tokens: c,
        });
    }
    let Some(choice) = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        return Ok(false);
    };
    if let Some(delta) = choice.get("delta") {
        if let Some(reasoning) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("reasoning"))
            .or_else(|| delta.get("thinking"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.thinking.push_str(reasoning);
            on_delta(StreamDelta::Thinking(reasoning));
        }
        if let Some(content) = delta
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            think_splitter.push(content, out, on_delta);
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (pos, tc) in calls.iter().enumerate() {
                let idx = tc
                    .get("index")
                    .and_then(Value::as_u64)
                    .map_or(pos, |v| v as usize);
                let entry = partial_calls.entry(idx).or_insert_with(|| ToolCallSpec {
                    id: format!("call_{idx}"),
                    name: String::new(),
                    arguments: String::new(),
                });
                if let Some(id) = tc.get("id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    entry.id = id.to_owned();
                }
                if let Some(func) = tc.get("function") {
                    if let Some(name) = func.get("name").and_then(Value::as_str)
                        && !name.is_empty()
                    {
                        entry.name.push_str(name);
                    }
                    if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                        entry.arguments.push_str(args);
                    }
                }
            }
        }
    }
    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        out.finish_reason = Some(reason.to_owned());
    }
    Ok(false)
}

fn parse_openai_json_reply(
    raw: &[u8],
    out: &mut ModelTurnResult,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<()> {
    let val: Value = serde_json::from_slice(raw).context("invalid OpenAI JSON reply")?;
    if let Some(usage) = val.get("usage")
        && let (Some(p), Some(c)) = (
            usage.get("prompt_tokens").and_then(Value::as_u64),
            usage.get("completion_tokens").and_then(Value::as_u64),
        )
    {
        out.usage = Some(TokenUsage {
            prompt_tokens: p,
            completion_tokens: c,
        });
    }
    let choice = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .context("provider returned empty choices")?;
    if let Some(msg) = choice.get("message") {
        if let Some(reasoning) = msg
            .get("reasoning_content")
            .or_else(|| msg.get("reasoning"))
            .or_else(|| msg.get("thinking"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.thinking.push_str(reasoning);
            on_delta(StreamDelta::Thinking(reasoning));
        }
        if let Some(content) = msg
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let mut splitter = ThinkTagSplitter::new();
            splitter.push(content, out, on_delta);
            splitter.finish(out, on_delta);
        }
        if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
            for (idx, tc) in calls.iter().enumerate() {
                let id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("call_{idx}"));
                let name = tc
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let arguments = tc
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or("{}")
                    .to_owned();
                if !name.is_empty() {
                    out.tool_calls.push(ToolCallSpec {
                        id,
                        name,
                        arguments,
                    });
                }
            }
        }
    }
    out.finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn stream_anthropic_turn(
    transport: &dyn HttpTransport,
    url: &str,
    provider: &AgentProviderConfig,
    system_prompt: &str,
    history: &[ModelMessage],
    tools: &[ToolSchema],
    thinking_level: ThinkingLevel,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<ModelTurnResult> {
    // Convert internal history to Anthropic Messages blocks (merge adjacent tool results into one user msg).
    let mut messages: Vec<Value> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let flush_tool_results = |pending: &mut Vec<Value>, msgs: &mut Vec<Value>| {
        if !pending.is_empty() {
            msgs.push(json!({
                "role": "user",
                "content": std::mem::take(pending),
            }));
        }
    };

    for m in history {
        if m.role == "tool" {
            pending_tool_results.push(json!({
                "type": "tool_result",
                "tool_use_id": m.tool_call_id.as_deref().unwrap_or("toolu_0"),
                "content": m.content,
            }));
            continue;
        }
        flush_tool_results(&mut pending_tool_results, &mut messages);
        if m.role == "assistant" && !m.tool_calls.is_empty() {
            let mut blocks = Vec::new();
            if !m.content.is_empty() {
                blocks.push(json!({ "type": "text", "text": m.content }));
            }
            for tc in &m.tool_calls {
                let input: Value =
                    serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                blocks.push(json!({
                    "type": "tool_use",
                    "id": tc.id,
                    "name": tc.name,
                    "input": input,
                }));
            }
            messages.push(json!({ "role": "assistant", "content": blocks }));
        } else {
            let role = if m.role == "assistant" {
                "assistant"
            } else {
                "user"
            };
            messages.push(json!({ "role": role, "content": m.content }));
        }
    }
    flush_tool_results(&mut pending_tool_results, &mut messages);

    let (max_tokens, thinking_cfg) = match thinking_level {
        ThinkingLevel::Auto => (4096u64, None),
        ThinkingLevel::Off => (4096u64, Some(json!({ "type": "disabled" }))),
        ThinkingLevel::Low => (
            8192u64,
            Some(json!({ "type": "enabled", "budget_tokens": 2048 })),
        ),
        ThinkingLevel::Medium => (
            16384u64,
            Some(json!({ "type": "enabled", "budget_tokens": 8192 })),
        ),
        ThinkingLevel::High => (
            24576u64,
            Some(json!({ "type": "enabled", "budget_tokens": 16384 })),
        ),
    };
    let mut payload = json!({
        "model": provider.model.trim(),
        "max_tokens": max_tokens,
        "system": system_prompt,
        "messages": messages,
        "stream": true,
    });
    if let Some(thinking) = thinking_cfg {
        payload["thinking"] = thinking;
    }
    if !tools.is_empty() {
        let tool_defs: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
        payload["tools"] = Value::Array(tool_defs);
    }

    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Accept".to_owned(), "text/event-stream".to_owned()),
        ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
    ];
    if let Some(key) = provider
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        headers.push(("x-api-key".to_owned(), key.to_owned()));
    }

    let req = HttpStreamRequest {
        url: url.to_owned(),
        headers,
        body: serde_json::to_vec(&payload)?,
        timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
    };

    let mut sse = SseParser::new();
    let mut sniffing_sse: Option<bool> = None;
    let mut raw_buf = Vec::new();
    let mut total_bytes = 0usize;
    let mut out = ModelTurnResult::default();
    let mut partial_calls: BTreeMap<usize, ToolCallSpec> = BTreeMap::new();

    let outcome = transport.post_stream(&req, cancel, &mut |chunk| {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        total_bytes = total_bytes.saturating_add(chunk.len());
        ensure!(
            total_bytes <= MAX_RESPONSE_BYTES,
            "provider response exceeded {MAX_RESPONSE_BYTES} byte limit"
        );
        if sniffing_sse.is_none() {
            if let Some(first) = chunk
                .iter()
                .copied()
                .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                let is_sse = first != b'{';
                sniffing_sse = Some(is_sse);
                if is_sse && !raw_buf.is_empty() {
                    let prefix = std::mem::take(&mut raw_buf);
                    sse.push(&prefix);
                }
            } else {
                raw_buf.extend_from_slice(chunk);
                return Ok(true);
            }
        }
        if sniffing_sse == Some(false) {
            raw_buf.extend_from_slice(chunk);
            return Ok(true);
        }
        for ev in sse.push(chunk) {
            if process_anthropic_sse_event(&ev.data, &mut out, &mut partial_calls, on_delta)? {
                return Ok(false);
            }
        }
        Ok(true)
    })?;

    if cancel.load(Ordering::Acquire) {
        return Ok(out);
    }
    if !(200..300).contains(&outcome.status) {
        bail!("HTTP {}: {}", outcome.status, sanitize_error_body(&raw_buf));
    }
    if sniffing_sse == Some(false) {
        parse_anthropic_json_reply(&raw_buf, &mut out, on_delta)?;
    } else if let Some(tail) = sse.finish() {
        let _ = process_anthropic_sse_event(&tail.data, &mut out, &mut partial_calls, on_delta)?;
    }
    if !partial_calls.is_empty() {
        out.tool_calls = partial_calls
            .into_values()
            .map(|mut tc| {
                if tc.arguments.trim().is_empty() {
                    tc.arguments = "{}".to_owned();
                }
                tc
            })
            .collect();
    }
    Ok(out)
}

fn process_anthropic_sse_event(
    data: &[u8],
    out: &mut ModelTurnResult,
    partial_calls: &mut BTreeMap<usize, ToolCallSpec>,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<bool> {
    let val: Value = serde_json::from_slice(data).context("invalid Anthropic SSE JSON")?;
    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "message_start" => {
            if let Some(u) = val.get("message").and_then(|m| m.get("usage"))
                && let Some(inp) = u.get("input_tokens").and_then(Value::as_u64)
            {
                let usage = out.usage.get_or_insert_with(TokenUsage::default);
                usage.prompt_tokens = inp;
            }
        }
        "content_block_start" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(block) = val.get("content_block")
                && block.get("type").and_then(Value::as_str) == Some("tool_use")
            {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("toolu_0")
                    .to_owned();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let initial_args = block
                    .get("input")
                    .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                partial_calls.insert(
                    idx,
                    ToolCallSpec {
                        id,
                        name,
                        arguments: initial_args,
                    },
                );
            }
        }
        "content_block_delta" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(delta) = val.get("delta") {
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            out.text.push_str(t);
                            on_delta(StreamDelta::Text(t));
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            out.thinking.push_str(t);
                            on_delta(StreamDelta::Thinking(t));
                        }
                    }
                    "input_json_delta" => {
                        if let Some(part) = delta.get("partial_json").and_then(Value::as_str)
                            && let Some(entry) = partial_calls.get_mut(&idx)
                        {
                            entry.arguments.push_str(part);
                        }
                    }
                    _ => {}
                }
            }
        }
        "message_delta" => {
            if let Some(reason) = val
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(Value::as_str)
            {
                out.finish_reason = Some(reason.to_owned());
            }
            if let Some(out_tok) = val
                .get("usage")
                .and_then(|u| u.get("output_tokens"))
                .and_then(Value::as_u64)
            {
                let usage = out.usage.get_or_insert_with(TokenUsage::default);
                usage.completion_tokens = out_tok;
            }
        }
        "message_stop" => return Ok(true),
        "error" => {
            let msg = val
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Anthropic stream error");
            bail!("{msg}");
        }
        _ => {}
    }
    Ok(false)
}

fn parse_anthropic_json_reply(
    raw: &[u8],
    out: &mut ModelTurnResult,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<()> {
    let val: Value = serde_json::from_slice(raw).context("invalid Anthropic JSON reply")?;
    if let Some(blocks) = val.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    if let Some(t) = block.get("text").and_then(Value::as_str)
                        && !t.is_empty()
                    {
                        out.text.push_str(t);
                        on_delta(StreamDelta::Text(t));
                    }
                }
                "tool_use" => {
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("toolu_0")
                        .to_owned();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let arguments = block
                        .get("input")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "{}".to_owned());
                    if !name.is_empty() {
                        out.tool_calls.push(ToolCallSpec {
                            id,
                            name,
                            arguments,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    out.finish_reason = val
        .get("stop_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(())
}

// ---------------------------------------------------------------------------
// Streaming <think>...</think> / <thought>...</thought> splitter
// ---------------------------------------------------------------------------

struct ThinkTagSplitter {
    in_think: bool,
    pending: String,
}

impl ThinkTagSplitter {
    fn new() -> Self {
        Self {
            in_think: false,
            pending: String::new(),
        }
    }

    fn push(
        &mut self,
        chunk: &str,
        out: &mut ModelTurnResult,
        on_delta: &mut dyn FnMut(StreamDelta<'_>),
    ) {
        self.pending.push_str(chunk);
        loop {
            if self.in_think {
                if let Some((pos, len)) = find_close_think_tag(&self.pending) {
                    let thought = &self.pending[..pos];
                    if !thought.is_empty() {
                        out.thinking.push_str(thought);
                        on_delta(StreamDelta::Thinking(thought));
                    }
                    self.pending.drain(..pos + len);
                    if out.text.is_empty() {
                        let trimmed_start = self
                            .pending
                            .len()
                            .saturating_sub(self.pending.trim_start_matches(['\r', '\n']).len());
                        if trimmed_start > 0 {
                            self.pending.drain(..trimmed_start);
                        }
                    }
                    self.in_think = false;
                    continue;
                }
                let keep = partial_tag_suffix_len(&self.pending);
                let flush_len = self.pending.len().saturating_sub(keep);
                if flush_len > 0 {
                    let slice = &self.pending[..flush_len];
                    out.thinking.push_str(slice);
                    on_delta(StreamDelta::Thinking(slice));
                    self.pending.drain(..flush_len);
                }
                break;
            } else {
                let open = find_open_think_tag(&self.pending);
                let close = find_close_think_tag(&self.pending);
                match (open, close) {
                    (Some((opos, _)), Some((cpos, clen))) if cpos < opos => {
                        self.handle_orphan_close(cpos, clen, out, on_delta);
                        continue;
                    }
                    (Some((opos, olen)), _) => {
                        let before = &self.pending[..opos];
                        if !before.is_empty() {
                            out.text.push_str(before);
                            on_delta(StreamDelta::Text(before));
                        }
                        self.pending.drain(..opos + olen);
                        self.in_think = true;
                        continue;
                    }
                    (None, Some((cpos, clen))) => {
                        self.handle_orphan_close(cpos, clen, out, on_delta);
                        continue;
                    }
                    (None, None) => {
                        let keep = partial_tag_suffix_len(&self.pending);
                        let flush_len = self.pending.len().saturating_sub(keep);
                        if flush_len > 0 {
                            let slice = &self.pending[..flush_len];
                            out.text.push_str(slice);
                            on_delta(StreamDelta::Text(slice));
                            self.pending.drain(..flush_len);
                        }
                        break;
                    }
                }
            }
        }
    }

    fn handle_orphan_close(
        &mut self,
        cpos: usize,
        clen: usize,
        out: &mut ModelTurnResult,
        on_delta: &mut dyn FnMut(StreamDelta<'_>),
    ) {
        // Prompt prefilled `<think>`: everything emitted before `</think>` belongs in `thinking`.
        if !out.text.is_empty() {
            let prev = std::mem::take(&mut out.text);
            out.thinking.push_str(&prev);
        }
        let before = &self.pending[..cpos];
        if !before.is_empty() {
            out.thinking.push_str(before);
            on_delta(StreamDelta::Thinking(before));
        }
        self.pending.drain(..cpos + clen);
        let trimmed_start = self
            .pending
            .len()
            .saturating_sub(self.pending.trim_start_matches(['\r', '\n']).len());
        if trimmed_start > 0 {
            self.pending.drain(..trimmed_start);
        }
    }

    fn finish(&mut self, out: &mut ModelTurnResult, on_delta: &mut dyn FnMut(StreamDelta<'_>)) {
        if self.pending.is_empty() {
            return;
        }
        let tail = std::mem::take(&mut self.pending);
        if self.in_think {
            out.thinking.push_str(&tail);
            on_delta(StreamDelta::Thinking(&tail));
        } else {
            out.text.push_str(&tail);
            on_delta(StreamDelta::Text(&tail));
        }
    }
}

fn find_open_think_tag(s: &str) -> Option<(usize, usize)> {
    let lower = s.to_ascii_lowercase();
    let a = lower.find("<think>").map(|i| (i, 7));
    let b = lower.find("<thought>").map(|i| (i, 9));
    match (a, b) {
        (Some(x), Some(y)) => Some(if x.0 <= y.0 { x } else { y }),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn find_close_think_tag(s: &str) -> Option<(usize, usize)> {
    let lower = s.to_ascii_lowercase();
    let a = lower.find("</think>").map(|i| (i, 8));
    let b = lower.find("</thought>").map(|i| (i, 10));
    match (a, b) {
        (Some(x), Some(y)) => Some(if x.0 <= y.0 { x } else { y }),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

fn partial_tag_suffix_len(s: &str) -> usize {
    let lower = s.to_ascii_lowercase();
    const TAGS: [&str; 4] = ["<think>", "</think>", "<thought>", "</thought>"];
    let max_check = lower.len().min(10);
    for len in (1..=max_check).rev() {
        let start = lower.len() - len;
        if !lower.is_char_boundary(start) {
            continue;
        }
        let suffix = &lower[start..];
        if TAGS.iter().any(|tag| tag.starts_with(suffix)) {
            return len;
        }
    }
    0
}

// ---------------------------------------------------------------------------
// Incremental SSE parser (RFC 8895 / EventSource compatible)
// ---------------------------------------------------------------------------

struct SseEvent {
    data: Vec<u8>,
}

struct SseParser {
    line: Vec<u8>,
    data: Vec<u8>,
    after_cr: bool,
    strip_bom: bool,
}

impl SseParser {
    fn new() -> Self {
        Self {
            line: Vec::new(),
            data: Vec::new(),
            after_cr: false,
            strip_bom: true,
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        for &b in bytes {
            if b == b'\n' && self.after_cr {
                self.after_cr = false;
                continue;
            }
            self.after_cr = b == b'\r';
            if b == b'\n' || b == b'\r' {
                if let Some(ev) = self.flush_line() {
                    events.push(ev);
                }
            } else {
                self.line.push(b);
            }
        }
        events
    }

    fn finish(&mut self) -> Option<SseEvent> {
        if !self.line.is_empty()
            && let Some(ev) = self.flush_line()
        {
            return Some(ev);
        }
        if !self.data.is_empty() {
            return Some(SseEvent {
                data: std::mem::take(&mut self.data),
            });
        }
        None
    }

    fn flush_line(&mut self) -> Option<SseEvent> {
        let mut line = std::mem::take(&mut self.line);
        if self.strip_bom {
            self.strip_bom = false;
            if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
                line.drain(..3);
            }
        }
        if line.is_empty() {
            if self.data.is_empty() {
                return None;
            }
            return Some(SseEvent {
                data: std::mem::take(&mut self.data),
            });
        }
        if let Some(rest) = line.strip_prefix(b"data:") {
            let value = rest.strip_prefix(b" ").unwrap_or(rest);
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Pure-std streaming loopback HTTP/1.1 client (no external crates)
// ---------------------------------------------------------------------------

struct ParsedLoopback {
    host_header: String,
    addrs: Vec<SocketAddr>,
    path: String,
}

fn parse_loopback_http(url: &str) -> Result<ParsedLoopback> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .or_else(|| url.trim().strip_prefix("HTTP://"))
        .context("expected http:// loopback URL")?;
    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    ensure!(
        !authority.contains('@') && !authority.is_empty(),
        "invalid loopback authority"
    );
    let (display_host, resolve_host, port) = if let Some(after) = authority.strip_prefix('[') {
        let close = after.find(']').context("unclosed IPv6 bracket")?;
        let inner = &after[..close];
        ensure!(inner == "::1", "only [::1] IPv6 loopback is permitted");
        let port = parse_port(&after[close + 1..])?;
        ("[::1]".to_owned(), "::1", port)
    } else {
        let (h, tail) = match authority.find(':') {
            Some(c) => (&authority[..c], &authority[c..]),
            None => (authority, ""),
        };
        let port = parse_port(tail)?;
        if h == "127.0.0.1" {
            ("127.0.0.1".to_owned(), "127.0.0.1", port)
        } else if h.eq_ignore_ascii_case("localhost") {
            ("localhost".to_owned(), "localhost", port)
        } else {
            bail!("non-loopback HTTP host '{h}' rejected");
        }
    };

    let mut addrs = Vec::new();
    for addr in (resolve_host, port).to_socket_addrs()? {
        ensure!(addr.ip().is_loopback(), "host resolved outside loopback");
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    ensure!(!addrs.is_empty(), "failed to resolve loopback address");
    let host_header = if port == 80 {
        display_host
    } else {
        format!("{display_host}:{port}")
    };
    Ok(ParsedLoopback {
        host_header,
        addrs,
        path: path_raw.to_owned(),
    })
}

fn parse_port(tail: &str) -> Result<u16> {
    if tail.is_empty() {
        return Ok(80);
    }
    let port_str = tail.strip_prefix(':').context("invalid port syntax")?;
    let port: u16 = port_str.parse().context("invalid port number")?;
    ensure!(port != 0, "port must not be zero");
    Ok(port)
}

fn loopback_post_stream(
    req: &HttpStreamRequest,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<HttpStreamOutcome> {
    let parsed = parse_loopback_http(&req.url)?;
    let deadline = Instant::now() + Duration::from_secs(req.timeout_secs.max(5));

    let mut last_err = None;
    let mut stream_opt = None;
    for addr in &parsed.addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(5)) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }
    let mut stream = stream_opt.ok_or_else(|| {
        last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("failed to connect to loopback provider"))
    })?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;

    let mut wire = Vec::with_capacity(512 + req.body.len());
    write!(
        wire,
        "POST {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        parsed.path,
        parsed.host_header,
        req.body.len()
    )?;
    for (k, v) in &req.headers {
        ensure!(
            !k.bytes().any(|b| b == b'\r' || b == b'\n')
                && !v.bytes().any(|b| b == b'\r' || b == b'\n'),
            "header contains newline"
        );
        write!(wire, "{k}: {v}\r\n")?;
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(&req.body);
    stream.write_all(&wire)?;
    stream.flush()?;

    // Read response headers.
    let mut header_buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(HttpStreamOutcome {
                status: 0,
                content_type: None,
            });
        }
        ensure!(Instant::now() < deadline, "loopback provider timed out");
        match stream.read(&mut tmp) {
            Ok(0) => bail!("unexpected EOF reading response headers"),
            Ok(n) => {
                header_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_header_end(&header_buf) {
                    header_end = pos;
                    break;
                }
                ensure!(header_buf.len() <= 64 * 1024, "response headers too large");
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        }
    }

    let head_str =
        std::str::from_utf8(&header_buf[..header_end]).context("non-UTF8 HTTP response headers")?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().context("missing HTTP status line")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("invalid HTTP status code")?;
    if (300..400).contains(&status) {
        bail!("provider redirected request (HTTP {status}); configure final URL directly");
    }

    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    let mut content_type: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            } else if key == "content-length" {
                content_length = val.parse().ok();
            } else if key == "content-type" {
                content_type = Some(val.to_owned());
            }
        }
    }

    let leftover = &header_buf[header_end + 4..];
    if chunked {
        stream_chunked_body(&mut stream, leftover, deadline, cancel, on_chunk)?;
    } else if let Some(mut remaining) = content_length {
        if !leftover.is_empty() {
            let take = leftover.len().min(remaining);
            remaining -= take;
            if !on_chunk(&leftover[..take])? {
                return Ok(HttpStreamOutcome {
                    status,
                    content_type,
                });
            }
        }
        while remaining > 0 {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            ensure!(Instant::now() < deadline, "loopback stream timed out");
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let take = n.min(remaining);
                    remaining -= take;
                    if !on_chunk(&tmp[..take])? {
                        break;
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    } else {
        if !leftover.is_empty() && !on_chunk(leftover)? {
            return Ok(HttpStreamOutcome {
                status,
                content_type,
            });
        }
        loop {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            ensure!(Instant::now() < deadline, "loopback stream timed out");
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    if !on_chunk(&tmp[..n])? {
                        break;
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    Ok(HttpStreamOutcome {
        status,
        content_type,
    })
}

fn stream_chunked_body(
    stream: &mut TcpStream,
    initial: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let mut buf = initial.to_vec();
    let mut tmp = [0u8; 4096];

    loop {
        // Ensure we have a chunk-size line terminated by CRLF.
        let line_end = loop {
            if let Some(pos) = find_crlf(&buf) {
                break pos;
            }
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "chunked stream timed out");
            match stream.read(&mut tmp) {
                Ok(0) => return Ok(()),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        };

        let size_line = std::str::from_utf8(&buf[..line_end])
            .context("invalid chunked size line")?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let mut chunk_remaining =
            usize::from_str_radix(size_line, 16).context("invalid hex chunk size")?;
        buf.drain(..line_end + 2);
        if chunk_remaining == 0 {
            return Ok(());
        }

        // Stream chunk payload immediately as bytes arrive.
        while chunk_remaining > 0 {
            if !buf.is_empty() {
                let take = buf.len().min(chunk_remaining);
                let slice: Vec<u8> = buf.drain(..take).collect();
                chunk_remaining -= take;
                if !on_chunk(&slice)? {
                    return Ok(());
                }
                continue;
            }
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "chunked body timed out");
            match stream.read(&mut tmp) {
                Ok(0) => bail!("unexpected EOF inside HTTP chunk"),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }

        // Consume trailing CRLF after chunk payload.
        while buf.len() < 2 {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            match stream.read(&mut tmp) {
                Ok(0) => return Ok(()),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
        if buf.starts_with(b"\r\n") {
            buf.drain(..2);
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn sanitize_error_body(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = compact.chars().take(240).collect();
    if out.is_empty() {
        out = "provider rejected request".to_owned();
    }
    out
}
