//! Local OpenAI-compatible embedding client, pinned Gemma runtime supervisor,
//! HTTP/1.1 keep-alive transport pool, and embedding model backend.

pub mod gemma;
pub mod host;
pub mod http_pool;
pub mod local_openai;
pub mod model;

pub use gemma::{
    GemmaBackend, GemmaInstallStatus, GemmaModel, ID as GEMMA_MODEL_ID,
    last_runtime_stderr_excerpt as gemma_last_runtime_stderr_excerpt,
};
pub use local_openai::{
    LocalOpenAiConfig, LocalOpenAiWorker, ValidatedEndpoint, validate_local_http_url,
    validate_local_http_url_syntax, validate_loopback_url,
};
pub use model::{Encoder, Model, ModelBackend, Role, Unencodable};
