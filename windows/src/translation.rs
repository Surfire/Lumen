//! OpenAI-compatible AI translation and quick-answer client with SSE streaming.

use crate::protocol::{TranslationProviderView, TranslationStateView};
use anyhow::{Context, Result, bail, ensure};
use lumen::LocalHttpPolicy;
use lumen::local_openai::{
    ValidatedEndpoint, validate_local_http_url, validate_local_http_url_syntax,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Maximum buffered/streamed response size (`512 KiB`).
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_INPUT_BYTES: usize = 16_384;
const MAX_URL_BYTES: usize = 1024;
const MAX_MODEL_BYTES: usize = 512;
const MAX_KEY_BYTES: usize = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_SLICE: Duration = Duration::from_millis(50);

/// Validated remote HTTPS or local loopback HTTP endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidatedAiEndpoint {
    LocalHttp {
        host: String,
        addrs: Vec<SocketAddr>,
        base_path: String,
    },
    Https {
        host: String,
        port: u16,
        base_path: String,
    },
}

impl ValidatedAiEndpoint {
    /// Returns the HTTP request path for `leaf` (`"models"` or `"chat/completions"`).
    pub fn route(&self, leaf: &str) -> String {
        let base = match self {
            Self::LocalHttp { base_path, .. } | Self::Https { base_path, .. } => base_path,
        };
        if base == "/v1" || base.ends_with("/v1") {
            format!("{base}/{leaf}")
        } else if base.is_empty() {
            format!("/v1/{leaf}")
        } else {
            format!("{base}/{leaf}")
        }
    }

    fn host_header(&self) -> String {
        match self {
            Self::LocalHttp { host, addrs, .. } => {
                let port = addrs.first().map_or(80, SocketAddr::port);
                if port == 80 {
                    host.clone()
                } else {
                    format!("{host}:{port}")
                }
            }
            Self::Https { host, port, .. } => {
                if *port == 443 {
                    host.clone()
                } else {
                    format!("{host}:{port}")
                }
            }
        }
    }
}

enum EndpointPreamble<'a> {
    Https(ValidatedAiEndpoint),
    LocalHttp(&'a str),
}

fn validate_endpoint_preamble(raw: &str) -> Result<EndpointPreamble<'_>> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "AI endpoint URL must not be empty");
    ensure!(
        trimmed.len() <= MAX_URL_BYTES,
        "AI endpoint URL exceeds {MAX_URL_BYTES} bytes"
    );
    ensure!(
        !trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "AI endpoint URL contains disallowed characters"
    );
    ensure!(
        !trimmed.contains('?') && !trimmed.contains('#'),
        "AI endpoint URL must not contain query or fragment components"
    );

    let (scheme, rest) = trimmed
        .split_once("://")
        .context("AI endpoint URL must include http:// or https://")?;

    if scheme.eq_ignore_ascii_case("https") {
        let (authority, raw_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        ensure!(
            !authority.is_empty(),
            "HTTPS endpoint URL is missing a host"
        );
        ensure!(
            !authority.contains('@'),
            "HTTPS endpoint URL must not contain userinfo"
        );
        let (host, port) = parse_https_authority(authority)?;
        let base_path = normalize_https_base_path(raw_path)?;
        return Ok(EndpointPreamble::Https(ValidatedAiEndpoint::Https {
            host,
            port,
            base_path,
        }));
    }

    if scheme.eq_ignore_ascii_case("unix") {
        bail!("unix:// socket endpoints are not supported for AI providers");
    }

    Ok(EndpointPreamble::LocalHttp(trimmed))
}

/// Validates an OpenAI-compatible provider base URL syntactically under `policy` without
/// performing synchronous DNS/mDNS resolution (suitable for foreground Settings save).
///
/// - Remote endpoints MUST use `https://`.
/// - Plaintext `http://` endpoints are validated via `validate_local_http_url_syntax`
///   (loopback-only by default, or RFC 1918 / IPv6 ULA / `.local` mDNS when opted in).
/// - Rejects `unix://` sockets, public HTTP hosts, and malformed URLs.
pub fn validate_endpoint_syntax_with_policy(raw: &str, policy: LocalHttpPolicy) -> Result<()> {
    match validate_endpoint_preamble(raw)? {
        EndpointPreamble::Https(_) => Ok(()),
        EndpointPreamble::LocalHttp(trimmed) => validate_local_http_url_syntax(trimmed, policy),
    }
}

/// Validates an OpenAI-compatible provider base URL under the default strict loopback policy.
///
/// - Local endpoints are validated via `lumen::local_openai::validate_local_http_url`
///   (`http://127.0.0.1`, `http://localhost`, `http://[::1]`), rejecting `unix://` sockets
///   and non-loopback `http://` hosts.
/// - Remote endpoints MUST use `https://`.
pub fn validate_endpoint(raw: &str) -> Result<ValidatedAiEndpoint> {
    validate_endpoint_with_policy(raw, LocalHttpPolicy::LoopbackOnly)
}

/// Validates an OpenAI-compatible provider base URL under an explicit [`LocalHttpPolicy`].
///
/// - Remote endpoints MUST use `https://`.
/// - Plaintext `http://` endpoints are validated via `lumen::local_openai::validate_local_http_url`
///   (loopback-only by default, or RFC 1918 / IPv6 ULA / `.local` mDNS when opted in, with
///   DNS-resolved IP enforcement and zero `unix://` support).
pub fn validate_endpoint_with_policy(
    raw: &str,
    policy: LocalHttpPolicy,
) -> Result<ValidatedAiEndpoint> {
    match validate_endpoint_preamble(raw)? {
        EndpointPreamble::Https(ep) => Ok(ep),
        EndpointPreamble::LocalHttp(trimmed) => match validate_local_http_url(trimmed, policy)? {
            ValidatedEndpoint::Http {
                host,
                addrs,
                base_path,
            } => Ok(ValidatedAiEndpoint::LocalHttp {
                host,
                addrs,
                base_path,
            }),
            ValidatedEndpoint::Unix { .. } => {
                bail!("unix:// socket endpoints are not supported for AI providers")
            }
        },
    }
}

fn parse_https_authority(authority: &str) -> Result<(String, u16)> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .context("unterminated IPv6 bracket in HTTPS URL")?;
        let inner = &after_open[..close];
        ensure!(!inner.is_empty(), "empty IPv6 host in HTTPS URL");
        let tail = &after_open[close + 1..];
        let port = parse_https_port(tail)?;
        Ok((format!("[{inner}]"), port))
    } else {
        ensure!(
            !authority.contains('[') && !authority.contains(']'),
            "malformed brackets in HTTPS host"
        );
        let (host, tail) = match authority.find(':') {
            Some(colon) => (&authority[..colon], &authority[colon..]),
            None => (authority, ""),
        };
        ensure!(!host.is_empty(), "empty host in HTTPS URL");
        let port = parse_https_port(tail)?;
        Ok((host.to_ascii_lowercase(), port))
    }
}

fn parse_https_port(tail: &str) -> Result<u16> {
    if tail.is_empty() {
        return Ok(443);
    }
    let port_str = tail
        .strip_prefix(':')
        .context("unexpected trailing authority characters")?;
    ensure!(
        !port_str.is_empty() && port_str.bytes().all(|b| b.is_ascii_digit()),
        "invalid port '{port_str}' in HTTPS URL"
    );
    let port: u16 = port_str.parse().context("HTTPS port out of range")?;
    ensure!(port != 0, "HTTPS port must not be 0");
    Ok(port)
}

fn normalize_https_base_path(raw: &str) -> Result<String> {
    if raw.is_empty() || raw == "/" {
        return Ok("/v1".to_string());
    }
    ensure!(
        !raw.split('/').any(|seg| seg == ".."),
        "HTTPS endpoint path must not contain '..'"
    );
    Ok(raw.trim_end_matches('/').to_string())
}

fn validate_api_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty() && key.len() <= MAX_KEY_BYTES,
        "API key must be 1..={MAX_KEY_BYTES} bytes"
    );
    ensure!(
        key.bytes().all(|b| (33..=126).contains(&b)),
        "API key must contain printable ASCII without whitespace"
    );
    Ok(())
}

fn validate_model_id(model: &str) -> Result<&str> {
    let trimmed = model.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= MAX_MODEL_BYTES
            && !trimmed.chars().any(char::is_control),
        "Enter a valid non-empty model ID"
    );
    Ok(trimmed)
}

/// Incremental SSE (`text/event-stream`) line/event frame parser.
///
/// Strips an optional leading UTF-8 BOM, normalizes CR/LF/CRLF line endings,
/// coalesces `data:` lines per event, and emits complete event payloads on blank lines.
#[derive(Clone, Debug)]
pub struct SseLineParser {
    line: Vec<u8>,
    event: Vec<u8>,
    after_cr: bool,
    strip_leading_bom: bool,
}

impl Default for SseLineParser {
    fn default() -> Self {
        Self::new(true)
    }
}

impl SseLineParser {
    pub fn new(strip_leading_bom: bool) -> Self {
        Self {
            line: Vec::new(),
            event: Vec::new(),
            after_cr: false,
            strip_leading_bom,
        }
    }

    /// Pushes a single byte and returns a completed SSE `data:` payload when an event ends.
    pub fn push_byte(&mut self, byte: u8) -> Option<Vec<u8>> {
        let was_cr = self.after_cr;
        self.after_cr = byte == b'\r';
        if byte == b'\n' && was_cr {
            return None;
        }
        if byte != b'\n' && byte != b'\r' {
            self.line.push(byte);
            return None;
        }
        self.finish_line()
    }

    /// Pushes a byte slice and returns all completed SSE event payloads.
    pub fn push_chunk(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut events = Vec::new();
        for &b in bytes {
            if let Some(ev) = self.push_byte(b) {
                events.push(ev);
            }
        }
        events
    }

    /// Flushes any trailing buffered `data:` line at EOF.
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        if !self.line.is_empty()
            && let Some(ev) = self.finish_line()
        {
            return Some(ev);
        }
        if !self.event.is_empty() {
            return Some(std::mem::take(&mut self.event));
        }
        None
    }

    fn finish_line(&mut self) -> Option<Vec<u8>> {
        let mut line = std::mem::take(&mut self.line);
        if self.strip_leading_bom {
            self.strip_leading_bom = false;
            if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
                line.drain(..3);
            }
        }
        if line.is_empty() {
            if self.event.is_empty() {
                return None;
            }
            return Some(std::mem::take(&mut self.event));
        }
        if let Some(mut value) = line.strip_prefix(b"data:") {
            if value.first() == Some(&b' ') {
                value = &value[1..];
            }
            if !self.event.is_empty() {
                self.event.push(b'\n');
            }
            self.event.extend_from_slice(value);
        }
        None
    }
}

#[derive(Deserialize)]
struct ModelsEnvelope {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponseChunk {
    #[serde(default)]
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: Option<ChatContent>,
    delta: Option<ChatContent>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatContent {
    content: Option<String>,
}

/// Lists available model IDs from `<base_url>/models` (sorted & deduplicated).
pub fn list_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<String>> {
    list_models_with_policy(base_url, api_key, LocalHttpPolicy::LoopbackOnly)
}

/// Lists available model IDs from `<base_url>/models` under an explicit [`LocalHttpPolicy`].
pub fn list_models_with_policy(
    base_url: &str,
    api_key: Option<&str>,
    policy: LocalHttpPolicy,
) -> Result<Vec<String>> {
    let endpoint = validate_endpoint_with_policy(base_url, policy)?;
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        validate_api_key(key)?;
    }
    let cancel = AtomicBool::new(false);
    let resp = perform_http(
        &endpoint,
        "GET",
        &endpoint.route("models"),
        api_key.map(str::trim).filter(|k| !k.is_empty()),
        None,
        "application/json",
        &cancel,
        |_| Ok(true),
    )?;
    let parsed: ModelsEnvelope =
        serde_json::from_slice(&resp.body).context("invalid /v1/models JSON response")?;
    let mut ids = BTreeSet::new();
    for entry in parsed.data {
        let trimmed = entry.id.trim();
        if !trimmed.is_empty()
            && trimmed.len() <= MAX_MODEL_BYTES
            && !trimmed.chars().any(char::is_control)
        {
            ids.insert(trimmed.to_string());
        }
    }
    Ok(ids.into_iter().collect())
}

/// Verifies connectivity, authentication, and model readiness against `<base_url>/chat/completions`.
pub fn test_provider(base_url: &str, model: &str, api_key: Option<&str>) -> Result<()> {
    test_provider_with_policy(base_url, model, api_key, LocalHttpPolicy::LoopbackOnly)
}

/// Verifies connectivity, authentication, and model readiness under an explicit [`LocalHttpPolicy`].
pub fn test_provider_with_policy(
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    policy: LocalHttpPolicy,
) -> Result<()> {
    let endpoint = validate_endpoint_with_policy(base_url, policy)?;
    let model = validate_model_id(model)?;
    let clean_key = api_key.map(str::trim).filter(|k| !k.is_empty());
    if let Some(key) = clean_key {
        validate_api_key(key)?;
    }

    let req_body = serde_json::to_vec(&ChatRequest {
        model,
        messages: vec![ChatMessage {
            role: "user",
            content: "Reply with OK.",
        }],
        stream: false,
        max_tokens: Some(8),
        temperature: None,
    })?;

    let cancel = AtomicBool::new(false);
    let resp = perform_http(
        &endpoint,
        "POST",
        &endpoint.route("chat/completions"),
        clean_key,
        Some(&req_body),
        "application/json",
        &cancel,
        |_| Ok(true),
    )?;
    let parsed: ChatResponseChunk =
        serde_json::from_slice(&resp.body).context("invalid chat completion response")?;
    ensure!(
        !parsed.choices.is_empty(),
        "provider returned empty choices array"
    );
    Ok(())
}

/// Streams a translation or quick-answer prompt, invoking `on_update` on each delta.
pub fn stream_prompt<F>(
    mode: &str,
    text: &str,
    target_lang: &str,
    provider: &TranslationProviderView,
    api_key: Option<&str>,
    cancel: &AtomicBool,
    on_update: F,
) -> Result<TranslationStateView>
where
    F: FnMut(TranslationStateView),
{
    stream_prompt_grounded_with_policy(
        mode,
        text,
        target_lang,
        None,
        provider,
        api_key,
        LocalHttpPolicy::LoopbackOnly,
        cancel,
        on_update,
    )
}

/// Streams a translation or quick-answer prompt with optional grounded local document excerpts.
#[allow(clippy::too_many_arguments)]
pub fn stream_prompt_grounded<F>(
    mode: &str,
    text: &str,
    target_lang: &str,
    grounded_context: Option<&str>,
    provider: &TranslationProviderView,
    api_key: Option<&str>,
    cancel: &AtomicBool,
    on_update: F,
) -> Result<TranslationStateView>
where
    F: FnMut(TranslationStateView),
{
    stream_prompt_grounded_with_policy(
        mode,
        text,
        target_lang,
        grounded_context,
        provider,
        api_key,
        LocalHttpPolicy::LoopbackOnly,
        cancel,
        on_update,
    )
}

/// Streams a translation or quick-answer prompt with optional grounded excerpts under `policy`.
#[allow(clippy::too_many_arguments)]
pub fn stream_prompt_grounded_with_policy<F>(
    mode: &str,
    text: &str,
    target_lang: &str,
    grounded_context: Option<&str>,
    provider: &TranslationProviderView,
    api_key: Option<&str>,
    policy: LocalHttpPolicy,
    cancel: &AtomicBool,
    on_update: F,
) -> Result<TranslationStateView>
where
    F: FnMut(TranslationStateView),
{
    stream_prompt_with_options(
        mode,
        text,
        target_lang,
        grounded_context,
        lumen_domain::translation_prompt::TranslationStyle::Standard,
        None,
        provider,
        api_key,
        policy,
        cancel,
        on_update,
    )
}

/// Streams a translation or quick-answer prompt with full v0.17 translation style,
/// custom prompt, low-temperature control, and `<think>` streaming sanitizer (`#178`).
#[allow(clippy::too_many_arguments)]
pub fn stream_prompt_with_options<F>(
    mode: &str,
    text: &str,
    target_lang: &str,
    grounded_context: Option<&str>,
    translation_style: lumen_domain::translation_prompt::TranslationStyle,
    translation_custom_prompt: Option<&str>,
    provider: &TranslationProviderView,
    api_key: Option<&str>,
    policy: LocalHttpPolicy,
    cancel: &AtomicBool,
    mut on_update: F,
) -> Result<TranslationStateView>
where
    F: FnMut(TranslationStateView),
{
    let trimmed_text = text.trim();
    ensure!(
        !trimmed_text.is_empty() && text.len() <= MAX_INPUT_BYTES,
        "Enter 1 to {MAX_INPUT_BYTES} bytes of text"
    );
    let endpoint = validate_endpoint_with_policy(&provider.base_url, policy)?;
    let model = validate_model_id(&provider.model)?;
    let clean_key = api_key.map(str::trim).filter(|k| !k.is_empty());
    if let Some(key) = clean_key {
        validate_api_key(key)?;
    }

    let is_translation = matches!(
        mode.trim().to_ascii_lowercase().as_str(),
        "translation" | "translate" | "tr"
    );
    let resolved_lang = normalize_language_code(target_lang)
        .unwrap_or(if target_lang.trim().is_empty() {
            "simplified_chinese"
        } else {
            target_lang.trim()
        })
        .to_string();

    let grounded_trimmed = grounded_context.map(str::trim).filter(|s| !s.is_empty());
    let (system_prompt, user_content, temperature, delimiter_tag) = if is_translation {
        let display_lang = language_display_name(&resolved_lang);
        let payload = lumen_domain::translation_prompt::build_translation_prompt(
            None,
            display_lang,
            text,
            translation_style,
            translation_custom_prompt,
            Some(model),
        );
        (
            payload.system,
            payload.user,
            payload.temperature,
            Some(payload.delimiter_tag),
        )
    } else if let Some(ctx) = grounded_trimmed {
        (
            lumen::rag::GROUNDED_QA_SYSTEM_PROMPT.to_string(),
            format!("Local document excerpts:\n{ctx}\n\nQuestion:\n{text}"),
            None,
            None,
        )
    } else {
        (
            "Answer the user's question in its language. You have no live sources, tools, or local files. Acknowledge uncertainty and do not invent sources.".to_string(),
            text.to_string(),
            None,
            None,
        )
    };

    let req_body = serde_json::to_vec(&ChatRequest {
        model,
        messages: vec![
            ChatMessage {
                role: "system",
                content: &system_prompt,
            },
            ChatMessage {
                role: "user",
                content: &user_content,
            },
        ],
        stream: true,
        max_tokens: None,
        temperature,
    })?;

    let mut state = TranslationStateView {
        mode: mode.to_string(),
        status: "streaming".to_string(),
        source_text: text.to_string(),
        target_lang: resolved_lang,
        output: String::new(),
        error: None,
        provider_name: Some(provider.name.clone()),
        model: Some(model.to_string()),
        can_replace: false,
        citations: Vec::new(),
        rag_notice: None,
    };
    on_update(state.clone());

    if cancel.load(Ordering::Relaxed) {
        state.status = "cancelled".to_string();
        on_update(state.clone());
        return Ok(state);
    }

    let mut sse = SseLineParser::new(true);
    let mut sanitizer = is_translation.then(|| {
        lumen_domain::translation_prompt::TranslationStreamSanitizer::new(delimiter_tag.as_deref())
    });
    let mut sniffing_sse: Option<bool> = None;
    let mut json_buf = Vec::new();
    let mut done_seen = false;

    let transport_res = perform_http(
        &endpoint,
        "POST",
        &endpoint.route("chat/completions"),
        clean_key,
        Some(&req_body),
        "text/event-stream, application/json",
        cancel,
        |chunk| {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            if sniffing_sse.is_none() {
                // Sniff first non-whitespace byte: `{` indicates plain JSON instead of SSE.
                if let Some(first_non_ws) = chunk
                    .iter()
                    .copied()
                    .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                {
                    let is_sse = first_non_ws != b'{';
                    sniffing_sse = Some(is_sse);
                    if is_sse && !json_buf.is_empty() {
                        // Also feed buffered leading whitespace if any.
                        let prefix = std::mem::take(&mut json_buf);
                        let _ = sse.push_chunk(&prefix);
                    }
                } else {
                    json_buf.extend_from_slice(chunk);
                    return Ok(true);
                }
            }

            if sniffing_sse == Some(false) {
                json_buf.extend_from_slice(chunk);
                return Ok(true);
            }

            for event in sse.push_chunk(chunk) {
                if handle_sse_event(
                    &event,
                    &mut state,
                    &mut sanitizer,
                    &mut done_seen,
                    &mut on_update,
                    cancel,
                )? {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    );

    if let Err(err) = transport_res {
        if cancel.load(Ordering::Relaxed) {
            state.status = "cancelled".to_string();
            on_update(state.clone());
            return Ok(state);
        }
        let msg = err.to_string();
        state.status = "error".to_string();
        state.error = Some(msg.clone());
        on_update(state.clone());
        bail!("{msg}");
    }

    if cancel.load(Ordering::Relaxed) {
        state.status = "cancelled".to_string();
        on_update(state.clone());
        return Ok(state);
    }

    if sniffing_sse == Some(false) {
        let parsed: ChatResponseChunk =
            serde_json::from_slice(&json_buf).context("invalid chat completion JSON response")?;
        if let Some(choice) = parsed.choices.first()
            && let Some(content) = choice.message.as_ref().and_then(|m| m.content.as_deref())
        {
            state.output = if is_translation {
                lumen_domain::translation_prompt::sanitize_translation_output(
                    content,
                    delimiter_tag.as_deref(),
                )
            } else {
                content.to_string()
            };
        }
    } else {
        if !done_seen && let Some(tail) = sse.finish() {
            let _ = handle_sse_event(
                &tail,
                &mut state,
                &mut sanitizer,
                &mut done_seen,
                &mut on_update,
                cancel,
            )?;
        }
        if let Some(san) = sanitizer.as_mut() {
            let tail = san.finish();
            if !tail.is_empty() {
                state.output.push_str(&tail);
            }
            state.output = state.output.trim().to_string();
        }
    }

    if state.output.trim().is_empty() {
        let msg = "Model returned an empty response".to_string();
        state.status = "error".to_string();
        state.error = Some(msg.clone());
        on_update(state);
        bail!("{msg}");
    }

    state.status = "done".to_string();
    on_update(state.clone());
    Ok(state)
}

fn handle_sse_event<F>(
    event: &[u8],
    state: &mut TranslationStateView,
    sanitizer: &mut Option<lumen_domain::translation_prompt::TranslationStreamSanitizer>,
    done_seen: &mut bool,
    on_update: &mut F,
    cancel: &AtomicBool,
) -> Result<bool>
where
    F: FnMut(TranslationStateView),
{
    if event == b"[DONE]" {
        *done_seen = true;
        return Ok(true);
    }
    let chunk: ChatResponseChunk =
        serde_json::from_slice(event).context("invalid SSE chat completion chunk")?;
    let Some(choice) = chunk.choices.first() else {
        return Ok(false);
    };
    if let Some(delta) = choice.delta.as_ref().and_then(|d| d.content.as_deref())
        && !delta.is_empty()
    {
        let visible = match sanitizer.as_mut() {
            Some(san) => san.push(delta),
            None => delta.to_string(),
        };
        if !visible.is_empty() {
            state.output.push_str(&visible);
            on_update(state.clone());
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(true);
        }
    }
    if let Some(reason) = choice.finish_reason.as_deref()
        && !matches!(reason, "stop" | "length" | "end_turn")
    {
        bail!("model terminated with unexpected finish_reason '{reason}'");
    }
    Ok(false)
}

/// Extracts `(text, target_lang)` from `tr ...` / `qa ...` queries (`tr en: hello`, `tr ja hello`, etc.).
pub fn parse_ai_query(raw: &str, is_tr: bool, default_target: &str) -> (String, String) {
    let trimmed = raw.trim();
    let fallback_lang = normalize_language_code(default_target)
        .unwrap_or("simplified_chinese")
        .to_string();

    if !is_tr {
        let body = strip_qa_prefix(trimmed);
        return (body.to_string(), fallback_lang);
    }

    let mut requested: Option<&'static str> = None;
    let mut text = trimmed;

    let (head, tail) = split_first_word(trimmed);
    let lower_head = head.to_lowercase();

    if matches!(lower_head.as_str(), "translate" | "翻译") {
        text = tail;
    } else if matches!(lower_head.as_str(), "tr" | "译") {
        let (word, rest) = split_first_word(tail);
        let had_colon = word.ends_with(':') || word.ends_with('：');
        let word_clean = word.trim_end_matches([':', '：']);
        if !word_clean.is_empty()
            && (!word_clean.eq_ignore_ascii_case("it") || had_colon)
            && let Some(lang) = normalize_language_code(word_clean)
        {
            requested = Some(lang);
            text = rest;
        } else {
            text = tail;
        }
    } else if let Some(after) = head
        .get(..3)
        .filter(|p| p.eq_ignore_ascii_case("tr:"))
        .map(|_| &head[3..])
        .or_else(|| head.strip_prefix("译:"))
        .or_else(|| head.strip_prefix("译："))
    {
        let word_clean = after.trim_end_matches([':', '：']);
        requested = normalize_language_code(word_clean);
        text = tail;
    } else if let Some(attached) = head.strip_prefix("译").or_else(|| {
        head.get(..2)
            .filter(|p| p.eq_ignore_ascii_case("tr"))
            .map(|_| &head[2..])
    }) && !attached.is_empty()
        && attached.chars().next().is_some_and(is_cjk_char)
        && let Some(lang) = normalize_language_code(attached)
    {
        requested = Some(lang);
        text = tail;
    }

    let target = if let Some(lang) = requested {
        lang.to_string()
    } else {
        let has_han = text.chars().any(is_cjk_char);
        if has_han && fallback_lang == "simplified_chinese" {
            "english".to_string()
        } else {
            fallback_lang
        }
    };

    (text.trim().to_string(), target)
}

fn strip_qa_prefix(trimmed: &str) -> &str {
    for prefix in ["ai", "qa", "ask", "问", "？", "?"] {
        let rest = if prefix.is_ascii() {
            trimmed
                .get(..prefix.len())
                .filter(|h| h.eq_ignore_ascii_case(prefix))
                .map(|_| &trimmed[prefix.len()..])
        } else {
            trimmed.strip_prefix(prefix)
        };
        if let Some(after) = rest {
            if let Some(after_colon) = after.strip_prefix(':').or_else(|| after.strip_prefix('：'))
            {
                return after_colon.trim();
            }
            if after.is_empty()
                || after.starts_with(char::is_whitespace)
                || matches!(prefix, "？" | "?")
            {
                return after.trim();
            }
        }
    }
    trimmed
}

fn split_first_word(text: &str) -> (&str, &str) {
    let trimmed = text.trim_start();
    match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    }
}

fn is_cjk_char(ch: char) -> bool {
    ('\u{3400}'..='\u{9FFF}').contains(&ch)
}

fn normalize_language_code(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "中" | "中文" | "汉语" | "简中" | "简体中文" | "chinese" | "mandarin" | "zh" | "zh-cn"
        | "zh-hans" | "zho" | "chi" | "simplified_chinese" => Some("simplified_chinese"),
        "繁"
        | "繁中"
        | "繁体中文"
        | "traditional-chinese"
        | "traditional_chinese"
        | "zh-tw"
        | "zh-hant" => Some("traditional_chinese"),
        "英" | "英语" | "英文" | "english" | "en" | "eng" => Some("english"),
        "法" | "法语" | "法文" | "french" | "français" | "fr" | "fra" => Some("french"),
        "德" | "德语" | "德文" | "german" | "deutsch" | "de" | "deu" => Some("german"),
        "日" | "日语" | "日文" | "japanese" | "日本語" | "ja" | "jp" | "jpn" => {
            Some("japanese")
        }
        "俄" | "俄语" | "俄文" | "russian" | "русский" | "ru" | "rus" => {
            Some("russian")
        }
        "韩" | "韩语" | "韩文" | "korean" | "한국어" | "ko" | "kr" | "kor" => {
            Some("korean")
        }
        "西" | "西语" | "西班牙语" | "西班牙文" | "spanish" | "español" | "es" | "spa" => {
            Some("spanish")
        }
        "葡" | "葡语" | "葡萄牙语" | "葡萄牙文" | "portuguese" | "português" | "pt" | "por" => {
            Some("portuguese")
        }
        "意" | "意语" | "意大利语" | "意大利文" | "italian" | "italiano" | "it" | "ita" => {
            Some("italian")
        }
        "阿" | "阿拉伯语" | "阿拉伯文" | "arabic" | "ar" | "ara" => Some("arabic"),
        _ => None,
    }
}

fn language_display_name(code: &str) -> &str {
    match code {
        "simplified_chinese" => "Simplified Chinese",
        "traditional_chinese" => "Traditional Chinese",
        "english" => "English",
        "french" => "French",
        "german" => "German",
        "japanese" => "Japanese",
        "russian" => "Russian",
        "korean" => "Korean",
        "spanish" => "Spanish",
        "portuguese" => "Portuguese",
        "italian" => "Italian",
        "arabic" => "Arabic",
        other => other,
    }
}

struct HttpResponse {
    body: Vec<u8>,
}

#[allow(clippy::too_many_arguments)]
fn perform_http<F>(
    endpoint: &ValidatedAiEndpoint,
    method: &str,
    path: &str,
    api_key: Option<&str>,
    body: Option<&[u8]>,
    accept: &str,
    cancel: &AtomicBool,
    on_chunk: F,
) -> Result<HttpResponse>
where
    F: FnMut(&[u8]) -> Result<bool>,
{
    match endpoint {
        ValidatedAiEndpoint::LocalHttp { addrs, .. } => perform_loopback_tcp(
            &endpoint.host_header(),
            addrs,
            method,
            path,
            api_key,
            body,
            accept,
            cancel,
            on_chunk,
        ),
        ValidatedAiEndpoint::Https { host, port, .. } => perform_winhttp_https(
            host, *port, method, path, api_key, body, accept, cancel, on_chunk,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn perform_loopback_tcp<F>(
    host_header: &str,
    addrs: &[SocketAddr],
    method: &str,
    path: &str,
    api_key: Option<&str>,
    body: Option<&[u8]>,
    accept: &str,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<HttpResponse>
where
    F: FnMut(&[u8]) -> Result<bool>,
{
    let mut stream = None;
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream.with_context(|| {
        format!(
            "failed to connect to local endpoint {host_header}: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no addresses".to_string())
        )
    })?;
    stream.set_read_timeout(Some(POLL_SLICE))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: {accept}\r\nConnection: close\r\n"
    );
    if let Some(key) = api_key {
        req.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    if let Some(payload) = body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    }
    req.push_str("\r\n");

    let mut wire_req = req.into_bytes();
    if let Some(payload) = body {
        wire_req.extend_from_slice(payload);
    }
    stream.write_all(&wire_req)?;
    stream.flush()?;

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut reader = BufReader::new(stream);
    let mut header_bytes = Vec::new();
    let mut line = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(HttpResponse { body: Vec::new() });
        }
        if Instant::now() >= deadline {
            bail!("AI request timed out waiting for response headers");
        }
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => bail!("unexpected EOF while reading HTTP response headers"),
            Ok(n) => {
                ensure!(
                    header_bytes.len() + n <= 64 * 1024,
                    "HTTP response headers exceeded 64 KiB"
                );
                header_bytes.extend_from_slice(&line);
                if line == b"\r\n" || line == b"\n" {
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
            Err(err) => return Err(err).context("failed reading HTTP response headers"),
        }
    }

    let header_str = String::from_utf8_lossy(&header_bytes);
    let mut lines = header_str.lines();
    let status_line = lines.next().context("missing HTTP status line")?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("malformed HTTP status line")?;

    ensure!(
        !(300..400).contains(&status_code),
        "provider returned HTTP redirect ({status_code}); configure final URL directly"
    );
    ensure!(
        (200..300).contains(&status_code),
        "provider returned HTTP {status_code}"
    );

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for hline in lines {
        if let Some((name, val)) = hline.split_once(':') {
            let name_l = name.trim().to_ascii_lowercase();
            let val_t = val.trim();
            if name_l == "content-length" {
                content_length = val_t.parse::<usize>().ok();
            } else if name_l == "transfer-encoding"
                && val_t.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    if let Some(len) = content_length {
        ensure!(
            len <= MAX_RESPONSE_BYTES,
            "provider response exceeded 512 KiB limit"
        );
    }

    let mut total_bytes = 0usize;
    let mut collected = Vec::new();
    let mut tmp = [0u8; 8192];

    if is_chunked {
        let mut size_line = String::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(HttpResponse { body: collected });
            }
            if Instant::now() >= deadline {
                bail!("AI request timed out during chunked stream");
            }
            size_line.clear();
            match reader.read_line(&mut size_line) {
                Ok(0) => break,
                Ok(_) => {
                    let hex = size_line.trim().split(';').next().unwrap_or("").trim();
                    if hex.is_empty() {
                        continue;
                    }
                    let chunk_size =
                        usize::from_str_radix(hex, 16).context("invalid HTTP chunk length")?;
                    if chunk_size == 0 {
                        break;
                    }
                    ensure!(
                        total_bytes + chunk_size <= MAX_RESPONSE_BYTES,
                        "provider response exceeded 512 KiB limit"
                    );
                    let mut remaining = chunk_size;
                    while remaining > 0 {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(HttpResponse { body: collected });
                        }
                        if Instant::now() >= deadline {
                            bail!("AI request timed out during chunk read");
                        }
                        let want = remaining.min(tmp.len());
                        match reader.read(&mut tmp[..want]) {
                            Ok(0) => bail!("unexpected EOF inside HTTP chunk"),
                            Ok(n) => {
                                total_bytes += n;
                                remaining -= n;
                                collected.extend_from_slice(&tmp[..n]);
                                if !on_chunk(&tmp[..n])? {
                                    return Ok(HttpResponse { body: collected });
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
                            Err(err) => return Err(err).context("chunked stream read failed"),
                        }
                    }
                    // Consume trailing CRLF after chunk payload.
                    let mut crlf = [0u8; 2];
                    let mut got = 0usize;
                    while got < 2 {
                        match reader.read(&mut crlf[got..]) {
                            Ok(0) => break,
                            Ok(n) => got += n,
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) =>
                            {
                                if cancel.load(Ordering::Relaxed) {
                                    return Ok(HttpResponse { body: collected });
                                }
                                continue;
                            }
                            Err(err) => return Err(err).context("failed reading chunk CRLF"),
                        }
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
                Err(err) => return Err(err).context("failed reading chunk size line"),
            }
        }
    } else {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(HttpResponse { body: collected });
            }
            if let Some(expected) = content_length
                && total_bytes >= expected
            {
                break;
            }
            if Instant::now() >= deadline {
                bail!("AI request timed out during body stream");
            }
            let max_read = match content_length {
                Some(expected) => (expected - total_bytes).min(tmp.len()),
                None => tmp.len(),
            };
            match reader.read(&mut tmp[..max_read]) {
                Ok(0) => break,
                Ok(n) => {
                    ensure!(
                        total_bytes + n <= MAX_RESPONSE_BYTES,
                        "provider response exceeded 512 KiB limit"
                    );
                    total_bytes += n;
                    collected.extend_from_slice(&tmp[..n]);
                    if !on_chunk(&tmp[..n])? {
                        return Ok(HttpResponse { body: collected });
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
                Err(err) => return Err(err).context("HTTP stream read failed"),
            }
        }
    }

    Ok(HttpResponse { body: collected })
}

#[allow(clippy::too_many_arguments)]
fn perform_winhttp_https<F>(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    api_key: Option<&str>,
    body: Option<&[u8]>,
    accept: &str,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<HttpResponse>
where
    F: FnMut(&[u8]) -> Result<bool>,
{
    use crate::winhttp::{RedirectPolicy, WinHttpRequest, WinHttpTimeouts, send_request_stream};

    let mut headers = vec![("Accept".to_string(), accept.to_string())];
    if body.is_some() {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
    }
    if let Some(key) = api_key {
        headers.push(("Authorization".to_string(), format!("Bearer {key}")));
    }

    let req = WinHttpRequest {
        method,
        host,
        port,
        path,
        is_https: true,
        user_agent: "Lumen/0.10",
        headers: &headers,
        body,
        timeouts: WinHttpTimeouts {
            resolve_ms: 5_000,
            connect_ms: 5_000,
            send_ms: 10_000,
            receive_ms: 30_000,
        },
        streaming_receive_ms: None,
        redirect_policy: RedirectPolicy::Disallow,
        allow_loopback_http: false,
    };

    let mut collected = Vec::new();
    let _meta = send_request_stream(
        &req,
        cancel,
        |meta| {
            ensure!(
                !(300..400).contains(&meta.status),
                "provider returned HTTP redirect ({}); configure final URL directly",
                meta.status
            );
            ensure!(
                (200..300).contains(&meta.status),
                "provider returned HTTP {}",
                meta.status
            );
            Ok(())
        },
        |chunk| {
            ensure!(
                collected.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                "provider response exceeded 512 KiB limit"
            );
            collected.extend_from_slice(chunk);
            on_chunk(chunk)
        },
    )?;

    Ok(HttpResponse { body: collected })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    #[test]
    fn endpoint_validation_and_query_parsing() {
        assert!(validate_endpoint("http://127.0.0.1:8000/v1").is_ok());
        assert!(validate_endpoint("http://localhost:11434").is_ok());
        assert!(validate_endpoint("http://[::1]:8080/v1").is_ok());
        assert!(validate_endpoint("https://api.openai.com/v1").is_ok());

        // Reject non-loopback HTTP and Unix sockets under default LoopbackOnly policy.
        assert!(validate_endpoint("http://example.com/v1").is_err());
        assert!(validate_endpoint("http://192.168.1.50:8000/v1").is_err());
        assert!(validate_endpoint("http://10.0.0.5:11434/v1").is_err());
        assert!(validate_endpoint("http://[fd12:3456::1]:11434/v1").is_err());
        assert!(validate_endpoint("unix:///tmp/ollama.sock").is_err());

        // Opt-in LoopbackAndPrivateLan accepts RFC 1918 and IPv6 ULA HTTP, while still rejecting
        // public IPs, metadata/link-local, unspecified, public domains, and unix://.
        let lan = LocalHttpPolicy::LoopbackAndPrivateLan;
        assert!(validate_endpoint_with_policy("http://192.168.1.50:8000/v1", lan).is_ok());
        assert!(validate_endpoint_with_policy("http://10.0.0.5:11434/v1", lan).is_ok());
        assert!(validate_endpoint_with_policy("http://172.16.4.12:11434/v1", lan).is_ok());
        assert!(validate_endpoint_with_policy("http://[fd12:3456::1]:11434/v1", lan).is_ok());
        assert!(validate_endpoint_with_policy("https://api.openai.com/v1", lan).is_ok());
        assert!(validate_endpoint_with_policy("http://8.8.8.8:8000/v1", lan).is_err());
        assert!(validate_endpoint_with_policy("http://169.254.169.254/v1", lan).is_err());
        assert!(validate_endpoint_with_policy("http://0.0.0.0:11434/v1", lan).is_err());
        assert!(validate_endpoint_with_policy("http://example.com/v1", lan).is_err());
        assert!(validate_endpoint_with_policy("unix:///tmp/ollama.sock", lan).is_err());

        // Syntax-only validation accepts offline .local mDNS hosts without DNS when opted in,
        // rejects them under LoopbackOnly, and always rejects public/metadata HTTP and unix://.
        assert!(
            validate_endpoint_syntax_with_policy(
                "http://offline-nas-test.local:11434/v1",
                LocalHttpPolicy::LoopbackOnly
            )
            .is_err()
        );
        assert!(
            validate_endpoint_syntax_with_policy("http://offline-nas-test.local:11434/v1", lan)
                .is_ok()
        );
        assert!(validate_endpoint_syntax_with_policy("http://8.8.8.8:11434/v1", lan).is_err());
        assert!(validate_endpoint_syntax_with_policy("http://169.254.169.254/v1", lan).is_err());
        assert!(validate_endpoint_syntax_with_policy("unix:///tmp/ollama.sock", lan).is_err());
        assert!(validate_endpoint_syntax_with_policy("https://api.openai.com/v1", lan).is_ok());

        assert_eq!(
            parse_ai_query("tr en: hello world", true, "simplified_chinese"),
            ("hello world".to_string(), "english".to_string())
        );
        assert_eq!(
            parse_ai_query("tr ja good morning", true, "simplified_chinese"),
            ("good morning".to_string(), "japanese".to_string())
        );
        assert_eq!(
            parse_ai_query("tr 你好世界", true, "simplified_chinese"),
            ("你好世界".to_string(), "english".to_string())
        );
        assert_eq!(
            parse_ai_query("qa explain rust lifetimes", false, "simplified_chinese"),
            (
                "explain rust lifetimes".to_string(),
                "simplified_chinese".to_string()
            )
        );
    }

    #[test]
    fn sse_line_parser_strips_bom_handles_crlf_and_done() {
        let mut parser = SseLineParser::new(true);
        let raw = b"\xEF\xBB\xBFdata: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\r\n\r\ndata: [DONE]\n\n";
        let events = parser.push_chunk(raw);
        assert_eq!(events.len(), 2);
        assert_eq!(
            String::from_utf8(events[0].clone()).unwrap(),
            "{\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}"
        );
        assert_eq!(events[1], b"[DONE]");
    }

    #[test]
    fn loopback_server_streams_models_sse_tokens_and_cancels_mid_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{port}/v1");

        let server_handle = thread::spawn(move || {
            for idx in 0..3 {
                let (mut sock, _) = listener.accept().expect("accept");
                let mut req_data = Vec::new();
                let mut tmp = [0u8; 2048];
                let mut header_end = None;
                while header_end.is_none() {
                    let n = sock.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req_data.extend_from_slice(&tmp[..n]);
                    header_end = req_data
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| p + 4);
                }
                if let Some(hend) = header_end {
                    let headers_s = String::from_utf8_lossy(&req_data[..hend]);
                    let content_len: usize = headers_s
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while req_data.len() < hend + content_len {
                        let n = sock.read(&mut tmp).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        req_data.extend_from_slice(&tmp[..n]);
                    }
                }
                let req_str = String::from_utf8_lossy(&req_data);
                if req_str.starts_with("GET /v1/models") {
                    let body = br#"{"data":[{"id":"qwen3"},{"id":"llama3"}]}"#;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes());
                    let _ = sock.write_all(body);
                } else if idx == 1 {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
                    );
                    for payload in [
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
                        "data: [DONE]\n\n",
                    ] {
                        let frame = format!("{:X}\r\n{}\r\n", payload.len(), payload);
                        let _ = sock.write_all(frame.as_bytes());
                        let _ = sock.flush();
                    }
                    let _ = sock.write_all(b"0\r\n\r\n");
                } else {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    );
                    let _ = sock.write_all(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n",
                    );
                    let _ = sock.flush();
                    // Hold open briefly so client cancels mid-stream before second token.
                    thread::sleep(Duration::from_millis(600));
                    let _ = sock.write_all(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"second\"}}]}\n\n",
                    );
                }
            }
        });

        // 1. /v1/models
        let models = list_models(&base_url, Some("sk-local")).expect("list_models");
        assert_eq!(models, vec!["llama3".to_string(), "qwen3".to_string()]);

        let provider = TranslationProviderView {
            id: "local".to_string(),
            name: "Local".to_string(),
            base_url: base_url.clone(),
            model: "qwen3".to_string(),
            api_format: "openai_chat".to_string(),
            has_api_key: false,
            active: true,
        };

        // 2. Full SSE streaming over chunked transfer encoding.
        let cancel_ok = Arc::new(AtomicBool::new(false));
        let updates = Arc::new(Mutex::new(Vec::<String>::new()));
        let updates_c = Arc::clone(&updates);
        let done = stream_prompt(
            "translation",
            "你好",
            "english",
            &provider,
            None,
            &cancel_ok,
            move |st| {
                if !st.output.is_empty() {
                    updates_c.lock().unwrap().push(st.output);
                }
            },
        )
        .expect("stream_prompt completes");
        assert_eq!(done.status, "done");
        assert_eq!(done.output, "Hello world");
        assert!(updates.lock().unwrap().len() >= 2);

        // 3. Mid-stream cancellation stops before reading delayed second token.
        let cancel_mid = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel_mid);
        let cancelled = stream_prompt(
            "quick_answer",
            "cancel test",
            "english",
            &provider,
            None,
            &cancel_mid,
            move |st| {
                if st.output == "first" {
                    cancel_trigger.store(true, Ordering::Relaxed);
                }
            },
        )
        .expect("cancelled stream returns cleanly");
        assert_eq!(cancelled.status, "cancelled");
        assert_eq!(cancelled.output, "first");

        server_handle.join().expect("server thread finishes");
    }

    #[test]
    fn translation_prompt_sends_strict_source_text_low_temp_and_strips_chunked_think_blocks() {
        use lumen_domain::translation_prompt::{TRANSLATION_TEMPERATURE, TranslationStyle};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{port}/v1");
        let captured_requests = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let captured_c = Arc::clone(&captured_requests);

        let server = thread::spawn(move || {
            for idx in 0..2 {
                let (mut sock, _) = listener.accept().expect("accept");
                let mut req_data = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                while header_end.is_none() {
                    let n = sock.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    req_data.extend_from_slice(&tmp[..n]);
                    header_end = req_data
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| p + 4);
                }
                if let Some(hend) = header_end {
                    let headers_s = String::from_utf8_lossy(&req_data[..hend]);
                    let content_len: usize = headers_s
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while req_data.len() < hend + content_len {
                        let n = sock.read(&mut tmp).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        req_data.extend_from_slice(&tmp[..n]);
                    }
                    let body_json: serde_json::Value =
                        serde_json::from_slice(&req_data[hend..hend + content_len])
                            .expect("valid request json");
                    captured_c.lock().unwrap().push(body_json);
                }

                if idx == 0 {
                    // SSE response with split `<think>...</think>` and echoed `<source_text>`.
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    );
                    for delta in [
                        "<thi",
                        "nk>internal reasoning</th",
                        "ink>\n\n<source_text>\n",
                        "解释一下 ",
                        "Docker 的工作原理",
                        "</source_",
                        "text>",
                    ] {
                        let line = format!(
                            "data: {}\n\n",
                            serde_json::json!({ "choices": [{ "delta": { "content": delta } }] })
                        );
                        let _ = sock.write_all(line.as_bytes());
                    }
                    let _ = sock.write_all(b"data: [DONE]\n\n");
                } else {
                    // Non-streaming JSON response with `<think>` block on reasoning model `o3-mini`.
                    let body = serde_json::json!({
                        "choices": [{
                            "message": {
                                "content": "<think>reasoning</think>\nClean translation"
                            }
                        }]
                    })
                    .to_string();
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes());
                    let _ = sock.write_all(body.as_bytes());
                }
            }
        });

        let provider_qwen = TranslationProviderView {
            id: "local".to_string(),
            name: "Local".to_string(),
            base_url: base_url.clone(),
            model: "qwen3:8b".to_string(),
            api_format: "openai_chat".to_string(),
            has_api_key: false,
            active: true,
        };
        let cancel = AtomicBool::new(false);
        let streamed_snapshots = Arc::new(Mutex::new(Vec::<String>::new()));
        let streamed_c = Arc::clone(&streamed_snapshots);
        let sse_done = stream_prompt_with_options(
            "translation",
            "Explain how Docker works",
            "simplified_chinese",
            None,
            TranslationStyle::Technical,
            Some("Preserve Docker in English."),
            &provider_qwen,
            None,
            LocalHttpPolicy::LoopbackOnly,
            &cancel,
            move |st| {
                if !st.output.is_empty() {
                    streamed_c.lock().unwrap().push(st.output);
                }
            },
        )
        .expect("SSE translation succeeds");
        assert_eq!(sse_done.output, "解释一下 Docker 的工作原理");
        assert!(
            streamed_snapshots
                .lock()
                .unwrap()
                .iter()
                .all(|s| !s.contains("<think>") && !s.contains("internal reasoning")),
            "streaming updates must never leak <think> reasoning content"
        );

        let provider_o3 = TranslationProviderView {
            model: "o3-mini".to_string(),
            ..provider_qwen
        };
        let json_done = stream_prompt_with_options(
            "translation",
            "Hello",
            "english",
            None,
            TranslationStyle::Polished,
            None,
            &provider_o3,
            None,
            LocalHttpPolicy::LoopbackOnly,
            &cancel,
            |_| {},
        )
        .expect("JSON translation succeeds");
        assert_eq!(json_done.output, "Clean translation");

        server.join().expect("server thread finishes");

        let reqs = captured_requests.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        // Request 1 (qwen3:8b): strict system prompt, <source_text> user wrap, temperature 0.2.
        let sys1 = reqs[0]["messages"][0]["content"].as_str().unwrap();
        let usr1 = reqs[0]["messages"][1]["content"].as_str().unwrap();
        assert!(sys1.contains("strict translation engine"));
        assert!(sys1.contains("technical documentation"));
        assert!(sys1.contains("Preserve Docker in English."));
        assert_eq!(
            usr1,
            "<source_text>\nExplain how Docker works\n</source_text>"
        );
        assert!(
            (reqs[0]["temperature"].as_f64().unwrap() - f64::from(TRANSLATION_TEMPERATURE)).abs()
                < 1e-5
        );

        // Request 2 (o3-mini): temperature MUST be omitted to avoid HTTP 400.
        assert!(reqs[1].get("temperature").is_none());
    }
}
