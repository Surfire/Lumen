//! RFC 8895 Server-Sent Events (SSE) parser, OpenAI/Anthropic event decoders,
//! stream format sniffer, `<think>` tag splitter, and error body sanitizer.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum buffered bytes for a single SSE line (`1 MiB`).
pub const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
/// Maximum buffered bytes for a single SSE event payload (`4 MiB`).
pub const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// A single dispatched SSE frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub id: Option<String>,
    pub data: Vec<u8>,
}

/// Incremental RFC 8895 SSE parser supporting:
/// - Optional leading UTF-8 BOM (`EF BB BF`) stripping at byte 0
/// - `\r\n`, `\n`, and `\r` line framing (including splits across chunks)
/// - Multi-line `data:` concatenation separated by `\n`
/// - `event:` and `id:` fields and `:` comment lines
#[derive(Clone, Debug)]
pub struct SseParser {
    line: Vec<u8>,
    data: Vec<u8>,
    event_name: Option<String>,
    event_id: Option<String>,
    after_cr: bool,
    strip_leading_bom: bool,
    saw_data_field: bool,
}

impl Default for SseParser {
    fn default() -> Self {
        Self::new(true)
    }
}

impl SseParser {
    pub fn new(strip_leading_bom: bool) -> Self {
        Self {
            line: Vec::new(),
            data: Vec::new(),
            event_name: None,
            event_id: None,
            after_cr: false,
            strip_leading_bom,
            saw_data_field: false,
        }
    }

    /// Pushes a single byte, returning a dispatched [`SseFrame`] on blank-line boundaries.
    pub fn push_byte(&mut self, byte: u8) -> Result<Option<SseFrame>> {
        let was_cr = self.after_cr;
        self.after_cr = byte == b'\r';
        if byte == b'\n' && was_cr {
            return Ok(None);
        }
        if byte == b'\n' || byte == b'\r' {
            return self.flush_line();
        }
        ensure!(
            self.line.len() < MAX_SSE_LINE_BYTES,
            "SSE line exceeded {MAX_SSE_LINE_BYTES} byte limit"
        );
        self.line.push(byte);
        Ok(None)
    }

    /// Pushes a slice of bytes, returning all completed [`SseFrame`]s.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<SseFrame>> {
        let mut frames = Vec::new();
        for &b in bytes {
            if let Some(frame) = self.push_byte(b)? {
                frames.push(frame);
            }
        }
        Ok(frames)
    }

    /// Flushes any trailing buffered line/event at EOF.
    pub fn finish(&mut self) -> Result<Option<SseFrame>> {
        if !self.line.is_empty()
            && let Some(frame) = self.flush_line()?
        {
            return Ok(Some(frame));
        }
        if self.saw_data_field && !self.data.is_empty() {
            self.saw_data_field = false;
            return Ok(Some(SseFrame {
                event: self.event_name.take(),
                id: self.event_id.take(),
                data: std::mem::take(&mut self.data),
            }));
        }
        self.event_name = None;
        self.event_id = None;
        self.saw_data_field = false;
        self.data.clear();
        Ok(None)
    }

    fn flush_line(&mut self) -> Result<Option<SseFrame>> {
        let mut line = std::mem::take(&mut self.line);
        if self.strip_leading_bom {
            self.strip_leading_bom = false;
            if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
                line.drain(..3);
            }
        }

        if line.is_empty() {
            let had_data = self.saw_data_field;
            self.saw_data_field = false;
            let event = self.event_name.take();
            let id = self.event_id.take();
            if !had_data || self.data.is_empty() {
                self.data.clear();
                return Ok(None);
            }
            return Ok(Some(SseFrame {
                event,
                id,
                data: std::mem::take(&mut self.data),
            }));
        }

        // Comment line (`:keep-alive`).
        if line[0] == b':' {
            return Ok(None);
        }

        let (field, raw_val) = match line.iter().position(|&b| b == b':') {
            Some(colon) => {
                let after = &line[colon + 1..];
                let val = after.strip_prefix(b" ").unwrap_or(after);
                (&line[..colon], val)
            }
            None => (line.as_slice(), &[][..]),
        };

        match field {
            b"data" => {
                if self.saw_data_field {
                    ensure!(
                        self.data.len() < MAX_SSE_EVENT_BYTES,
                        "SSE event exceeded {MAX_SSE_EVENT_BYTES} byte limit"
                    );
                    self.data.push(b'\n');
                }
                ensure!(
                    self.data.len() + raw_val.len() <= MAX_SSE_EVENT_BYTES,
                    "SSE event exceeded {MAX_SSE_EVENT_BYTES} byte limit"
                );
                self.data.extend_from_slice(raw_val);
                self.saw_data_field = true;
            }
            b"event" => {
                if let Ok(name) = std::str::from_utf8(raw_val) {
                    self.event_name = Some(name.to_owned());
                }
            }
            b"id" => {
                if !raw_val.contains(&0)
                    && let Ok(id) = std::str::from_utf8(raw_val)
                {
                    self.event_id = Some(id.to_owned());
                }
            }
            _ => {}
        }

        Ok(None)
    }
}

/// Normalized semantic events decoded from OpenAI or Anthropic SSE streams.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderSseEvent {
    TextDelta(String),
    ThinkingDelta(String),
    SignatureDelta(String),
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    Usage {
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
    },
    FinishReason(String),
    Done,
    ProviderError {
        message: String,
        kind: Option<String>,
        code: Option<String>,
    },
}

/// Extracts an OpenAI-style inline error object (`{"error": {"message": ..., "type": ..., "code": ...}}`
/// or `{"error": "string"}`) if present in `val`.
fn extract_error_object(val: &Value) -> Option<ProviderSseEvent> {
    let err = val.get("error")?;
    if err.is_null() {
        return None;
    }
    if let Some(msg) = err.as_str() {
        return Some(ProviderSseEvent::ProviderError {
            message: msg.to_owned(),
            kind: None,
            code: None,
        });
    }
    if let Some(obj) = err.as_object() {
        let message = obj
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| err.to_string());
        let kind = obj.get("type").and_then(Value::as_str).map(str::to_owned);
        let code = obj.get("code").and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        return Some(ProviderSseEvent::ProviderError {
            message,
            kind,
            code,
        });
    }
    None
}

/// Decodes one OpenAI Chat Completions SSE frame (`[DONE]`, `error` object, deltas,
/// reasoning/thinking, tool calls, usage, and finish_reason).
pub fn decode_openai_sse_frame(frame: &SseFrame) -> Result<Vec<ProviderSseEvent>> {
    if frame.data == b"[DONE]" {
        return Ok(vec![ProviderSseEvent::Done]);
    }
    let val: Value =
        serde_json::from_slice(&frame.data).context("invalid OpenAI SSE JSON chunk")?;
    let mut events = Vec::new();

    if let Some(err_ev) = extract_error_object(&val) {
        events.push(err_ev);
        return Ok(events);
    }

    if let Some(usage) = val.get("usage") {
        let prompt = usage.get("prompt_tokens").and_then(Value::as_u64);
        let completion = usage.get("completion_tokens").and_then(Value::as_u64);
        if prompt.is_some() || completion.is_some() {
            events.push(ProviderSseEvent::Usage {
                prompt_tokens: prompt,
                completion_tokens: completion,
            });
        }
    }

    if let Some(choice) = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    {
        if let Some(delta) = choice.get("delta") {
            if let Some(reasoning) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .or_else(|| delta.get("thinking"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                events.push(ProviderSseEvent::ThinkingDelta(reasoning.to_owned()));
            }
            if let Some(content) = delta
                .get("content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                events.push(ProviderSseEvent::TextDelta(content.to_owned()));
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (pos, tc) in calls.iter().enumerate() {
                    let index = tc
                        .get("index")
                        .and_then(Value::as_u64)
                        .map_or(pos, |v| v as usize);
                    let id = tc
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let name = tc
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let arguments_delta = tc
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    events.push(ProviderSseEvent::ToolCallDelta {
                        index,
                        id,
                        name,
                        arguments_delta,
                    });
                }
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            events.push(ProviderSseEvent::FinishReason(reason.to_owned()));
        }
    }

    Ok(events)
}

/// Decodes one Anthropic Messages SSE frame, including `thinking` blocks,
/// `thinking_delta`, `signature_delta`, `text_delta`, `input_json_delta`,
/// `message_start`, `message_delta`, `message_stop`, and `error`.
pub fn decode_anthropic_sse_frame(frame: &SseFrame) -> Result<Vec<ProviderSseEvent>> {
    let val: Value =
        serde_json::from_slice(&frame.data).context("invalid Anthropic SSE JSON chunk")?;
    let mut events = Vec::new();

    let kind = val
        .get("type")
        .and_then(Value::as_str)
        .or(frame.event.as_deref())
        .unwrap_or("");

    match kind {
        "message_start" => {
            if let Some(inp) = val
                .get("message")
                .and_then(|m| m.get("usage"))
                .and_then(|u| u.get("input_tokens"))
                .and_then(Value::as_u64)
            {
                events.push(ProviderSseEvent::Usage {
                    prompt_tokens: Some(inp),
                    completion_tokens: None,
                });
            }
        }
        "content_block_start" => {
            let index = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(block) = val.get("content_block") {
                match block.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" => {
                        if let Some(t) = block
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::TextDelta(t.to_owned()));
                        }
                    }
                    "thinking" => {
                        if let Some(t) = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::ThinkingDelta(t.to_owned()));
                        }
                        if let Some(sig) = block
                            .get("signature")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::SignatureDelta(sig.to_owned()));
                        }
                    }
                    "tool_use" => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        let arguments_delta = block
                            .get("input")
                            .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                        events.push(ProviderSseEvent::ToolCallDelta {
                            index,
                            id,
                            name,
                            arguments_delta,
                        });
                    }
                    _ => {}
                }
            }
        }
        "content_block_delta" => {
            let index = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(delta) = val.get("delta") {
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::TextDelta(t.to_owned()));
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta
                            .get("thinking")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::ThinkingDelta(t.to_owned()));
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta
                            .get("signature")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            events.push(ProviderSseEvent::SignatureDelta(sig.to_owned()));
                        }
                    }
                    "input_json_delta" => {
                        if let Some(part) = delta.get("partial_json").and_then(Value::as_str) {
                            events.push(ProviderSseEvent::ToolCallDelta {
                                index,
                                id: None,
                                name: None,
                                arguments_delta: part.to_owned(),
                            });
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
                events.push(ProviderSseEvent::FinishReason(reason.to_owned()));
            }
            if let Some(out_tok) = val
                .get("usage")
                .and_then(|u| u.get("output_tokens"))
                .and_then(Value::as_u64)
            {
                events.push(ProviderSseEvent::Usage {
                    prompt_tokens: None,
                    completion_tokens: Some(out_tok),
                });
            }
        }
        "message_stop" => events.push(ProviderSseEvent::Done),
        "error" => {
            if let Some(err_ev) = extract_error_object(&val) {
                events.push(err_ev);
            } else {
                events.push(ProviderSseEvent::ProviderError {
                    message: "Anthropic stream error".to_owned(),
                    kind: None,
                    code: None,
                });
            }
        }
        _ => {}
    }

    Ok(events)
}

/// Detected body format for a response stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamFormat {
    Sse,
    Json,
    RawText,
}

/// Sniffs whether a response body is SSE, plain JSON (even when mislabeled as `text/event-stream`),
/// or raw HTML/text (e.g., non-2xx gateway error pages), preserving raw error bodies instead
/// of letting the SSE parser discard non-`data:` lines.
#[derive(Clone, Debug)]
pub struct StreamSniffer {
    format: Option<StreamFormat>,
    raw_buf: Vec<u8>,
    sse: SseParser,
    seen_any_byte: bool,
    max_raw_bytes: usize,
}

impl Default for StreamSniffer {
    fn default() -> Self {
        Self::new(4 * 1024 * 1024)
    }
}

impl StreamSniffer {
    pub fn new(max_raw_bytes: usize) -> Self {
        Self {
            format: None,
            raw_buf: Vec::new(),
            sse: SseParser::new(true),
            seen_any_byte: false,
            max_raw_bytes,
        }
    }

    pub fn detected_format(&self) -> Option<StreamFormat> {
        self.format
    }

    /// Raw buffered payload (populated for `Json`, `RawText`, or leading whitespace before detection).
    pub fn raw_bytes(&self) -> &[u8] {
        &self.raw_buf
    }

    /// Feeds bytes from a response body. Returns any newly completed SSE frames.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseFrame>> {
        if chunk.is_empty() {
            return Ok(Vec::new());
        }
        if self.format.is_none() {
            let had_prior_bytes = self.seen_any_byte;
            self.seen_any_byte = true;
            if let Some(pos) = chunk
                .iter()
                .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                let first = chunk[pos];
                // Strip BOM only if it begins at byte zero of the entire stream.
                let strip_bom = !had_prior_bytes && pos == 0;
                self.sse = SseParser::new(strip_bom);

                let after_bom = if strip_bom && chunk.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    &chunk[3..]
                } else {
                    &chunk[pos..]
                };
                let first_effective = after_bom.first().copied().unwrap_or(first);

                if first_effective == b'{' || first_effective == b'[' {
                    self.format = Some(StreamFormat::Json);
                } else if first_effective == b'<' {
                    // HTML error page (e.g. 502 Bad Gateway) — never discard in SSE parser.
                    self.format = Some(StreamFormat::RawText);
                } else {
                    self.format = Some(StreamFormat::Sse);
                }

                if self.format == Some(StreamFormat::Sse) {
                    let prefix = std::mem::take(&mut self.raw_buf);
                    let mut out = if !prefix.is_empty() {
                        self.sse.push(&prefix)?
                    } else {
                        Vec::new()
                    };
                    out.extend(self.sse.push(chunk)?);
                    return Ok(out);
                }
            } else {
                ensure!(
                    self.raw_buf.len() + chunk.len() <= self.max_raw_bytes,
                    "response exceeded {} byte cap",
                    self.max_raw_bytes
                );
                self.raw_buf.extend_from_slice(chunk);
                return Ok(Vec::new());
            }
        }

        match self.format {
            Some(StreamFormat::Sse) => self.sse.push(chunk),
            Some(StreamFormat::Json | StreamFormat::RawText) | None => {
                ensure!(
                    self.raw_buf.len() + chunk.len() <= self.max_raw_bytes,
                    "response exceeded {} byte cap",
                    self.max_raw_bytes
                );
                self.raw_buf.extend_from_slice(chunk);
                Ok(Vec::new())
            }
        }
    }

    /// Flushes any trailing SSE frame at EOF.
    pub fn finish(&mut self) -> Result<Option<SseFrame>> {
        if self.format == Some(StreamFormat::Sse) {
            self.sse.finish()
        } else {
            Ok(None)
        }
    }
}

/// Output chunk from [`ThinkTagSplitter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThinkDelta {
    Text(String),
    Thinking(String),
}

/// Streaming splitter separating inline `<think>...</think>` and `<thought>...</thought>`
/// blocks from visible assistant text across arbitrary chunk boundaries.
#[derive(Clone, Debug, Default)]
pub struct ThinkTagSplitter {
    in_think: bool,
    pending: String,
    emitted_text: bool,
}

impl ThinkTagSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> Vec<ThinkDelta> {
        let mut out = Vec::new();
        self.pending.push_str(chunk);
        loop {
            if self.in_think {
                if let Some((pos, len)) = find_close_think_tag(&self.pending) {
                    let thought = &self.pending[..pos];
                    if !thought.is_empty() {
                        out.push(ThinkDelta::Thinking(thought.to_owned()));
                    }
                    self.pending.drain(..pos + len);
                    if !self.emitted_text {
                        let trim_n = self
                            .pending
                            .len()
                            .saturating_sub(self.pending.trim_start_matches(['\r', '\n']).len());
                        if trim_n > 0 {
                            self.pending.drain(..trim_n);
                        }
                    }
                    self.in_think = false;
                    continue;
                }
                let keep = partial_tag_suffix_len(&self.pending);
                let flush_len = self.pending.len().saturating_sub(keep);
                if flush_len > 0 {
                    let slice = self.pending[..flush_len].to_owned();
                    self.pending.drain(..flush_len);
                    out.push(ThinkDelta::Thinking(slice));
                }
                break;
            } else {
                let open = find_open_think_tag(&self.pending);
                let close = find_close_think_tag(&self.pending);
                match (open, close) {
                    (Some((opos, _)), Some((cpos, clen))) if cpos < opos => {
                        let before = &self.pending[..cpos];
                        if !before.is_empty() {
                            out.push(ThinkDelta::Thinking(before.to_owned()));
                        }
                        self.pending.drain(..cpos + clen);
                        let trim_n = self
                            .pending
                            .len()
                            .saturating_sub(self.pending.trim_start_matches(['\r', '\n']).len());
                        if trim_n > 0 {
                            self.pending.drain(..trim_n);
                        }
                        continue;
                    }
                    (Some((opos, olen)), _) => {
                        let before = &self.pending[..opos];
                        if !before.is_empty() {
                            self.emitted_text = true;
                            out.push(ThinkDelta::Text(before.to_owned()));
                        }
                        self.pending.drain(..opos + olen);
                        self.in_think = true;
                        continue;
                    }
                    (None, Some((cpos, clen))) => {
                        let before = &self.pending[..cpos];
                        if !before.is_empty() {
                            out.push(ThinkDelta::Thinking(before.to_owned()));
                        }
                        self.pending.drain(..cpos + clen);
                        let trim_n = self
                            .pending
                            .len()
                            .saturating_sub(self.pending.trim_start_matches(['\r', '\n']).len());
                        if trim_n > 0 {
                            self.pending.drain(..trim_n);
                        }
                        continue;
                    }
                    (None, None) => {
                        let keep = partial_tag_suffix_len(&self.pending);
                        let flush_len = self.pending.len().saturating_sub(keep);
                        if flush_len > 0 {
                            let slice = self.pending[..flush_len].to_owned();
                            self.pending.drain(..flush_len);
                            self.emitted_text = true;
                            out.push(ThinkDelta::Text(slice));
                        }
                        break;
                    }
                }
            }
        }
        out
    }

    pub fn finish(&mut self) -> Option<ThinkDelta> {
        if self.pending.is_empty() {
            return None;
        }
        let tail = std::mem::take(&mut self.pending);
        if self.in_think {
            Some(ThinkDelta::Thinking(tail))
        } else {
            self.emitted_text = true;
            Some(ThinkDelta::Text(tail))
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

/// Sanitizes a raw non-2xx HTTP error response (JSON, plain text, or HTML gateway error)
/// into a compact, printable single-line preview capped at 240 Unicode scalar values.
pub fn sanitize_error_body(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let compact: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let out: String = compact.chars().take(240).collect();
    if out.is_empty() {
        "provider rejected request".to_owned()
    } else {
        out
    }
}
