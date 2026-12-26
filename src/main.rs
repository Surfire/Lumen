use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use lumen::{
    ContentFilter, FilenameFilter, GemmaModel, LocalOpenAiConfig, Mode, Model, ModelBackend,
    PdfHelperPolicy, Scope,
    agent::{
        AgentRuntime,
        loop_engine::classify_error_message,
        tools::search::query_local_index_readonly,
        types::{
            AgentEvent, AgentProviderConfig, AgentRunMode, ApprovalDecisionKind, ApprovalPolicy,
            ApprovalSubmission, ContextAttachment, ProviderApiFormat, RunRequest, ThinkingLevel,
            WebSearchConfig,
        },
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Parse the content filter at the CLI boundary. Omitted fields keep defaults.
fn parse_content_filter(raw: &str) -> Result<ContentFilter, String> {
    serde_json::from_str(raw).map_err(|error| format!("invalid content filter JSON: {error}"))
}

fn parse_filename_filter(raw: &str) -> Result<FilenameFilter, String> {
    serde_json::from_str(raw).map_err(|error| format!("invalid filename filter JSON: {error}"))
}

static STOP_STREAM: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_stream_stop(_: libc::c_int) {
    STOP_STREAM.store(true, Ordering::Release);
}

#[cfg(unix)]
fn install_stream_stop_handler() {
    STOP_STREAM.store(false, Ordering::Release);
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_stream_stop as *const () as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
    }
}

#[cfg(not(any(unix, windows)))]
fn install_stream_stop_handler() {
    STOP_STREAM.store(false, Ordering::Release);
}

#[cfg(windows)]
unsafe extern "system" fn handle_stream_stop(ctrl_type: u32) -> i32 {
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    const CTRL_CLOSE_EVENT: u32 = 2;
    if matches!(
        ctrl_type,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT
    ) {
        STOP_STREAM.store(true, Ordering::Release);
        1
    } else {
        0
    }
}

#[cfg(windows)]
fn install_stream_stop_handler() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    STOP_STREAM.store(false, Ordering::Release);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    REGISTERED.call_once(|| unsafe {
        let _ = SetConsoleCtrlHandler(Some(handle_stream_stop), 1);
    });
}

fn write_json_line<T: Serialize + ?Sized>(value: &T) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_stdout_eof_watchdog() {
    use std::mem::MaybeUninit;
    unsafe {
        let mut st = MaybeUninit::<libc::stat>::uninit();
        if libc::fstat(libc::STDOUT_FILENO, st.as_mut_ptr()) != 0 {
            return;
        }
        if (st.assume_init().st_mode & libc::S_IFMT) != libc::S_IFIFO {
            return;
        }
    }
    let _ = std::thread::Builder::new()
        .name("lumen-watch-stdout-eof".into())
        .spawn(|| unsafe {
            let kq = libc::kqueue();
            if kq < 0 {
                return;
            }
            let change = libc::kevent {
                ident: libc::STDOUT_FILENO as libc::uintptr_t,
                filter: libc::EVFILT_WRITE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            if libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) < 0 {
                libc::close(kq);
                return;
            }
            let mut event = std::mem::zeroed::<libc::kevent>();
            loop {
                let n = libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, std::ptr::null());
                if n < 0 {
                    let err = std::io::Error::last_os_error().raw_os_error();
                    if err == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if n > 0 && (event.flags & (libc::EV_EOF | libc::EV_ERROR)) != 0 {
                    libc::close(kq);
                    std::process::exit(0);
                }
            }
            libc::close(kq);
        });
}

#[cfg(windows)]
fn is_pipe_broken(handle: *mut std::ffi::c_void) -> bool {
    const FILE_PIPE_LOCAL_INFORMATION_CLASS: u32 = 24;
    const FILE_PIPE_DISCONNECTED_STATE: u32 = 1;
    const FILE_PIPE_CLOSING_STATE: u32 = 4;

    #[repr(C)]
    #[allow(dead_code)] // Populated by NtQueryInformationFile ABI.
    struct IoStatusBlock {
        status: isize,
        information: usize,
    }

    #[repr(C)]
    #[allow(dead_code)] // Remaining fields belong to the Win32 FILE_PIPE_LOCAL_INFORMATION ABI struct.
    struct FilePipeLocalInformation {
        named_pipe_type: u32,
        named_pipe_configuration: u32,
        maximum_instances: u32,
        current_instances: u32,
        inbound_quota: u32,
        read_data_available: u32,
        outbound_quota: u32,
        write_quota_available: u32,
        named_pipe_state: u32,
        named_pipe_end: u32,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationFile(
            file_handle: *mut std::ffi::c_void,
            io_status_block: *mut IoStatusBlock,
            file_information: *mut std::ffi::c_void,
            length: u32,
            file_information_class: u32,
        ) -> i32;
    }

    let mut iosb: IoStatusBlock = unsafe { std::mem::zeroed() };
    let mut info: FilePipeLocalInformation = unsafe { std::mem::zeroed() };
    let status = unsafe {
        NtQueryInformationFile(
            handle,
            &raw mut iosb,
            (&raw mut info).cast::<std::ffi::c_void>(),
            std::mem::size_of::<FilePipeLocalInformation>() as u32,
            FILE_PIPE_LOCAL_INFORMATION_CLASS,
        )
    };
    status < 0
        || matches!(
            info.named_pipe_state,
            FILE_PIPE_DISCONNECTED_STATE | FILE_PIPE_CLOSING_STATE
        )
}

#[cfg(windows)]
fn spawn_stdout_eof_watchdog() {
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const FILE_TYPE_PIPE: u32 = 3;
    let invalid_handle = std::ptr::without_provenance_mut::<std::ffi::c_void>(usize::MAX);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut std::ffi::c_void;
        fn GetFileType(h_file: *mut std::ffi::c_void) -> u32;
    }

    struct SendHandle(*mut std::ffi::c_void);
    // SAFETY: Win32 stdout HANDLE is thread-safe for read-only pipe state queries.
    unsafe impl Send for SendHandle {}

    let stdout_handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if stdout_handle.is_null()
        || stdout_handle == invalid_handle
        || unsafe { GetFileType(stdout_handle) } != FILE_TYPE_PIPE
    {
        return;
    }
    // Use read-only NtQueryInformationFile(FilePipeLocalInformation) rather
    // than 0-byte WriteFile so we never acquire the pipe's synchronous I/O
    // lock, block on a full buffer, or inject 0-byte message frames.
    let send_handle = SendHandle(stdout_handle);
    let _ = std::thread::Builder::new()
        .name("lumen-watch-stdout-eof".into())
        .spawn(move || {
            let handle = send_handle;
            loop {
                if is_pipe_broken(handle.0) {
                    std::process::exit(0);
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });
}

#[cfg(not(any(target_os = "macos", windows)))]
fn spawn_stdout_eof_watchdog() {}

#[derive(Parser)]
#[command(version, about = "Lumen — local search / 本地搜索")]
struct Cli {
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}
#[derive(Clone, Copy, ValueEnum)]
enum SearchMode {
    Name,
    Text,
    Semantic,
    All,
}
impl From<SearchMode> for Mode {
    fn from(x: SearchMode) -> Self {
        match x {
            SearchMode::Name => Self::Name,
            SearchMode::Text => Self::Text,
            SearchMode::Semantic => Self::Semantic,
            SearchMode::All => Self::All,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum HeadlessSearchMode {
    All,
    Name,
    Text,
    Semantic,
    Image,
}

impl HeadlessSearchMode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Name => "name",
            Self::Text => "text",
            Self::Semantic => "semantic",
            Self::Image => "image",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum CliAgentMode {
    Readonly,
    Approve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum CliAgentApiFormat {
    #[value(name = "openai_chat", alias = "openai-chat")]
    OpenAiChat,
    #[value(name = "anthropic_messages", alias = "anthropic-messages")]
    AnthropicMessages,
}

impl From<CliAgentApiFormat> for ProviderApiFormat {
    fn from(val: CliAgentApiFormat) -> Self {
        match val {
            CliAgentApiFormat::OpenAiChat => Self::OpenAiChat,
            CliAgentApiFormat::AnthropicMessages => Self::AnthropicMessages,
        }
    }
}

#[derive(Subcommand)]
enum AgentCommand {
    /// Run an autonomous agent turn and stream AgentEvent NDJSON lines on stdout.
    Run(Box<AgentRunArgs>),
}

#[derive(Args, Clone, Debug)]
struct AgentRunArgs {
    goal: String,
    /// Stream structured NDJSON AgentEvent lines on stdout (enabled by default).
    #[arg(long)]
    json: bool,
    /// Security mode: 'readonly' (hard-allowlisted read-only tools, zero DB writes) or 'approve' (interactive NDJSON approval gate).
    #[arg(long, value_enum, default_value = "readonly")]
    mode: CliAgentMode,
    /// Overall wall-clock timeout in seconds before cancelling the run.
    #[arg(long, default_value_t = 120)]
    timeout_secs: u64,
    /// Explicit OpenAI/Anthropic base URL; when omitted, auto-discovers local Mira on 127.0.0.1:8003.
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// Model ID; when omitted with local Mira/OpenAI HTTP, selects the first advertised model.
    #[arg(long, value_name = "ID")]
    model: Option<String>,
    #[arg(long, value_enum, default_value = "openai_chat")]
    api_format: CliAgentApiFormat,
    /// Opt in to plaintext HTTP on private LAN / Tailscale endpoints.
    #[arg(long)]
    allow_lan_http: bool,
    /// Optional web search provider ('deepseek' | 'tavily' | 'exa' | 'searxng').
    #[arg(long, value_name = "PROVIDER")]
    web_search_provider: Option<String>,
    /// Optional web search endpoint override (required for 'searxng').
    #[arg(long, value_name = "URL")]
    web_search_url: Option<String>,
    /// Enable the SSRF-hardened web_fetch tool.
    #[arg(long)]
    enable_web_fetch: bool,
    /// Working directory for relative tool paths and shell execution.
    #[arg(long, value_name = "DIR")]
    workspace: Option<PathBuf>,
    /// Existing session ID to resume and persist (requires --mode approve).
    #[arg(long, value_name = "ID")]
    session: Option<String>,
    /// Persist a new session to agent.db (requires --mode approve).
    #[arg(long)]
    persist: bool,
}
#[derive(Args)]
struct ScopeArgs {
    /// Send scan progress as JSON lines to stderr.
    #[arg(long)]
    progress: bool,
    #[arg(long)]
    root: Vec<PathBuf>,
    #[arg(long)]
    allow: Vec<PathBuf>,
    #[arg(long)]
    deny: Vec<PathBuf>,
    #[arg(long)]
    documents: bool,
    /// Authorize document indexing only below this directory (repeatable).
    #[arg(long)]
    content_root: Vec<PathBuf>,
    /// Recognize text in local images in the selected content folders (requires the app helper).
    #[arg(long, requires = "content_root")]
    image_ocr: bool,
    /// Keep an explicit content selection, including an empty selection.
    #[arg(long)]
    separate_content: bool,
    #[arg(long, requires = "documents")]
    pdf_helper: Option<PathBuf>,
    /// Use this app bundle's PDF extractor and its stable extraction format.
    #[arg(long, conflicts_with = "pdf_helper")]
    bundled_pdf_helper: bool,
    /// Content filter JSON (categories, allow/deny extensions, deny folders).
    /// Without it an explicit scope keeps the saved filter.
    #[arg(long, value_name = "JSON", value_parser = parse_content_filter)]
    content_filter_json: Option<ContentFilter>,
    /// Exclude files by extension or folders by name from the entire index.
    /// On its own this edits the saved scope. Pass {} to clear the exclusions.
    #[arg(long, value_name = "JSON", value_parser = parse_filename_filter)]
    filename_filter_json: Option<FilenameFilter>,
}

impl ScopeArgs {
    /// Keep the two filters independent across explicit scans and watcher restarts.
    fn into_scope(self, database: &Path) -> Result<Scope> {
        let pdf_helper_policy = if self.bundled_pdf_helper {
            Some(PdfHelperPolicy::Bundled)
        } else {
            self.pdf_helper.as_ref().map(|_| PdfHelperPolicy::Manual)
        };
        let content_roots =
            (self.separate_content || !self.content_root.is_empty()).then_some(self.content_root);
        let documents = content_roots
            .as_ref()
            .map_or(self.documents, |roots| !roots.is_empty());
        let mut scope = Scope {
            roots: self.root,
            allow: self.allow,
            deny: self.deny,
            documents,
            content_roots,
            pdf_helper: self.pdf_helper,
            pdf_helper_policy,
            image_ocr: self.image_ocr,
            ..Scope::default()
        };
        if scope == Scope::default() && self.filename_filter_json.is_some() {
            scope = lumen::saved_index_scope(&lumen::open_read(database)?)?
                .context("no saved scope; specify --root to start an index")?;
        } else if let Some(saved) = lumen::open_read(database)
            .ok()
            .and_then(|conn| lumen::saved_index_scope(&conn).ok().flatten())
        {
            if scope != Scope::default() {
                scope.content_filter = saved.content_filter;
            }
            scope.filename_filter = saved.filename_filter;
        }
        if let Some(filter) = self.content_filter_json {
            scope.content_filter = filter;
        }
        if let Some(filter) = self.filename_filter_json {
            scope.filename_filter = filter;
        }
        Ok(scope)
    }
}

#[derive(Args, Clone, Debug, Default)]
struct OpenAiArgs {
    /// Local OpenAI-compatible embedding endpoint URL (loopback http://, unix://, or private LAN http:// with --allow-lan-http).
    #[arg(long, value_name = "URL", requires = "openai_model")]
    openai_url: Option<String>,
    /// Embedding model name served by the local OpenAI-compatible endpoint.
    #[arg(long, value_name = "MODEL", requires = "openai_url")]
    openai_model: Option<String>,
    /// Opt in to private LAN HTTP endpoints (RFC1918, IPv6 ULA, .local mDNS) for self-hosted local OpenAI servers.
    #[arg(long)]
    allow_lan_http: bool,
}

impl OpenAiArgs {
    fn config(self) -> Option<LocalOpenAiConfig> {
        self.openai_url.zip(self.openai_model).map(|(url, model)| {
            LocalOpenAiConfig::new(url, model).with_allow_lan_http(self.allow_lan_http)
        })
    }
}

#[derive(Args)]
struct SemanticArgs {
    /// Select EmbeddingGemma 2 explicitly, including a partially built index for a diagnostic query.
    #[arg(long, conflicts_with_all = ["helper", "language", "openai_url", "openai_model"])]
    gemma: bool,
    /// Override the isolated EmbeddingGemma 2 resource directory.
    #[arg(long, conflicts_with_all = ["helper", "language"], value_name = "DIR")]
    gemma_home: Option<PathBuf>,
    /// Existing local model executable.
    #[arg(long, conflicts_with_all = ["openai_url", "openai_model"])]
    helper: Option<PathBuf>,
    /// Language profile (defaults to en for a helper).
    #[arg(long, requires = "helper")]
    language: Option<String>,
    /// Local OpenAI-compatible embedding endpoint URL (loopback http://, unix://, or private LAN http:// with --allow-lan-http).
    #[arg(long, value_name = "URL", requires = "openai_model", conflicts_with_all = ["gemma", "helper", "language"])]
    openai_url: Option<String>,
    /// Embedding model name served by the local OpenAI-compatible endpoint.
    #[arg(long, value_name = "MODEL", requires = "openai_url", conflicts_with_all = ["gemma", "helper", "language"])]
    openai_model: Option<String>,
    /// Opt in to private LAN HTTP endpoints (RFC1918, IPv6 ULA, .local mDNS) for self-hosted local OpenAI servers.
    #[arg(long)]
    allow_lan_http: bool,
}

enum ConfiguredModel {
    Helper(Model),
    Gemma(GemmaModel),
    LocalOpenAi(LocalOpenAiConfig),
}

impl SemanticArgs {
    fn configure(self) -> Result<Option<ConfiguredModel>> {
        if let Some((url, model)) = self.openai_url.zip(self.openai_model) {
            return Ok(Some(ConfiguredModel::LocalOpenAi(
                LocalOpenAiConfig::new(url, model).with_allow_lan_http(self.allow_lan_http),
            )));
        }
        if self.gemma {
            return Ok(Some(ConfiguredModel::Gemma(GemmaModel::installed(
                self.gemma_home.as_deref(),
            )?)));
        }
        Ok(self.helper.map(|executable| {
            ConfiguredModel::Helper(Model {
                executable,
                language: self.language.unwrap_or_else(|| "en".into()),
            })
        }))
    }
}

impl ConfiguredModel {
    fn backend(&self) -> ModelBackend<'_> {
        match self {
            Self::Helper(model) => ModelBackend::Helper(model),
            Self::Gemma(model) => ModelBackend::Gemma(model),
            Self::LocalOpenAi(config) => ModelBackend::LocalOpenAi(config),
        }
    }
}

#[derive(Subcommand)]
enum Action {
    /// Index the readable startup volume by default, or explicit roots. Metadata only unless --documents.
    Index(ScopeArgs),
    /// Reconcile and maintain an index. Emits JSON ready and updated events. Diagnostics go to stderr.
    Watch {
        #[command(flatten)]
        scope: ScopeArgs,
        /// Allow early cached lookup for a client checking each hit with --check-access.
        #[arg(long)]
        cached_start: bool,
    },
    /// Query a saved index; never implicitly rebuild it.
    Query {
        text: String,
        #[arg(long, value_enum, default_value = "name")]
        mode: SearchMode,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Check live access before returning any cached result.
        #[arg(long)]
        check_access: bool,
        #[command(flatten)]
        semantic: SemanticArgs,
    },
    /// Confirm a previously presented hit by exact path without repeating search.
    ValidateHit {
        #[arg(long)]
        kind: String,
        #[arg(long)]
        availability: String,
        #[arg(long)]
        document_stamp: Option<String>,
        /// Identify the index that produced a stamped hit (required for images).
        #[arg(long)]
        matched_by: Option<String>,
        path: PathBuf,
    },
    /// Apply an explicit document scope without rebuilding the filename catalog.
    ContentScope {
        #[arg(long)]
        content_root: Vec<PathBuf>,
        #[arg(long)]
        bundled_pdf_helper: bool,
        /// Also index text in local images using the app's Apple Vision helper.
        #[arg(long, requires = "content_root")]
        image_ocr: bool,
        /// Replace the saved content filter (JSON); omitted keeps it.
        #[arg(long, value_name = "JSON", value_parser = parse_content_filter)]
        content_filter_json: Option<ContentFilter>,
    },
    /// Estimate a content scope from the saved filename catalog (read-only, no file access).
    PreviewContentScope {
        /// Candidate content folder (repeatable); defaults to the saved content folders.
        #[arg(long)]
        content_root: Vec<PathBuf>,
        /// Candidate content filter JSON; defaults to the saved filter.
        #[arg(long, value_name = "JSON", value_parser = parse_content_filter)]
        content_filter_json: Option<ContentFilter>,
    },
    /// Extract a resumable batch from the saved document scope.
    Content {
        #[arg(long, default_value_t = 8)]
        max: usize,
        /// Keep extracting batches until pending content drains and emit one JSON line per batch.
        #[arg(long)]
        stream: bool,
    },
    /// Opt one local folder into image content indexing, or clear its image vectors.
    ImageScope {
        #[arg(required_unless_present = "clear")]
        root: Option<PathBuf>,
        #[arg(long, conflicts_with = "root")]
        clear: bool,
    },
    /// Read the saved image folder and stored vector count.
    ImageStatus,
    /// Embed the next bounded batch from the opted-in image folder.
    ImageIndex {
        #[arg(long, value_name = "FILE")]
        projector: PathBuf,
        #[arg(long, value_name = "DIR")]
        gemma_home: Option<PathBuf>,
        #[arg(long, value_name = "CURSOR")]
        after: Option<String>,
        #[arg(long, default_value_t = 8)]
        max: usize,
        /// Keep the Gemma vision model running across batches and emit one JSON line per batch.
        #[arg(long)]
        stream: bool,
    },
    /// Serve local text-to-image candidate searches over newline-delimited JSON.
    ImageServe {
        #[arg(long, value_name = "FILE")]
        projector: PathBuf,
        #[arg(long, value_name = "DIR")]
        gemma_home: Option<PathBuf>,
        #[arg(long)]
        check_access: bool,
    },
    /// List eligible attached external volumes and saved availability.
    Volumes,
    /// Explicitly index names from one mounted local external volume.
    IndexVolume {
        /// Emit progress reports as JSON lines on stderr.
        #[arg(long)]
        progress: bool,
        /// Verify that this is still the volume selected by the client.
        #[arg(long)]
        uuid: Option<String>,
        path: PathBuf,
    },
    /// Remove an external volume catalog and its authorization.
    ForgetVolume { uuid: String },
    /// Explain one explicitly selected path using only metadata and the saved index.
    Diagnose {
        #[command(flatten)]
        openai: OpenAiArgs,
        path: PathBuf,
    },
    /// Embed the next batch of document chunks locally (defaults to Gemma).
    Embed {
        #[command(flatten)]
        semantic: SemanticArgs,
        /// Maximum number of encodable chunks to process in this batch.
        #[arg(long, default_value_t = 32)]
        max: usize,
        /// Keep the local model running across batches and emit one JSON line per batch.
        #[arg(long)]
        stream: bool,
    },
    /// Check installed local semantic resources without modifying the index.
    ModelStatus {
        #[arg(long, conflicts_with_all = ["openai_url", "openai_model"])]
        gemma: bool,
        #[arg(long, value_name = "DIR")]
        gemma_home: Option<PathBuf>,
        #[arg(long, default_value = "zh")]
        language: String,
        #[command(flatten)]
        openai: OpenAiArgs,
        /// Launch the worker and check pinned hashes, runtime and model format.
        #[arg(long)]
        verify: bool,
    },
    /// List models advertised by a local (or opted-in private LAN) OpenAI-compatible server.
    OpenaiModels {
        #[arg(long, value_name = "URL")]
        url: String,
        /// Opt in to private LAN HTTP endpoints (RFC1918, IPv6 ULA, .local mDNS).
        #[arg(long)]
        allow_lan_http: bool,
    },
    /// Check whether Gemma has indexed the opted-in document scope and is ready for the launcher.
    GemmaStatus {
        #[arg(long, value_name = "DIR")]
        gemma_home: Option<PathBuf>,
        /// Run a local bilingual retrieval health check before reporting ready.
        #[arg(long)]
        verify: bool,
    },
    /// Reuse a verified Gemma worker for newline-delimited JSON semantic queries on stdio.
    SemanticServe {
        #[arg(long, value_name = "DIR")]
        gemma_home: Option<PathBuf>,
        #[command(flatten)]
        openai: OpenAiArgs,
        #[arg(long)]
        check_access: bool,
    },
    /// Report scan coverage and embedding counts.
    Status {
        /// Include the saved absolute directory rules and document setting.
        #[arg(long)]
        include_scope: bool,
        #[command(flatten)]
        openai: OpenAiArgs,
    },
    /// Persistent newline-delimited JSON query transport on stdio for the desktop launcher.
    Serve {
        #[arg(long)]
        check_access: bool,
    },
    /// Read-only JSON search over the saved local index (credential-filtered, zero cloud download).
    Search {
        query: String,
        /// Emit compact JSON output (accepted explicitly; default output format).
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, value_enum, default_value = "all")]
        mode: HeadlessSearchMode,
        #[arg(long, value_name = "DIR")]
        scope: Option<PathBuf>,
    },
    /// Headless Personal Agent CLI over NDJSON stdio.
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
}
#[derive(Deserialize)]
struct Request {
    id: u64,
    query: String,
    limit: Option<usize>,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ServeOperation {
    #[default]
    Search,
    Validate,
    Recent,
}

#[derive(Deserialize)]
struct ServeRequest {
    id: u64,
    #[serde(default)]
    op: ServeOperation,
    query: Option<String>,
    #[serde(default)]
    mode: Mode,
    limit: Option<usize>,
    check_access: Option<bool>,
    hits: Option<Vec<ValidationHit>>,
}

#[derive(Deserialize)]
struct ValidationHit {
    path: String,
    kind: String,
    availability: String,
    document_stamp: Option<String>,
    matched_by: Option<String>,
}

#[derive(Serialize)]
struct SearchReply {
    id: u64,
    hits: Vec<lumen::Hit>,
}

// Access checks can discard stale cached hits. Fetch candidates before applying
// the client's limit, while respecting each search engine's existing bound.
fn search_checked(
    limit: usize,
    check_access: bool,
    maximum: usize,
    search: impl FnOnce(usize) -> Result<Vec<lumen::Hit>>,
) -> Result<Vec<lumen::Hit>> {
    let requested = limit.clamp(1, maximum);
    let fetch = if check_access {
        requested.saturating_mul(4).min(100)
    } else {
        limit
    };
    let mut hits = search(fetch)?;
    if check_access {
        lumen::verify_cached_access(&mut hits);
        hits.truncate(requested);
    }
    Ok(hits)
}

fn scan_progress(enabled: bool) -> io::Result<Option<lumen::ScanProgressReporter>> {
    enabled
        .then(|| {
            lumen::ScanProgressReporter::start(|event| {
                let mut err = io::stderr().lock();
                serde_json::to_writer(&mut err, &event)?;
                writeln!(err)?;
                err.flush()
            })
        })
        .transpose()
}

fn gemma_status(
    inspection: Result<()>,
    verify: bool,
    coverage: Option<lumen::GemmaCoverage>,
) -> serde_json::Value {
    let available = inspection.is_ok();
    let verified = verify && available;
    let ready = verified
        && coverage
            .as_ref()
            .is_some_and(lumen::GemmaCoverage::searchable);
    json!({
        "backend": "gemma_candidate",
        "model_id": lumen::GEMMA_MODEL_ID,
        "available": available,
        "verified": verified,
        "ready": ready,
        "coverage": coverage,
        "diagnostic": inspection.err().map(|error| format!("{error:#}")),
    })
}

fn local_openai_status(config: &LocalOpenAiConfig, verify: bool) -> serde_json::Value {
    let result: Result<(Option<String>, Option<usize>)> = (|| {
        let worker = lumen::LocalOpenAiWorker::new(config)?;
        if verify {
            let (signature, dims) = worker.probe()?;
            Ok((Some(signature), Some(dims)))
        } else {
            worker.check_reachable()?;
            Ok((None, None))
        }
    })();
    match result {
        Ok((signature, dimensions)) => json!({
            "backend": "local_openai",
            "model_id": signature,
            "signature": signature,
            "dimensions": dimensions,
            "available": true,
            "verified": verify,
            "diagnostic": serde_json::Value::Null,
        }),
        Err(error) => json!({
            "backend": "local_openai",
            "model_id": serde_json::Value::Null,
            "signature": serde_json::Value::Null,
            "dimensions": serde_json::Value::Null,
            "available": false,
            "verified": false,
            "diagnostic": format!("{error:#}"),
        }),
    }
}

const REQUEST_LINE_LIMIT: u64 = 16 * 1024;

#[derive(Serialize)]
struct ValidationReply {
    id: u64,
    valid: Vec<bool>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ServeReply {
    Search(SearchReply),
    Validate(ValidationReply),
}

fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    session: &mut lumen::SearchSession,
    check_access: bool,
) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if std::io::Read::take(&mut input, REQUEST_LINE_LIMIT + 1).read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        anyhow::ensure!(
            line.len() as u64 <= REQUEST_LINE_LIMIT && line.ends_with(b"\n"),
            "invalid serve request frame"
        );
        match serde_json::from_slice::<ServeRequest>(&line) {
            Ok(q) => {
                let result = match q.op {
                    ServeOperation::Search => (|| -> Result<ServeReply> {
                        let query = q.query.context("search requires query")?;
                        let hits = search_checked(
                            q.limit.unwrap_or(20),
                            q.check_access.unwrap_or(check_access),
                            100,
                            |limit| session.search(&query, q.mode, limit),
                        )?;
                        Ok(ServeReply::Search(SearchReply { id: q.id, hits }))
                    })(),
                    ServeOperation::Validate => (|| -> Result<ServeReply> {
                        let hits = q.hits.context("validate requires hits")?;
                        let hits: Vec<_> = hits
                            .iter()
                            .map(|hit| {
                                (
                                    hit.path.as_str(),
                                    hit.kind.as_str(),
                                    hit.availability.as_str(),
                                    hit.document_stamp.as_deref(),
                                    hit.matched_by.as_deref(),
                                )
                            })
                            .collect();
                        Ok(ServeReply::Validate(ValidationReply {
                            id: q.id,
                            valid: session.validate(&hits),
                        }))
                    })(),
                    ServeOperation::Recent => (|| -> Result<ServeReply> {
                        let hits = search_checked(
                            q.limit.unwrap_or(5).clamp(1, 50),
                            q.check_access.unwrap_or(check_access),
                            50,
                            |limit| session.recent_files(limit),
                        )?;
                        Ok(ServeReply::Search(SearchReply { id: q.id, hits }))
                    })(),
                };
                match result {
                    Ok(reply) => serde_json::to_writer(&mut output, &reply)?,
                    Err(error) => serde_json::to_writer(
                        &mut output,
                        &json!({"id":q.id,"error":error.to_string()}),
                    )?,
                }
            }
            Err(error) => serde_json::to_writer(&mut output, &json!({"error":error.to_string()}))?,
        }
        writeln!(output)?;
        output.flush()?;
    }
}

fn serve_gemma(
    mut input: impl BufRead,
    mut output: impl Write,
    mut search: impl FnMut(&str, usize, Option<&str>) -> Result<Vec<lumen::Hit>>,
) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if std::io::Read::take(&mut input, REQUEST_LINE_LIMIT + 1).read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        anyhow::ensure!(
            line.len() as u64 <= REQUEST_LINE_LIMIT && line.ends_with(b"\n"),
            "invalid semantic request frame"
        );
        match serde_json::from_slice::<Request>(&line) {
            Ok(q) => match search(&q.query, q.limit.unwrap_or(20), q.mode.as_deref()) {
                Ok(hits) => serde_json::to_writer(&mut output, &SearchReply { id: q.id, hits })?,
                Err(error) => serde_json::to_writer(
                    &mut output,
                    &json!({"id":q.id,"error":error.to_string()}),
                )?,
            },
            Err(error) => serde_json::to_writer(&mut output, &json!({"error":error.to_string()}))?,
        }
        writeln!(output)?;
        output.flush()?;
    }
}

fn resolve_headless_index_db(explicit_db: Option<&Path>) -> PathBuf {
    if let Some(db) = explicit_db {
        return db.to_path_buf();
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        lumen::standard_database()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let xdg = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .unwrap_or_else(std::env::temp_dir)
            .join("lumen")
            .join("index.sqlite");
        if xdg.is_file() {
            return xdg;
        }
        let std_db = lumen::standard_database();
        if std_db.is_file() {
            return std_db;
        }
        xdg
    }
}

fn non_empty_env(keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn fetch_first_local_openai_model(
    openai_base_url: &str,
    api_key: Option<&str>,
    policy: lumen_net::LocalHttpPolicy,
) -> Result<String> {
    let models_url = lumen_net::normalize_models_endpoint_with_policy(openai_base_url, policy)?;
    let pool = lumen_net::LoopbackHttpPool::new_with_policy(
        1,
        lumen_net::ResponseLimits {
            label: "local models discovery",
            max_headers: 16 * 1024,
            max_body: 512 * 1024,
            max_chunk_line: 4 * 1024,
            max_trailers: 8 * 1024,
            reject_redirects: true,
        },
        policy,
    );
    let mut headers = vec![
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Connection".to_owned(), "close".to_owned()),
    ];
    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        headers.push(("Authorization".to_owned(), format!("Bearer {k}")));
    }
    let mut req = lumen_net::HttpStreamRequest::get(models_url, headers)
        .with_timeout_secs(5)
        .with_max_response_bytes(512 * 1024)
        .with_local_http_policy(policy);
    req.local_http_policy = policy;
    let resp = pool.send_request_with_policy(&req, policy, &AtomicBool::new(false))?;
    if !(200..300).contains(&resp.status) {
        let detail = lumen_net::sanitize_error_body(&resp.body);
        if detail.is_empty() {
            anyhow::bail!("GET /models returned HTTP {}", resp.status);
        }
        anyhow::bail!("GET /models returned HTTP {}: {detail}", resp.status);
    }
    let val: serde_json::Value =
        serde_json::from_slice(&resp.body).context("invalid JSON payload from GET /models")?;
    if let Some(arr) = val.get("data").and_then(serde_json::Value::as_array) {
        for item in arr {
            if let Some(id) = item
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Ok(id.to_owned());
            }
        }
    }
    if let Some(arr) = val.get("models").and_then(serde_json::Value::as_array) {
        for item in arr {
            let id_opt = item
                .as_str()
                .or_else(|| item.get("id").and_then(serde_json::Value::as_str))
                .or_else(|| item.get("name").and_then(serde_json::Value::as_str));
            if let Some(id) = id_opt.map(str::trim).filter(|s| !s.is_empty()) {
                return Ok(id.to_owned());
            }
        }
    }
    anyhow::bail!("no models advertised at '{openai_base_url}'")
}

fn resolve_headless_agent_provider(
    base_url: Option<&str>,
    model: Option<&str>,
    api_format: ProviderApiFormat,
    allow_lan_http: bool,
    mira_probe_override: Option<&str>,
) -> Result<AgentProviderConfig> {
    let explicit_model = model.map(str::trim).filter(|s| !s.is_empty());
    if let Some(raw_base) = base_url.map(str::trim).filter(|s| !s.is_empty()) {
        let policy = lumen_net::LocalHttpPolicy::from_allow_lan(allow_lan_http);
        let api_key = match api_format {
            ProviderApiFormat::AnthropicMessages => {
                non_empty_env(&["LUMEN_API_KEY", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"])
            }
            ProviderApiFormat::OpenAiChat => non_empty_env(&[
                "LUMEN_API_KEY",
                "OPENAI_API_KEY",
                "MIRA_API_KEY",
                "DEEPSEEK_API_KEY",
            ]),
        };
        let resolved_model = match explicit_model {
            Some(m) => m.to_owned(),
            None if api_format == ProviderApiFormat::OpenAiChat
                && lumen_net::is_allowed_http_base_url(raw_base, policy) =>
            {
                fetch_first_local_openai_model(raw_base, api_key.as_deref(), policy)
                    .context("no --model specified and failed auto-selecting model from local OpenAI endpoint")?
            }
            None => {
                anyhow::bail!("provider model must not be empty; pass --model <id>");
            }
        };
        return Ok(AgentProviderConfig {
            id: "cli".to_owned(),
            name: "CLI Provider".to_owned(),
            base_url: raw_base.to_owned(),
            model: resolved_model,
            api_key,
            api_format,
            allow_lan_http,
        });
    }

    // No --base-url supplied: auto-probe local Mira (`http://127.0.0.1:8003/.well-known/mira.json`).
    let discovery = lumen_net::discover_mira(
        mira_probe_override,
        lumen_net::LocalHttpPolicy::LoopbackOnly,
        lumen_net::DEFAULT_MIRA_DISCOVERY_TIMEOUT,
    )
    .map_err(|err| {
        anyhow::anyhow!(
            "no provider configured (--base-url omitted) and local Mira discovery failed: {err}"
        )
    })?;
    let api_key = non_empty_env(&["LUMEN_API_KEY", "MIRA_API_KEY", "OPENAI_API_KEY"]);
    if discovery.auth_required && api_key.is_none() {
        anyhow::bail!(
            "local Mira v{} requires authentication; set MIRA_API_KEY or LUMEN_API_KEY",
            discovery.version
        );
    }
    let resolved_model = match explicit_model {
        Some(m) => m.to_owned(),
        None => fetch_first_local_openai_model(
            &discovery.openai_base_url,
            api_key.as_deref(),
            lumen_net::LocalHttpPolicy::LoopbackOnly,
        )
        .context("discovered local Mira but failed fetching model list from /models")?,
    };
    Ok(AgentProviderConfig {
        id: "mira-local".to_owned(),
        name: format!("Mira v{}", discovery.version),
        base_url: discovery.openai_base_url,
        model: resolved_model,
        api_key,
        api_format: ProviderApiFormat::OpenAiChat,
        allow_lan_http: false,
    })
}

fn build_cli_web_search_config(args: &AgentRunArgs) -> Option<WebSearchConfig> {
    let provider = args
        .web_search_provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if provider.is_empty() && !args.enable_web_fetch {
        return None;
    }
    let api_key = match provider.as_str() {
        "deepseek" => non_empty_env(&[
            "LUMEN_WEB_SEARCH_API_KEY",
            "DEEPSEEK_API_KEY",
            "LUMEN_API_KEY",
        ]),
        "tavily" => non_empty_env(&["LUMEN_WEB_SEARCH_API_KEY", "TAVILY_API_KEY"]),
        "exa" => non_empty_env(&["LUMEN_WEB_SEARCH_API_KEY", "EXA_API_KEY"]),
        "searxng" => non_empty_env(&["LUMEN_WEB_SEARCH_API_KEY", "SEARXNG_API_KEY"]),
        _ => non_empty_env(&["LUMEN_WEB_SEARCH_API_KEY"]),
    };
    Some(WebSearchConfig {
        enabled: !provider.is_empty(),
        provider,
        api_key,
        base_url: args
            .web_search_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        allow_lan_http: args.allow_lan_http,
        allow_web_fetch: args.enable_web_fetch,
    })
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StdinControlFrame {
    ApprovalResponse {
        approval_id: String,
        decision: ApprovalDecisionKind,
        #[serde(default)]
        note: Option<String>,
    },
    Cancel,
}

enum HeadlessAgentMsg {
    Event(Box<AgentEvent>),
    StdinLine(String),
    StdinEof,
}

fn emit_cli_agent_error_and_exit(run_id: &str, session_id: Option<String>, message: &str) -> ! {
    let classified = classify_error_message(message);
    let ev = AgentEvent::Error {
        run_id: run_id.to_owned(),
        session_id,
        code: classified.code,
        message: message.to_owned(),
        retryable: Some(classified.retryable),
        suggested_action: Some(classified.suggested_action),
        retry_after_secs: classified.retry_after_secs,
        technical_detail: classified.technical_detail,
    };
    let _ = write_json_line(&ev);
    std::process::exit(1);
}

fn run_headless_agent_cli(explicit_db: Option<&Path>, args: AgentRunArgs) -> Result<()> {
    let _ = args.json;
    if args.mode == CliAgentMode::Readonly && (args.persist || args.session.is_some()) {
        emit_cli_agent_error_and_exit(
            "run_init",
            None,
            "--persist and --session require --mode approve; --mode readonly never writes to agent.db",
        );
    }

    let index_db = resolve_headless_index_db(explicit_db);
    let agent_home_dir = match explicit_db {
        Some(custom_db) => custom_db
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir)
            .join("agent"),
        None => lumen::agent::default_agent_home(),
    };
    let agent_db_path = agent_home_dir.join("agent.db");

    let provider = match resolve_headless_agent_provider(
        args.base_url.as_deref(),
        args.model.as_deref(),
        args.api_format.into(),
        args.allow_lan_http,
        None,
    ) {
        Ok(p) => p,
        Err(err) => emit_cli_agent_error_and_exit("run_init", None, &format!("{err:#}")),
    };

    let runtime = match AgentRuntime::open_headless(
        agent_db_path,
        index_db.is_file().then_some(index_db),
        agent_home_dir,
        None,
    ) {
        Ok(rt) => rt,
        Err(err) => emit_cli_agent_error_and_exit("run_init", None, &format!("{err:#}")),
    };

    let workspace_dir = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok());

    let session_id = match args.mode {
        CliAgentMode::Readonly => None,
        CliAgentMode::Approve => {
            if let Some(sid) = args
                .session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(sid.to_owned())
            } else if args.persist {
                match runtime.store().create_session(
                    &args.goal,
                    workspace_dir.as_deref().and_then(Path::to_str),
                    Some(&provider.id),
                    Some(&provider.model),
                ) {
                    Ok(created) => Some(created.id),
                    Err(err) => {
                        emit_cli_agent_error_and_exit("run_init", None, &format!("{err:#}"))
                    }
                }
            } else {
                None
            }
        }
    };

    let run_mode = match args.mode {
        CliAgentMode::Readonly => AgentRunMode::HeadlessReadonly,
        CliAgentMode::Approve => AgentRunMode::HeadlessApprove,
    };
    let web_search = build_cli_web_search_config(&args);
    let req = RunRequest {
        session_id: session_id.clone(),
        prompt: args.goal.clone(),
        mode: run_mode,
        approval_policy: ApprovalPolicy::Ask,
        thinking_level: ThinkingLevel::Auto,
        workspace_dir,
        provider,
        context: ContextAttachment::default(),
        max_steps: None,
        locale: None,
        web_search,
    };

    install_stream_stop_handler();
    let (tx, rx) = std::sync::mpsc::channel::<HeadlessAgentMsg>();

    if args.mode == CliAgentMode::Approve {
        let tx_stdin = tx.clone();
        let _ = std::thread::Builder::new()
            .name("lumen-agent-stdin".into())
            .spawn(move || {
                let stdin = io::stdin();
                let mut reader = stdin.lock();
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match std::io::Read::take(&mut reader, 64 * 1024).read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => {
                            let _ = tx_stdin.send(HeadlessAgentMsg::StdinEof);
                            break;
                        }
                        Ok(_) => {
                            if let Ok(line) = String::from_utf8(buf.clone()) {
                                let trimmed = line.trim();
                                if !trimmed.is_empty()
                                    && tx_stdin
                                        .send(HeadlessAgentMsg::StdinLine(trimmed.to_owned()))
                                        .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                }
            });
    }

    let tx_events = tx.clone();
    let run_id = match runtime.start_run(req, move |ev| {
        let _ = tx_events.send(HeadlessAgentMsg::Event(Box::new(ev)));
    }) {
        Ok(id) => id,
        Err(err) => emit_cli_agent_error_and_exit("run_init", session_id, &format!("{err:#}")),
    };
    drop(tx);

    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(args.timeout_secs.max(1));
    let mut pending_approval_id: Option<String> = None;
    let mut stdin_eof_seen = false;
    let mut cancel_sent = false;
    let mut timed_out = false;
    let mut exit_failed = false;

    loop {
        if !cancel_sent {
            if STOP_STREAM.load(Ordering::Acquire) {
                let _ = runtime.cancel_run(&run_id);
                cancel_sent = true;
                exit_failed = true;
            } else if std::time::Instant::now() >= deadline {
                timed_out = true;
                let _ = runtime.cancel_run(&run_id);
                cancel_sent = true;
                exit_failed = true;
            }
        }

        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(HeadlessAgentMsg::Event(ev_box)) => {
                let ev = *ev_box;
                if let AgentEvent::ApprovalRequired { ref prompt } = ev {
                    pending_approval_id = Some(prompt.approval_id.clone());
                }
                let is_terminal =
                    matches!(ev, AgentEvent::TurnDone { .. } | AgentEvent::Error { .. });
                match &ev {
                    AgentEvent::Error { .. } => exit_failed = true,
                    AgentEvent::TurnDone {
                        cancelled: true, ..
                    } => exit_failed = true,
                    _ => {}
                }
                write_json_line(&ev)?;

                // If stdin already hit EOF before or right as ApprovalRequired arrived, deny immediately instead of hanging!
                if stdin_eof_seen && let Some(aid) = pending_approval_id.take() {
                    let _ = runtime.submit_approval(&ApprovalSubmission {
                        run_id: run_id.clone(),
                        approval_id: aid,
                        decision: ApprovalDecisionKind::Deny,
                        note: Some("stdin reached EOF while waiting for approval".to_owned()),
                    });
                    let _ = runtime.cancel_run(&run_id);
                    cancel_sent = true;
                }

                if is_terminal {
                    break;
                }
            }
            Ok(HeadlessAgentMsg::StdinLine(line)) => {
                if let Ok(ctrl) = serde_json::from_str::<StdinControlFrame>(&line) {
                    match ctrl {
                        StdinControlFrame::ApprovalResponse {
                            approval_id,
                            decision,
                            note,
                        } => {
                            if pending_approval_id.as_deref() == Some(approval_id.as_str()) {
                                pending_approval_id = None;
                            }
                            let _ = runtime.submit_approval(&ApprovalSubmission {
                                run_id: run_id.clone(),
                                approval_id,
                                decision,
                                note,
                            });
                        }
                        StdinControlFrame::Cancel => {
                            let _ = runtime.cancel_run(&run_id);
                            cancel_sent = true;
                            exit_failed = true;
                        }
                    }
                }
            }
            Ok(HeadlessAgentMsg::StdinEof) => {
                stdin_eof_seen = true;
                if let Some(aid) = pending_approval_id.take() {
                    let _ = runtime.submit_approval(&ApprovalSubmission {
                        run_id: run_id.clone(),
                        approval_id: aid,
                        decision: ApprovalDecisionKind::Deny,
                        note: Some("stdin reached EOF while waiting for approval".to_owned()),
                    });
                    let _ = runtime.cancel_run(&run_id);
                    cancel_sent = true;
                    exit_failed = true;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    runtime.cancel_all_and_wait();
    if timed_out {
        let ev = AgentEvent::Error {
            run_id,
            session_id,
            code: "timeout".to_owned(),
            message: format!("agent run timed out after {}s", args.timeout_secs.max(1)),
            retryable: Some(true),
            suggested_action: Some("retry".to_owned()),
            retry_after_secs: None,
            technical_detail: None,
        };
        let _ = write_json_line(&ev);
        std::process::exit(1);
    }
    if exit_failed {
        std::process::exit(1);
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let explicit_db = cli.db.clone();
    let db = cli.db.unwrap_or_else(lumen::standard_database);
    match cli.command {
        Action::Index(args) => {
            let progress = scan_progress(args.progress)?;
            let scope = args.into_scope(&db)?;
            let stats = lumen::scan_with_progress(&db, &scope, progress.as_ref())?;
            drop(progress);
            println!("{}", serde_json::to_string_pretty(&stats)?);
        }
        Action::Watch {
            scope,
            cached_start,
        } => {
            // Keep the long-lived filesystem watcher on low priority / efficiency cores.
            lumen::set_background_process_priority();
            let progress = scan_progress(scope.progress)?;
            let scope = scope.into_scope(&db)?;
            spawn_stdout_eof_watchdog();
            lumen::watch_with_launch_progress(
                &db,
                &scope,
                progress.as_ref(),
                cached_start,
                |event| {
                    let mut out = io::stdout().lock();
                    serde_json::to_writer(&mut out, &event)?;
                    writeln!(out)?;
                    out.flush()?;
                    Ok(())
                },
            )?;
        }
        Action::Query {
            text,
            mode,
            limit,
            check_access,
            semantic,
        } => {
            let permits_semantic = lumen::query_allows_semantic(&text);
            if matches!(mode, SearchMode::Semantic) && !permits_semantic {
                println!("[]");
                return Ok(());
            }
            let gemma_home = semantic.gemma_home.clone();
            let model = permits_semantic
                .then(|| semantic.configure())
                .transpose()?
                .flatten();
            let hits = search_checked(limit, check_access, 100, |limit| {
                Ok(if model.is_none() && matches!(mode, SearchMode::Semantic) {
                    lumen::GemmaSearchSession::open(
                        &db,
                        &GemmaModel::installed(gemma_home.as_deref())?,
                    )?
                    .search(&text, limit)?
                } else {
                    let conn =
                        lumen::open_read(&db).context("no usable index; run lumen index first")?;
                    lumen::search_with_backend(
                        &conn,
                        &text,
                        mode.into(),
                        limit,
                        model.as_ref().map(ConfiguredModel::backend),
                    )?
                })
            })?;
            println!("{}", serde_json::to_string_pretty(&hits)?);
        }
        Action::ValidateHit {
            path,
            kind,
            availability,
            document_stamp,
            matched_by,
        } => {
            let valid = lumen::validate_hit(
                &db,
                &path,
                &kind,
                &availability,
                document_stamp.as_deref(),
                matched_by.as_deref(),
            );
            println!("{}", json!({"valid":valid}));
        }
        Action::ContentScope {
            content_root,
            bundled_pdf_helper,
            image_ocr,
            content_filter_json,
        } => {
            println!(
                "{}",
                lumen::apply_content_scope_with_filter(
                    &db,
                    content_root,
                    bundled_pdf_helper,
                    image_ocr,
                    content_filter_json,
                )?
            );
        }
        Action::PreviewContentScope {
            content_root,
            content_filter_json,
        } => {
            println!(
                "{}",
                serde_json::to_string(&lumen::preview_content_scope(
                    &db,
                    content_root,
                    content_filter_json
                )?)?
            );
        }
        Action::Content { max, stream } => {
            // Only this short-lived worker and its extractor children run at low priority.
            lumen::set_background_process_priority();
            if stream {
                install_stream_stop_handler();
                lumen::ContentBatch::stream(&db, max, &STOP_STREAM, write_json_line)?;
            } else {
                println!(
                    "{}",
                    serde_json::to_string(&lumen::index_content(&db, max)?)?
                );
            }
        }
        Action::Volumes => println!("{}", serde_json::to_string(&lumen::volumes(&db))?),
        Action::IndexVolume {
            path,
            progress,
            uuid,
        } => {
            let progress = scan_progress(progress)?;
            let stats = lumen::index_volume(&db, &path, uuid.as_deref(), progress.as_ref())?;
            drop(progress);
            println!("{}", serde_json::to_string(&stats)?);
        }
        Action::ForgetVolume { uuid } => {
            println!("{}", json!({"removed":lumen::forget_volume(&db, &uuid)?}));
        }
        Action::Diagnose { openai, path } => {
            let diagnosis = match openai.config() {
                Some(config) => lumen::diagnose_local_openai(&db, &path, &config)?,
                None => lumen::diagnose(&db, &path),
            };
            println!("{}", serde_json::to_string(&diagnosis)?);
        }
        Action::Embed {
            semantic,
            max,
            stream,
        } => {
            // Keep batch semantic embedding and its llama-server child on low priority / efficiency cores.
            lumen::set_background_process_priority();
            let gemma_home = semantic.gemma_home.clone();
            let model = match semantic.configure()? {
                Some(model) => model,
                None => ConfiguredModel::Gemma(GemmaModel::installed(gemma_home.as_deref())?),
            };
            if stream {
                install_stream_stop_handler();
                lumen::EmbedBatch::stream(
                    &db,
                    model.backend(),
                    max,
                    &STOP_STREAM,
                    write_json_line,
                )?;
            } else {
                println!(
                    "{}",
                    serde_json::to_string(&lumen::embed_batch(&db, model.backend(), max)?)?
                );
            }
        }
        Action::ModelStatus {
            gemma: _,
            gemma_home,
            language: _,
            openai,
            verify,
        } => {
            if let Some(config) = openai.config() {
                println!("{}", local_openai_status(&config, verify));
            } else {
                let inspection = GemmaModel::installed(gemma_home.as_deref())
                    .and_then(|model| model.inspect(verify));
                println!("{}", gemma_status(inspection, verify, None));
            }
        }
        Action::OpenaiModels {
            url,
            allow_lan_http,
        } => {
            let policy = lumen::LocalHttpPolicy::from_allow_lan(allow_lan_http);
            let models = lumen::local_openai::list_models_for_url_with_policy(&url, policy)?;
            println!(
                "{}",
                serde_json::to_string(&json!({"url": url, "models": models}))?
            );
        }
        Action::GemmaStatus { gemma_home, verify } => {
            let conn = lumen::open_read(&db)?;
            let inspection = GemmaModel::installed(gemma_home.as_deref())
                .and_then(|model| model.inspect(verify));
            let coverage = lumen::gemma_coverage(&conn)?;
            println!("{}", gemma_status(inspection, verify, Some(coverage)));
        }
        Action::ImageScope { root, clear: _ } => {
            println!(
                "{}",
                serde_json::to_string(&lumen::image_scope(&db, root.as_deref())?)?
            );
        }
        Action::ImageStatus => {
            println!("{}", serde_json::to_string(&lumen::image_status(&db)?)?);
        }
        Action::ImageIndex {
            projector,
            gemma_home,
            after,
            max,
            stream,
        } => {
            // Keep batch image embedding and its llama-server child on low priority / efficiency cores.
            lumen::set_background_process_priority();
            let model = GemmaModel::installed(gemma_home.as_deref())?;
            if stream {
                install_stream_stop_handler();
                lumen::ImageSearchSession::index_stream(
                    &db,
                    &model,
                    &projector,
                    after.as_deref(),
                    max,
                    &STOP_STREAM,
                    write_json_line,
                )?;
            } else {
                println!(
                    "{}",
                    serde_json::to_string(&lumen::image_batch(
                        &db,
                        &model,
                        &projector,
                        after.as_deref(),
                        max
                    )?)?
                );
            }
        }
        Action::ImageServe {
            projector,
            gemma_home,
            check_access,
        } => {
            let model = GemmaModel::installed(gemma_home.as_deref())?;
            let mut session = lumen::ImageSearchSession::open(&db, &model, projector)?;
            serve_gemma(
                io::stdin().lock(),
                io::BufWriter::new(io::stdout().lock()),
                |query, limit, _mode| {
                    search_checked(limit, check_access, 20, |limit| {
                        if check_access {
                            session.search_candidates(query, limit)
                        } else {
                            session.search(query, limit)
                        }
                    })
                },
            )?;
        }
        Action::SemanticServe {
            gemma_home,
            openai,
            check_access,
        } => {
            let session = match openai.config() {
                Some(config) => lumen::GemmaSearchSession::open_local_openai_with_gemma_home(
                    &db,
                    &config,
                    gemma_home.as_deref(),
                )?,
                None => lumen::GemmaSearchSession::open(
                    &db,
                    &GemmaModel::installed(gemma_home.as_deref())?,
                )?,
            };
            serve_gemma(
                io::stdin().lock(),
                io::BufWriter::new(io::stdout().lock()),
                |query, limit, mode| {
                    let maximum = if mode == Some("image") { 20 } else { 100 };
                    search_checked(limit, check_access, maximum, |limit| match mode {
                        Some("image") => session.search_images(query, limit),
                        _ => session.search(query, limit),
                    })
                },
            )?;
        }
        Action::Status {
            include_scope,
            openai,
        } => {
            let conn = lumen::open_read(&db)?;
            let report = match openai.config() {
                Some(config) => lumen::status_with_local_openai(&conn, &config)?,
                None => lumen::status(&conn)?,
            };
            let report = lumen::attach_scope(&conn, report, include_scope)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Action::Serve { check_access } => {
            let mut search = lumen::SearchSession::open(&db)
                .context("no usable index; run lumen index first")?;
            serve(
                io::stdin().lock(),
                io::BufWriter::new(io::stdout().lock()),
                &mut search,
                check_access,
            )?;
        }
        Action::Search {
            query,
            json: _,
            limit,
            mode,
            scope,
        } => {
            let search_db = resolve_headless_index_db(explicit_db.as_deref());
            let resolved_scope = match scope {
                Some(raw_scope) => match lumen::agent::policy::resolve_tool_path(
                    &raw_scope.to_string_lossy(),
                    std::env::current_dir().ok().as_deref(),
                ) {
                    Ok(p) => Some(p),
                    Err(err) => {
                        write_json_line(&json!({
                            "ok": false,
                            "error": {
                                "code": "invalid_scope",
                                "message": format!("{err:#}"),
                            }
                        }))?;
                        std::process::exit(1);
                    }
                },
                None => None,
            };
            match query_local_index_readonly(
                &search_db,
                &query,
                mode.as_str(),
                limit,
                resolved_scope.as_deref(),
            ) {
                Ok(report) => write_json_line(&report)?,
                Err(err) => {
                    write_json_line(&json!({
                        "ok": false,
                        "error": {
                            "code": "search_failed",
                            "message": format!("{err:#}"),
                        }
                    }))?;
                    std::process::exit(1);
                }
            }
        }
        Action::Agent { command } => match command {
            AgentCommand::Run(args) => run_headless_agent_cli(explicit_db.as_deref(), *args)?,
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[cfg(target_os = "macos")]
    fn create_unique_temp_dir(prefix: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for attempt in 0..1000_u64 {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{n}-{attempt}"));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return std::fs::canonicalize(&candidate).unwrap_or(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create temp dir {}: {err}", candidate.display()),
            }
        }
        panic!(
            "failed to allocate unique temp directory under {}",
            base.display()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn checked_search_fills_limit_after_discarding_stale_candidates() {
        use std::{fs, path::PathBuf};
        let dir = create_unique_temp_dir("lumen-overfetch");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let root = dir.join("root");
        fs::create_dir(&root).unwrap();
        for name in ["match-a.txt", "match-b.txt", "match-c.txt", "match-d.txt"] {
            fs::write(root.join(name), "candidate").unwrap();
        }
        let db = dir.join("index.sqlite");
        lumen::scan(
            &db,
            &lumen::Scope {
                roots: vec![root],
                ..lumen::Scope::default()
            },
        )
        .unwrap();
        let mut session = lumen::SearchSession::open(&db).unwrap();
        let candidates = session.search("match", Mode::Name, 4).unwrap();
        assert_eq!(candidates.len(), 4);
        fs::remove_file(&candidates[0].path).unwrap();
        let hits = search_checked(2, true, 100, |limit| {
            session.search("match", Mode::Name, limit)
        })
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, candidates[1].path);
        assert_eq!(hits[1].path, candidates[2].path);
        let unchecked = search_checked(2, false, 100, |limit| {
            session.search("match", Mode::Name, limit)
        })
        .unwrap();
        assert_eq!(unchecked.len(), 2);
        assert_eq!(unchecked[0].path, candidates[0].path);
    }

    #[test]
    fn semantic_json_lines_keep_their_limit_and_request_identity() {
        let prefix = br#"{"id":1,"query":"first","limit":9}"#;
        let limit = REQUEST_LINE_LIMIT as usize;
        let mut input = prefix.to_vec();
        input.resize(limit - 1, b' ');
        input.push(b'\n');
        input.extend_from_slice(
            b"invalid json\n{\"id\":2,\"query\":\"second\"}\n{\"id\":3,\"query\":\"photo\",\"mode\":\"image\",\"limit\":8}\n",
        );
        let mut seen = Vec::new();
        let mut output = Vec::new();
        serve_gemma(Cursor::new(input), &mut output, |query, limit, mode| {
            seen.push((query.to_owned(), limit, mode.map(str::to_owned)));
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                ("first".into(), 9, None),
                ("second".into(), 20, None),
                ("photo".into(), 8, Some("image".into())),
            ]
        );
        let replies: Vec<serde_json::Value> = output
            .split_inclusive(|&byte| byte == b'\n')
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0], json!({"id":1,"hits":[]}));
        assert!(replies[1]["error"].is_string());
        assert_eq!(replies[2], json!({"id":2,"hits":[]}));
        assert_eq!(replies[3], json!({"id":3,"hits":[]}));
    }

    #[test]
    fn semantic_framing_stops_before_reading_or_processing_an_excess_line() {
        let limit = REQUEST_LINE_LIMIT as usize;
        for (input, bytes_read) in [(vec![b' '; limit * 2], limit + 1), (b"{}".to_vec(), 2)] {
            let mut input = Cursor::new(input);
            let mut output = Vec::new();
            let result = serve_gemma(&mut input, &mut output, |_, _, _| {
                panic!("invalid frame reached the worker")
            });
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("invalid semantic request frame")
            );
            assert_eq!(input.position(), bytes_read as u64);
            assert!(output.is_empty());
        }
    }

    #[test]
    fn model_status_accepts_gemma_and_rejects_removed_bge_flags() {
        assert!(Cli::try_parse_from(["lumen", "model-status", "--gemma"]).is_ok());
        assert!(Cli::try_parse_from(["lumen", "model-status"]).is_ok());
        assert!(Cli::try_parse_from(["lumen", "model-status", "--language", "zh"]).is_ok());
        assert!(Cli::try_parse_from(["lumen", "embed", "--bge"]).is_err());
        assert!(Cli::try_parse_from(["lumen", "model-status", "--bge-home", "/tmp"]).is_err());
    }

    #[test]
    fn headless_search_and_agent_cli_flags_parse_and_auto_discover_local_mira() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };

        assert!(
            Cli::try_parse_from([
                "lumen",
                "search",
                "quarterly report",
                "--json",
                "--limit",
                "10",
                "--mode",
                "all",
                "--scope",
                "/tmp",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "lumen",
                "agent",
                "run",
                "summarize repository",
                "--json",
                "--mode",
                "readonly",
                "--timeout-secs",
                "90",
                "--api-format",
                "anthropic_messages",
                "--web-search-provider",
                "searxng",
                "--web-search-url",
                "http://127.0.0.1:8080",
                "--enable-web-fetch",
                "--workspace",
                "/tmp",
            ])
            .is_ok()
        );

        // Mock local Mira serving `/.well-known/mira.json` and `/v1/models`.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut sock);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                }
                let body = if req_line.starts_with("GET /.well-known/mira.json ") {
                    serde_json::json!({
                        "service": "mira",
                        "version": "0.5.0",
                        "openai_base_url": format!("http://127.0.0.1:{port}/v1"),
                        "auth_required": false,
                        "capabilities": ["chat", "embeddings"],
                        "local_models": 2,
                        "cloud_providers": 1
                    })
                    .to_string()
                } else {
                    assert!(
                        req_line.starts_with("GET /v1/models "),
                        "unexpected request: {req_line}"
                    );
                    serde_json::json!({
                        "data": [
                            { "id": "qwen3-coder-30b" },
                            { "id": "deepseek-chat" }
                        ]
                    })
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });

        let resolved = resolve_headless_agent_provider(
            None,
            None,
            ProviderApiFormat::OpenAiChat,
            false,
            Some(&format!("http://127.0.0.1:{port}")),
        )
        .unwrap();
        assert_eq!(resolved.id, "mira-local");
        assert_eq!(resolved.base_url, format!("http://127.0.0.1:{port}/v1"));
        assert_eq!(resolved.model, "qwen3-coder-30b");
        assert_eq!(resolved.api_format, ProviderApiFormat::OpenAiChat);
        srv.join().unwrap();
    }

    #[test]
    fn cli_openai_flags_enforce_pairing_conflicts_and_gemma_home_coexistence() {
        // Valid OpenAI flag usage across all supported subcommands.
        for args in [
            vec![
                "lumen",
                "embed",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
                "--stream",
            ],
            vec![
                "lumen",
                "semantic-serve",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
                "--gemma-home",
                "/tmp/gemma",
            ],
            vec![
                "lumen",
                "model-status",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
                "--verify",
            ],
            vec![
                "lumen",
                "status",
                "--include-scope",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
            ],
            vec![
                "lumen",
                "diagnose",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
                "--",
                "/tmp/doc.txt",
            ],
            vec![
                "lumen",
                "openai-models",
                "--url",
                "http://127.0.0.1:8000/v1",
            ],
            vec![
                "lumen",
                "openai-models",
                "--url",
                "http://192.168.1.100:11434/v1",
                "--allow-lan-http",
            ],
            vec![
                "lumen",
                "model-status",
                "--openai-url",
                "http://192.168.1.100:11434/v1",
                "--openai-model",
                "bge-m3",
                "--allow-lan-http",
            ],
            vec![
                "lumen",
                "embed",
                "--openai-url",
                "http://192.168.1.100:11434/v1",
                "--openai-model",
                "bge-m3",
                "--allow-lan-http",
            ],
        ] {
            assert!(
                Cli::try_parse_from(&args).is_ok(),
                "expected valid CLI args: {args:?}"
            );
        }

        // Conflicts & missing pair flags must be rejected.
        for bad in [
            vec!["lumen", "embed", "--openai-url", "http://127.0.0.1:8000/v1"],
            vec!["lumen", "embed", "--openai-model", "bge-m3"],
            vec![
                "lumen",
                "embed",
                "--gemma",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
            ],
            vec![
                "lumen",
                "embed",
                "--helper",
                "/bin/true",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
            ],
            vec![
                "lumen",
                "model-status",
                "--gemma",
                "--openai-url",
                "http://127.0.0.1:8000/v1",
                "--openai-model",
                "bge-m3",
            ],
            vec!["lumen", "openai-models"],
        ] {
            assert!(
                Cli::try_parse_from(&bad).is_err(),
                "expected invalid CLI args to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn local_openai_status_emits_expected_local_model_status_fields() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            thread,
        };

        let bad = local_openai_status(
            &LocalOpenAiConfig {
                url: "https://api.openai.com/v1".into(),
                model: "text-embedding-3-small".into(),
                allow_lan_http: false,
            },
            true,
        );
        assert_eq!(bad["available"], false);
        assert_eq!(bad["verified"], false);
        assert!(bad["signature"].is_null());
        assert!(bad["dimensions"].is_null());
        assert!(
            bad["diagnostic"]
                .as_str()
                .is_some_and(|s| s.contains("https"))
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0_u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let _ = reader;
                let reply = if req_line.starts_with("GET /v1/models ") {
                    let payload = r#"{"data":[{"id":"bge-m3"}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                } else {
                    let v = [1.0_f32; 16];
                    let payload =
                        serde_json::to_string(&json!({"data": [{"index": 0, "embedding": v}]}))
                            .unwrap();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                };
                stream.write_all(reply.as_bytes()).unwrap();
                let _ = stream.flush();
            }
        });

        let cfg = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "bge-m3".into(),
            allow_lan_http: false,
        };
        let unchecked = local_openai_status(&cfg, false);
        assert_eq!(unchecked["available"], true);
        assert_eq!(unchecked["verified"], false);
        assert!(unchecked["signature"].is_null());
        assert!(unchecked["dimensions"].is_null());
        assert!(unchecked["diagnostic"].is_null());

        let verified = local_openai_status(&cfg, true);
        assert_eq!(verified["available"], true);
        assert_eq!(verified["verified"], true);
        assert_eq!(verified["signature"], "openai-local:bge-m3@16");
        assert_eq!(verified["dimensions"], 16);
        assert!(verified["diagnostic"].is_null());

        server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_watchdog_and_ctrl_handler_behave_cleanly() {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreatePipe(
                h_read_pipe: *mut *mut c_void,
                h_write_pipe: *mut *mut c_void,
                lp_pipe_attributes: *const c_void,
                n_size: u32,
            ) -> i32;
            fn GetFileType(h_file: *mut c_void) -> u32;
            fn CloseHandle(h_object: *mut c_void) -> i32;
        }

        install_stream_stop_handler();
        assert!(!STOP_STREAM.load(Ordering::Acquire));

        let mut read_pipe = std::ptr::null_mut();
        let mut write_pipe = std::ptr::null_mut();
        assert_ne!(
            unsafe { CreatePipe(&mut read_pipe, &mut write_pipe, std::ptr::null(), 0) },
            0
        );
        assert_eq!(unsafe { GetFileType(write_pipe) }, 3);
        assert!(!is_pipe_broken(write_pipe));
        unsafe { CloseHandle(read_pipe) };
        assert!(is_pipe_broken(write_pipe));
        unsafe { CloseHandle(write_pipe) };
    }
}
