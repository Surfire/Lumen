//! Unified LLM streaming provider adapter (OpenAI Chat Completions + Anthropic Messages)
//! over a minimal pluggable `HttpTransport`.
//!
//! - Loopback (`http://127.0.0.1`, `http://localhost`, `http://[::1]`) and opted-in private
//!   LAN `http://` endpoints are handled directly by `lumen_net::LoopbackHttpPool` (pure-std
//!   HTTP/1.1 keep-alive with redirect refusal and resolved-IP policy guard).
//! - Remote `https://` is delegated to the native OS transport callback (`URLSession` on macOS,
//!   `WinHTTP` on Windows) so system proxies, PAC scripts, and enterprise root CAs work natively.

use crate::agent::{
    compaction::ModelMessage,
    types::{
        AgentProviderConfig, ImageAttachment, ProviderApiFormat, ThinkingBlock, ThinkingLevel,
        TokenUsage, ToolCallSpec,
    },
};
use anyhow::{Context, Result, bail, ensure};
use lumen_net::{LocalHttpPolicy, LoopbackHttpPool, ResponseLimits, sanitize_error_body};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_PREVIEW_BYTES: usize = 8 * 1024;
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 90;

#[derive(Clone, Debug)]
pub struct HttpStreamRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_secs: u64,
    pub local_http_policy: LocalHttpPolicy,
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

impl HttpTransport for lumen_net::PublicHttpClient {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let mut net_req =
            lumen_net::HttpStreamRequest::post(&req.url, req.headers.clone(), req.body.clone());
        net_req.timeout_secs = req.timeout_secs.max(5);
        net_req.max_response_bytes = MAX_RESPONSE_BYTES;
        net_req.local_http_policy = req.local_http_policy;
        let outcome = lumen_net::HttpTransport::post_stream(self, &net_req, cancel, on_chunk)?;
        Ok(HttpStreamOutcome {
            status: outcome.status,
            content_type: outcome.content_type,
        })
    }
}

/// Routes local/LAN `http://` to `lumen_net::LoopbackHttpPool` (enforcing per-request
/// [`LocalHttpPolicy`], redirect refusal, and resolved-IP validation) and remote `https://`
/// to an optional native host transport (`URLSession`, `WinHTTP`, or `PublicHttpClient`).
pub struct HybridHttpTransport {
    local_pool: LoopbackHttpPool,
    remote: Option<Arc<dyn HttpTransport>>,
}

impl HybridHttpTransport {
    pub fn new(remote: Option<Arc<dyn HttpTransport>>) -> Self {
        let limits = ResponseLimits {
            label: "local provider",
            max_body: MAX_RESPONSE_BYTES,
            reject_redirects: true,
            ..ResponseLimits::default()
        };
        Self {
            local_pool: LoopbackHttpPool::new(8, limits),
            remote,
        }
    }

    /// Creates a [`HybridHttpTransport`] wired with [`lumen_net::PublicHttpClient`]
    /// so standalone headless CLI calls support both local/LAN HTTP and public HTTPS.
    pub fn new_with_public_https() -> Result<Self> {
        Ok(Self::new(Some(Arc::new(
            lumen_net::PublicHttpClient::new()?
        ))))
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
            let mut net_req =
                lumen_net::HttpStreamRequest::post(&req.url, req.headers.clone(), req.body.clone());
            net_req.timeout_secs = req.timeout_secs.max(5);
            net_req.max_response_bytes = MAX_RESPONSE_BYTES;
            let outcome = self.local_pool.post_stream_with_policy(
                &net_req,
                req.local_http_policy,
                cancel,
                on_chunk,
            )?;
            return Ok(HttpStreamOutcome {
                status: outcome.status,
                content_type: outcome.content_type,
            });
        }
        if lower.starts_with("https://") {
            let Some(remote) = &self.remote else {
                bail!("HTTPS provider requires native host transport (URLSession / WinHTTP)");
            };
            return remote.post_stream(req, cancel, on_chunk);
        }
        bail!("unsupported provider URL scheme; use https:// or local http://");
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
    pub thinking_blocks: Vec<ThinkingBlock>,
    pub tool_calls: Vec<ToolCallSpec>,
    pub finish_reason: Option<String>,
    pub usage: Option<TokenUsage>,
}

pub enum StreamDelta<'a> {
    Text(&'a str),
    Thinking(&'a str),
}

fn to_net_api_format(api_format: ProviderApiFormat) -> lumen_net::ProviderApiFormat {
    match api_format {
        ProviderApiFormat::OpenAiChat => lumen_net::ProviderApiFormat::OpenAiChat,
        ProviderApiFormat::AnthropicMessages => lumen_net::ProviderApiFormat::AnthropicMessages,
    }
}

pub fn is_loopback_base_url(raw: &str) -> bool {
    lumen_net::is_loopback_base_url(raw)
}

pub fn is_allowed_http_base_url(raw: &str, policy: LocalHttpPolicy) -> bool {
    lumen_net::is_allowed_http_base_url(raw, policy)
}

pub fn normalize_provider_endpoint_with_policy(
    base_url: &str,
    api_format: ProviderApiFormat,
    policy: LocalHttpPolicy,
) -> Result<String> {
    lumen_net::normalize_provider_endpoint_with_policy(
        base_url,
        to_net_api_format(api_format),
        policy,
    )
}

pub fn normalize_provider_endpoint(
    base_url: &str,
    api_format: ProviderApiFormat,
) -> Result<String> {
    normalize_provider_endpoint_with_policy(base_url, api_format, LocalHttpPolicy::LoopbackOnly)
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
    stream_model_turn_with_cache_key(
        transport,
        provider,
        system_prompt,
        history,
        tools,
        thinking_level,
        None,
        cancel,
        on_delta,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn stream_model_turn_with_cache_key(
    transport: &dyn HttpTransport,
    provider: &AgentProviderConfig,
    system_prompt: &str,
    history: &[ModelMessage],
    tools: &[ToolSchema],
    thinking_level: ThinkingLevel,
    prompt_cache_key: Option<&str>,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<ModelTurnResult> {
    let model = provider.model.trim();
    ensure!(!model.is_empty(), "provider model must not be empty");
    let url = normalize_provider_endpoint_with_policy(
        &provider.base_url,
        provider.api_format,
        provider.local_http_policy(),
    )?;

    match provider.api_format {
        ProviderApiFormat::OpenAiChat => stream_openai_turn(
            transport,
            &url,
            provider,
            system_prompt,
            history,
            tools,
            thinking_level,
            prompt_cache_key,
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

fn openai_image_block(img: &ImageAttachment) -> Value {
    json!({
        "type": "image_url",
        "image_url": {
            "url": format!("data:{};base64,{}", img.media_type, img.base64_data),
        }
    })
}

fn anthropic_image_block(img: &ImageAttachment) -> Value {
    json!({
        "type": "image",
        "source": {
            "type": "base64",
            "media_type": img.media_type,
            "data": img.base64_data,
        }
    })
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
    prompt_cache_key: Option<&str>,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<ModelTurnResult> {
    let mut messages = Vec::with_capacity(history.len() + 2);
    messages.push(json!({
        "role": "system",
        "content": system_prompt,
    }));

    let mut pending_tool_images: Vec<ImageAttachment> = Vec::new();
    let flush_tool_images = |pending: &mut Vec<ImageAttachment>, msgs: &mut Vec<Value>| {
        if !pending.is_empty() {
            let mut parts = vec![json!({
                "type": "text",
                "text": "Visual image attachment(s) returned by the preceding tool call(s)."
            })];
            for img in std::mem::take(pending) {
                parts.push(openai_image_block(&img));
            }
            msgs.push(json!({
                "role": "user",
                "content": parts,
            }));
        }
    };

    for m in history {
        if m.role == "tool" {
            messages.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                "content": m.content,
            }));
            if !m.images.is_empty() {
                pending_tool_images.extend(m.images.iter().cloned());
            }
            continue;
        }
        flush_tool_images(&mut pending_tool_images, &mut messages);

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
        } else if m.role == "user" && !m.images.is_empty() {
            let mut parts = Vec::with_capacity(m.images.len() + 1);
            if !m.content.is_empty() {
                parts.push(json!({ "type": "text", "text": m.content }));
            }
            for img in &m.images {
                parts.push(openai_image_block(img));
            }
            messages.push(json!({
                "role": "user",
                "content": parts,
            }));
        } else {
            messages.push(json!({
                "role": m.role,
                "content": m.content,
            }));
        }
    }
    flush_tool_images(&mut pending_tool_images, &mut messages);

    let mut payload = json!({
        "model": provider.model.trim(),
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some(key) = prompt_cache_key.map(str::trim).filter(|k| !k.is_empty()) {
        payload["prompt_cache_key"] = Value::String(key.to_owned());
    }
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
    let is_local_http = is_allowed_http_base_url(&provider.base_url, provider.local_http_policy());
    match thinking_level {
        ThinkingLevel::Auto => {}
        ThinkingLevel::Off => {
            payload["reasoning_effort"] = Value::String("none".to_owned());
            if is_local_http {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": false });
            }
        }
        ThinkingLevel::Low => {
            payload["reasoning_effort"] = Value::String("low".to_owned());
            if is_local_http {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": true });
            }
        }
        ThinkingLevel::Medium => {
            payload["reasoning_effort"] = Value::String("medium".to_owned());
            if is_local_http {
                payload["chat_template_kwargs"] = json!({ "enable_thinking": true });
            }
        }
        ThinkingLevel::High => {
            payload["reasoning_effort"] = Value::String("high".to_owned());
            if is_local_http {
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
        local_http_policy: provider.local_http_policy(),
    };

    let mut sse = SseParser::new();
    let mut think_splitter = ThinkTagSplitter::new();
    let mut sniffing_sse: Option<bool> = None;
    let mut raw_buf = Vec::new();
    let mut error_preview_buf = Vec::new();
    let mut stream_err: Option<anyhow::Error> = None;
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
        // Always capture leading bytes for non-2xx HTML/text/JSON error reporting before SSE sniffing.
        if error_preview_buf.len() < MAX_ERROR_PREVIEW_BYTES {
            let take = (MAX_ERROR_PREVIEW_BYTES - error_preview_buf.len()).min(chunk.len());
            error_preview_buf.extend_from_slice(&chunk[..take]);
        }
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
            match process_openai_sse_event(
                &event.data,
                &mut out,
                &mut partial_calls,
                &mut think_splitter,
                &mut done_seen,
                on_delta,
            ) {
                Ok(true) => return Ok(false),
                Ok(false) => {}
                Err(err) => {
                    stream_err = Some(err);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    })?;

    if cancel.load(Ordering::Acquire) {
        return Ok(out);
    }

    if !(200..300).contains(&outcome.status) {
        let preview = sanitize_error_body(if !raw_buf.is_empty() {
            &raw_buf
        } else {
            &error_preview_buf
        });
        bail!("HTTP {}: {}", outcome.status, preview);
    }
    if let Some(err) = stream_err {
        return Err(err);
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

fn extract_openai_error_message(val: &Value) -> Option<String> {
    let err = val.get("error").filter(|v| !v.is_null())?;
    if let Some(msg) = err
        .get("message")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return Some(msg.to_owned());
    }
    if let Some(s) = err.as_str().filter(|s| !s.trim().is_empty()) {
        return Some(s.to_owned());
    }
    Some(err.to_string())
}

fn parse_openai_usage(usage: &Value) -> Option<TokenUsage> {
    let p = usage.get("prompt_tokens").and_then(Value::as_u64)?;
    let c = usage.get("completion_tokens").and_then(Value::as_u64)?;
    let cached = usage
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| usage.get("prompt_cache_hit_tokens").and_then(Value::as_u64))
        .unwrap_or(0);
    Some(TokenUsage {
        prompt_tokens: p,
        completion_tokens: c,
        cache_read_input_tokens: cached,
        cache_creation_input_tokens: 0,
    })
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
    if let Some(err_msg) = extract_openai_error_message(&val) {
        bail!("{err_msg}");
    }
    if let Some(usage) = val.get("usage").and_then(parse_openai_usage) {
        out.usage = Some(usage);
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
    if let Some(err_msg) = extract_openai_error_message(&val) {
        bail!("{err_msg}");
    }
    if let Some(usage) = val.get("usage").and_then(parse_openai_usage) {
        out.usage = Some(usage);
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
            let content_val = if m.images.is_empty() {
                Value::String(m.content.clone())
            } else {
                let mut blocks = Vec::with_capacity(m.images.len() + 1);
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                for img in &m.images {
                    blocks.push(anthropic_image_block(img));
                }
                Value::Array(blocks)
            };
            pending_tool_results.push(json!({
                "type": "tool_result",
                "tool_use_id": m.tool_call_id.as_deref().unwrap_or("toolu_0"),
                "content": content_val,
            }));
            continue;
        }
        // If a user turn immediately follows tool results (e.g. step-limit synthesis or follow-up),
        // combine them into a single Anthropic `user` message to preserve strict role alternation.
        if m.role == "user" && !pending_tool_results.is_empty() {
            let mut blocks = std::mem::take(&mut pending_tool_results);
            if !m.content.is_empty() {
                blocks.push(json!({ "type": "text", "text": m.content }));
            }
            for img in &m.images {
                blocks.push(anthropic_image_block(img));
            }
            messages.push(json!({ "role": "user", "content": blocks }));
            continue;
        }
        flush_tool_results(&mut pending_tool_results, &mut messages);
        if m.role == "assistant" && (!m.tool_calls.is_empty() || !m.thinking_blocks.is_empty()) {
            let mut blocks = Vec::new();
            // Anthropic requires thinking / redacted_thinking blocks to precede text & tool_use blocks.
            for tb in &m.thinking_blocks {
                match tb {
                    ThinkingBlock::Thinking {
                        thinking,
                        signature,
                    } => {
                        let mut obj = json!({
                            "type": "thinking",
                            "thinking": thinking,
                        });
                        if let Some(sig) = signature.as_deref().filter(|s| !s.is_empty()) {
                            obj["signature"] = Value::String(sig.to_owned());
                        }
                        blocks.push(obj);
                    }
                    ThinkingBlock::RedactedThinking { data } => {
                        blocks.push(json!({
                            "type": "redacted_thinking",
                            "data": data,
                        }));
                    }
                }
            }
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
        } else if m.role == "user" && !m.images.is_empty() {
            let mut blocks = Vec::with_capacity(m.images.len() + 1);
            if !m.content.is_empty() {
                blocks.push(json!({ "type": "text", "text": m.content }));
            }
            for img in &m.images {
                blocks.push(anthropic_image_block(img));
            }
            messages.push(json!({ "role": "user", "content": blocks }));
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

    // Tag the last pre-turn history checkpoint with Anthropic ephemeral prompt cache_control.
    if messages.len() >= 2 {
        let pre_len = messages.len() - 1;
        tag_anthropic_cache_checkpoint(&mut messages[..pre_len]);
    }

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
    let system_blocks = vec![json!({
        "type": "text",
        "text": system_prompt,
        "cache_control": { "type": "ephemeral" },
    })];
    let mut payload = json!({
        "model": provider.model.trim(),
        "max_tokens": max_tokens,
        "system": system_blocks,
        "messages": messages,
        "stream": true,
    });
    if let Some(thinking) = thinking_cfg {
        payload["thinking"] = thinking;
    }
    if !tools.is_empty() {
        let mut tool_defs: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
        if let Some(last) = tool_defs.last_mut() {
            last["cache_control"] = json!({ "type": "ephemeral" });
        }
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
        local_http_policy: provider.local_http_policy(),
    };

    let mut sse = SseParser::new();
    let mut sniffing_sse: Option<bool> = None;
    let mut raw_buf = Vec::new();
    let mut error_preview_buf = Vec::new();
    let mut stream_err: Option<anyhow::Error> = None;
    let mut total_bytes = 0usize;
    let mut out = ModelTurnResult::default();
    let mut partial_calls: BTreeMap<usize, ToolCallSpec> = BTreeMap::new();
    let mut partial_thinking: BTreeMap<usize, ThinkingBlock> = BTreeMap::new();

    let outcome = transport.post_stream(&req, cancel, &mut |chunk| {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        total_bytes = total_bytes.saturating_add(chunk.len());
        ensure!(
            total_bytes <= MAX_RESPONSE_BYTES,
            "provider response exceeded {MAX_RESPONSE_BYTES} byte limit"
        );
        if error_preview_buf.len() < MAX_ERROR_PREVIEW_BYTES {
            let take = (MAX_ERROR_PREVIEW_BYTES - error_preview_buf.len()).min(chunk.len());
            error_preview_buf.extend_from_slice(&chunk[..take]);
        }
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
            match process_anthropic_sse_event(
                &ev.data,
                &mut out,
                &mut partial_calls,
                &mut partial_thinking,
                on_delta,
            ) {
                Ok(true) => return Ok(false),
                Ok(false) => {}
                Err(err) => {
                    stream_err = Some(err);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    })?;

    if cancel.load(Ordering::Acquire) {
        return Ok(out);
    }
    if !(200..300).contains(&outcome.status) {
        let preview = sanitize_error_body(if !raw_buf.is_empty() {
            &raw_buf
        } else {
            &error_preview_buf
        });
        bail!("HTTP {}: {}", outcome.status, preview);
    }
    if let Some(err) = stream_err {
        return Err(err);
    }
    if sniffing_sse == Some(false) {
        parse_anthropic_json_reply(&raw_buf, &mut out, on_delta)?;
    } else if let Some(tail) = sse.finish() {
        let _ = process_anthropic_sse_event(
            &tail.data,
            &mut out,
            &mut partial_calls,
            &mut partial_thinking,
            on_delta,
        )?;
    }
    if !partial_thinking.is_empty() {
        out.thinking_blocks = partial_thinking.into_values().collect();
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

/// Attaches `cache_control: {"type": "ephemeral"}` to the last cacheable (non-thinking)
/// content block in the pre-turn history slice.
fn tag_anthropic_cache_checkpoint(pre_turn: &mut [Value]) {
    for msg in pre_turn.iter_mut().rev() {
        let Some(content) = msg.get_mut("content") else {
            continue;
        };
        if let Some(text) = content.as_str() {
            if !text.is_empty() {
                *content = json!([{
                    "type": "text",
                    "text": text,
                    "cache_control": { "type": "ephemeral" },
                }]);
                return;
            }
        } else if let Some(blocks) = content.as_array_mut() {
            for blk in blocks.iter_mut().rev() {
                let kind = blk.get("type").and_then(Value::as_str).unwrap_or("");
                if !matches!(kind, "thinking" | "redacted_thinking") {
                    blk["cache_control"] = json!({ "type": "ephemeral" });
                    return;
                }
            }
        }
    }
}

fn merge_anthropic_usage(usage_obj: &Value, out: &mut ModelTurnResult) {
    let usage = out.usage.get_or_insert_with(TokenUsage::default);
    if let Some(inp) = usage_obj.get("input_tokens").and_then(Value::as_u64) {
        usage.prompt_tokens = inp;
    }
    if let Some(out_tok) = usage_obj.get("output_tokens").and_then(Value::as_u64) {
        usage.completion_tokens = out_tok;
    }
    if let Some(read_tok) = usage_obj
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
    {
        usage.cache_read_input_tokens = read_tok;
    }
    if let Some(create_tok) = usage_obj
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
    {
        usage.cache_creation_input_tokens = create_tok;
    }
}

fn process_anthropic_sse_event(
    data: &[u8],
    out: &mut ModelTurnResult,
    partial_calls: &mut BTreeMap<usize, ToolCallSpec>,
    partial_thinking: &mut BTreeMap<usize, ThinkingBlock>,
    on_delta: &mut dyn FnMut(StreamDelta<'_>),
) -> Result<bool> {
    let val: Value = serde_json::from_slice(data).context("invalid Anthropic SSE JSON")?;
    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "message_start" => {
            if let Some(u) = val.get("message").and_then(|m| m.get("usage")) {
                merge_anthropic_usage(u, out);
            }
        }
        "content_block_start" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(block) = val.get("content_block") {
                match block.get("type").and_then(Value::as_str).unwrap_or("") {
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
                    "thinking" => {
                        let initial = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let sig = block
                            .get("signature")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        if !initial.is_empty() {
                            out.thinking.push_str(&initial);
                            on_delta(StreamDelta::Thinking(&initial));
                        }
                        partial_thinking.insert(
                            idx,
                            ThinkingBlock::Thinking {
                                thinking: initial,
                                signature: sig,
                            },
                        );
                    }
                    "redacted_thinking" => {
                        let data = block
                            .get("data")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        partial_thinking.insert(idx, ThinkingBlock::RedactedThinking { data });
                    }
                    _ => {}
                }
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
                            let entry = partial_thinking.entry(idx).or_insert_with(|| {
                                ThinkingBlock::Thinking {
                                    thinking: String::new(),
                                    signature: None,
                                }
                            });
                            if let ThinkingBlock::Thinking { thinking, .. } = entry {
                                thinking.push_str(t);
                            }
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig_part) = delta.get("signature").and_then(Value::as_str)
                            && !sig_part.is_empty()
                        {
                            let entry = partial_thinking.entry(idx).or_insert_with(|| {
                                ThinkingBlock::Thinking {
                                    thinking: String::new(),
                                    signature: None,
                                }
                            });
                            if let ThinkingBlock::Thinking { signature, .. } = entry {
                                signature.get_or_insert_with(String::new).push_str(sig_part);
                            }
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
            if let Some(u) = val.get("usage") {
                merge_anthropic_usage(u, out);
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
    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Anthropic error");
        bail!("{msg}");
    }
    if let Some(u) = val.get("usage") {
        merge_anthropic_usage(u, out);
    }
    if let Some(blocks) = val.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "thinking" => {
                    let t = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let sig = block
                        .get("signature")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    if !t.is_empty() {
                        out.thinking.push_str(&t);
                        on_delta(StreamDelta::Thinking(&t));
                    }
                    out.thinking_blocks.push(ThinkingBlock::Thinking {
                        thinking: t,
                        signature: sig,
                    });
                }
                "redacted_thinking" => {
                    let data = block
                        .get("data")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    out.thinking_blocks
                        .push(ThinkingBlock::RedactedThinking { data });
                }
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
