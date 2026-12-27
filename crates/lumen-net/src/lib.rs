//! Unified pure-std HTTP/1.1 loopback keep-alive transport, lightweight `rustls`
//! public HTTPS client, Mira auto-discovery, provider endpoint normalization, and
//! RFC 8895 / LLM SSE streaming parser for Lumen.

pub mod endpoint;
pub mod loopback;
pub mod mira;
pub mod public_http;
pub mod sse;
pub mod transport;

pub use endpoint::{
    LocalHttpPolicy, MAX_API_KEY_BYTES, MAX_MODEL_ID_BYTES, MAX_URL_BYTES, ParsedLoopback,
    ProviderApiFormat, is_allowed_http_base_url, is_allowed_local_http_host,
    is_local_or_private_lan_ip, is_loopback_base_url, is_private_lan_ip, is_tailscale_ip,
    is_valid_mdns_local_host, is_valid_tailscale_magicdns_host, normalize_models_endpoint,
    normalize_models_endpoint_with_policy, normalize_provider_endpoint,
    normalize_provider_endpoint_with_policy, parse_local_http_with_policy, parse_loopback_http,
    validate_api_key, validate_local_http_syntax, validate_model_id,
};
pub use loopback::{LoopbackHttpPool, ResponseLimits};
pub use mira::*;
pub use public_http::*;
pub use sse::{
    MAX_SSE_EVENT_BYTES, MAX_SSE_LINE_BYTES, ProviderSseEvent, SseFrame, SseParser, StreamFormat,
    StreamSniffer, ThinkDelta, ThinkTagSplitter, decode_anthropic_sse_frame,
    decode_openai_sse_frame, sanitize_error_body,
};
pub use transport::{
    DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_REQUEST_TIMEOUT_SECS, HttpMethod, HttpResponse,
    HttpStreamOutcome, HttpStreamRequest, HttpTransport, HybridHttpTransport,
};
