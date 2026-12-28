#ifndef LUMEN_CORE_H
#define LUMEN_CORE_H

#ifdef __cplusplus
extern "C" {
#endif

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct LumenSessionHandle LumenSessionHandle;
typedef struct LumenSemanticHandle LumenSemanticHandle;
typedef struct LumenAgentHandle LumenAgentHandle;

/* Open a read-only catalog. Paths must be nonempty NUL-terminated UTF-8. root_path may
 * be NULL; the saved catalog scope is authoritative, as with lumen serve.
 * Returns NULL on failure.
 * Concurrency: search/recent and aux (status/excerpt/validate) use independent internal
 * lanes/locks so status/excerpt/validate never serialize behind active search calls.
 * Close must still run after all in-flight calls on the handle have returned. */
LumenSessionHandle *lumen_session_open(const char *database_path, const char *root_path);
LumenSessionHandle *lumen_session_open_lane(const char *database_path, const char *root_path,
                                            bool with_name_index);

/* One NUL-terminated UTF-8 JSON request (no line framing). Use the lumen serve
 * name/text search, cached-hit validation, status, or excerpt fields; op may be omitted,
 * otherwise it must match the function. Status accepts optional include_scope,
 * openai_url, openai_model, and allow_lan_http (default false; when both openai_* fields
 * are set, status includes local_openai coverage and scope if include_scope is true). Replies
 * carry id and hits/valid/status/context, or error (with id if decoded). Free every reply with
 * lumen_string_free. */
char *lumen_session_search_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_validate_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_status_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_excerpt_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_recent_json(LumenSessionHandle *handle, const char *request_json);

/* Zero-copy binary search hot path (no JSON serialization, no per-keystroke CString).
 * Packed native-endian wire format written directly into caller-owned out_buf:
 *   [LumenBinHitsHeader (16 bytes)]
 *   [LumenBinHitRecord  (88 bytes) * hit_count]
 *   [UTF-8 string arena referenced by (offset, len) pairs relative to out_buf]
 */
#define LUMEN_BIN_MAGIC 0x4E4D554Cu
#define LUMEN_BIN_VERSION 2u

#define LUMEN_BIN_OK 0
#define LUMEN_BIN_ERR_BUFFER_SMALL 1
#define LUMEN_BIN_ERR_INVALID_ARG (-1)
#define LUMEN_BIN_ERR_INTERNAL (-2)
#define LUMEN_BIN_ERR_PANIC (-3)

#define LUMEN_MODE_NAME 0u
#define LUMEN_MODE_TEXT 1u

#define LUMEN_HIT_FLAG_HAS_SNIPPET (1u << 0)
#define LUMEN_HIT_FLAG_HAS_DOCUMENT_STAMP (1u << 1)
#define LUMEN_HIT_FLAG_HAS_PDF_PAGE (1u << 2)
#define LUMEN_HIT_FLAG_HAS_SCORE (1u << 3)
#define LUMEN_HIT_FLAG_HAS_MTIME (1u << 4)
#define LUMEN_HIT_FLAG_HAS_SIZE_BYTES (1u << 5)

typedef struct LumenBinHitsHeader {
    uint32_t magic;
    uint16_t version;
    uint16_t flags;
    uint32_t hit_count;
    uint32_t total_bytes;
} LumenBinHitsHeader;

typedef struct LumenBinHitRecord {
    uint32_t path_off;
    uint32_t path_len;
    uint32_t name_off;
    uint32_t name_len;
    uint32_t kind_off;
    uint32_t kind_len;
    uint32_t availability_off;
    uint32_t availability_len;
    uint32_t matched_by_off;
    uint32_t matched_by_len;
    uint32_t snippet_off;
    uint32_t snippet_len;
    uint32_t document_stamp_off;
    uint32_t document_stamp_len;
    uint32_t pdf_page;
    uint32_t flags;
    double score;
    int64_t mtime;
    uint64_t size_bytes;
} LumenBinHitRecord;

/* Execute an in-process name or text search and pack hits directly into caller's out_buf.
 * query_ptr/query_len is a UTF-8 byte slice (need not be NUL-terminated; interior NULs are rejected).
 * mode: LUMEN_MODE_NAME (0) or LUMEN_MODE_TEXT (1). limit: 0 uses default (20), else 1..=100.
 * Always writes the exact required byte length to *out_required_bytes (when non-NULL).
 * Returns LUMEN_BIN_OK (0) on success, LUMEN_BIN_ERR_BUFFER_SMALL (1) if out_buf is NULL
 * or out_cap is too small, or a negative LUMEN_BIN_ERR_* code on error/panic. */
int32_t lumen_session_search_bin(
    LumenSessionHandle *handle,
    const uint8_t *query_ptr,
    size_t query_len,
    uint32_t mode,
    uint32_t limit,
    bool check_access,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_required_bytes
);

/* Fetch recent files directly into caller's out_buf. limit: 0 uses default (5), else 1..=50.
 * Uses the same buffer sizing and return code contract as lumen_session_search_bin. */
int32_t lumen_session_recent_bin(
    LumenSessionHandle *handle,
    uint32_t limit,
    bool check_access,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_required_bytes
);

char *lumen_preview_xlsx_json(const uint8_t *bytes, size_t len);

/* Shared Rust domain & preview crate C FFI bridges (free every reply with lumen_string_free).
 * Replies carry {"result":...} or {"error":str}. */

/* Evaluate arithmetic, unit conversion, or 31-currency exchange via lumen-domain::calc.
 * request_json: {"query":str,"rates"?:CurrencyRateSnapshot,"options"?:CalcOptions}. */
char *lumen_domain_calc_json(const char *request_json);

/* Expand snippet template variables ({{date}}, {{time}}, {{datetime}}, {{clipboard}})
 * in a single non-recursive UTF-8-bounded pass via lumen-domain::snippets.
 * request_json: {"template":str,"clipboard"?:str,"now"?:{"year":i32,"month":u32,"day":u32,"hour":u32,"minute":u32}}. */
char *lumen_domain_snippet_expand_json(const char *request_json);

/* Compute multi-display window placement, auto-tile geometry, or parse `win ...` commands
 * via lumen-domain::window_layout.
 * request_json: {"op"?:"parse_command"|"placement"|"auto_tile"|"swap"|"rotate",...}. */
char *lumen_domain_window_layout_json(const char *request_json);

/* Classify whether clipboard text contains a sensitive expiring secret (API key, JWT,
 * PEM private key, Bearer token) or contextual OTP/verification code via
 * lumen-domain::clipboard_policy. NULL or invalid UTF-8 safely returns false. */
bool lumen_is_sensitive_clipboard_text(const char *text);

/* Pure-Rust clipboard query parsing (kind/size/time/app/sort filters + leading `img <query>`),
 * Tab filter hint suggestions, multi-field lexical search, and lexical+enriched fusion
 * via lumen-domain::clipboard_search (zero I/O, zero UI deps).
 * request_json:
 *   - {"op":"parse","query":str,"ui_filter"?:"all"|"text"|"image"|"file"|"pinned",
 *      "ui_sort"?:"relevance"|"time_desc"|"time_asc"|"size_desc"|"size_asc",
 *      "now_ms"?:u64,"tz_offset_secs"?:i32}
 *     -> {"result":{...EffectiveClipboardQuery,"eligible_for_enriched":bool}}
 *   - {"op":"lexical"|"search","query":str,"ui_filter"?:str,"ui_sort"?:str,
 *      "now_ms"?:u64,"tz_offset_secs"?:i32,"items":[ClipboardLexicalCandidate],"limit"?:usize}
 *     (ClipboardLexicalCandidate accepts optional captured_at_ms, byte_size, source_bundle_id)
 *   - {"op":"hints","query":str,"recent_apps"?:[str],"is_zh"?:bool}
 *     -> {"result":{"hints":[{"code":str,"desc":str,"replacement":str,"primary":bool}]}}
 *   - {"op":"fuse","lexical":[ClipboardSearchHit],"enriched":[ClipboardSearchHit],
 *      "sort"?:"relevance"|"time_desc"|"time_asc"|"size_desc"|"size_asc",
 *      "meta"?:{id:{"captured_at_ms":u64,"byte_size"?:u64}},"limit"?:usize}
 * Replies carry {"result":...} or {"error":str}. Free every reply with lumen_string_free. */
char *lumen_domain_clipboard_search_json(const char *request_json);

/* Background clipboard vector cache management (clipboard-vectors.sqlite, 0600, secure_delete=ON).
 * Never embeds sensitive clipboard items (secrets/API keys/JWTs/PEM/OTPs) and drops embedding
 * workers immediately after each batch (zero idle RAM).
 * request_json:
 *   - {"op":"index_texts"|"index_images"|"delete"|"prune"|"clear",
 *      "vectors_db_path":str,"gemma_home"?:str,"projector"?:str,"openai_url"?:str,
 *      "openai_model"?:str,"allow_lan_http"?:bool,"max_batch"?:usize,
 *      "ids"?:[str],"texts"?:[{"id":str,"digest":str,"text":str,"sensitive"?:bool}],
 *      "images"?:[{"id":str,"digest":str,"png_b64"?:str,"image_path"?:str}]}
 *     -> {"result":{"processed":usize}}
 *   - {"op":"status","vectors_db_path":str,"gemma_home"?:str,"openai_model"?:str,
 *      "text_model_id"?:str,"check_images"?:bool,
 *      "text_candidates"?:[{"id":str,"digest":str}],
 *      "image_candidates"?:[{"id":str,"digest":str}]}
 *     -> {"result":{"indexed_text_count":usize,"indexed_image_count":usize,
 *                   "missing_text_ids":[str],"missing_image_ids":[str]}}
 *     (Strictly read-only: never creates an empty DB file when vectors_db_path is absent.)
 * Replies carry {"result":...} or {"error":str}. Free with lumen_string_free. */
char *lumen_clipboard_index_json(const char *request_json);

/* Score and rank open browser tabs against query via lumen-domain::browser_tabs.
 * tabs_json is a NUL-terminated UTF-8 JSON array of BrowserTab objects; query is a
 * NUL-terminated UTF-8 query string ("" lists active-first tabs when main_search_blend is false).
 * Returns an owned NUL-terminated JSON array of ScoredBrowserTab objects (free with
 * lumen_string_free), or NULL on invalid pointers/UTF-8/JSON. */
char *lumen_rank_browser_tabs_json(
    const char *tabs_json,
    const char *query,
    size_t max_results,
    bool main_search_blend
);

/* Config-time cross-platform shortcut registry, validation, conflict resolution, and swap
 * engine via lumen-domain::keybindings (never called on per-keystroke hot paths).
 * request_json: {"op":"resolve"|"set"|"reset_one"|"check_global_conflict",
 *                "platform":"macos"|"windows","overrides"?:{action_id:str|null},
 *                "global_hotkey"?:str,"action_id"?:str,"chord"?:str|null,
 *                "conflict_mode"?:"reject"|"replace"|"swap","candidate_global"?:str}. */
char *lumen_domain_keybindings_json(const char *request_json);

/* Config-time cross-platform panel density & width metrics via lumen-domain::panel_layout (#175).
 * request_json: {"platform":"macos"|"windows","density"?:"standard"|"compact",
 *                "custom_width"?:u16,"proposed_width"?:i32,"proposed_height"?:i32,
 *                "work_width"?:i32,"work_height"?:i32}. */
char *lumen_domain_panel_layout_json(const char *request_json);

/* Request-time strict translation prompt builder & output sanitizer via
 * lumen-domain::translation_prompt (#178).
 * request_json: {"op"?:"build"|"sanitize_output","source_lang"?:str,"target_lang":str,
 *                "text":str,"style"?:"standard"|"technical"|"polished",
 *                "custom_prompt"?:str,"model"?:str,"delimiter_tag"?:str}. */
char *lumen_domain_translation_prompt_json(const char *request_json);

/* Config-time cross-platform settings search catalog and contextual `?` help guidance
 * via lumen-domain::settings_catalog (loaded once when Settings opens; never on hot paths).
 * request_json: {"op":"snapshot"|"search","platform":"macos"|"windows","query"?:str}. */
char *lumen_domain_settings_catalog_json(const char *request_json);

/* On-demand redacted diagnostics report formatter via lumen-domain::diagnostics
 * (invoked only on explicit user Export Diagnostics action; never on hot paths).
 * request_json: serialized lumen_domain::diagnostics::DiagnosticsReport JSON.
 * Reply carries {"result":{"report":str,"bytes":usize}} or {"error":str}. */
char *lumen_domain_format_diagnostics_json(const char *request_json);

/* Host ECDSA P-256 signature verification callback over decoded update payload bytes.
 * Return true iff sig_ptr[..sig_len] is a valid P-256 signature over payload_ptr[..payload_len]. */
typedef bool (*LumenP256VerifyCallback)(
    const uint8_t *payload_ptr,
    size_t payload_len,
    const uint8_t *sig_ptr,
    size_t sig_len,
    void *ctx
);

/* Verify and evaluate a SignedUpdateEnvelope against AntiRollbackState via lumen-domain::update_envelope.
 * request_json: {"envelope":<object|string>,"state":AntiRollbackState}.
 * Passing NULL verify_cb is rejected fail-closed. */
char *lumen_domain_update_verify_json(
    const char *request_json,
    LumenP256VerifyCallback verify_cb,
    void *verify_ctx
);

/* Fuse lexical name and body-text lanes via lumen-domain::search_fusion
 * (strong names -> body text -> optional weak path filler, or monotonic explicit sort).
 * request_json: {"name_hits":[{"key":str,"is_weak_path"?:bool,"mtime"?:i64,"size_bytes"?:u64,"is_dir"?:bool}],
 *                "text_hits":[{"key":str,"is_weak_path"?:bool,"mtime"?:i64,"size_bytes"?:u64,"is_dir"?:bool}],
 *                "include_weak_paths"?:bool,"limit":usize,
 *                "sort"?:"relevance"|"time_desc"|"time_asc"|"size_desc"|"size_asc"}.
 * Reply carries {"result":{"items":[{"source":"name"|"text","index":usize,"merged_text_index"?:usize}],"strong_count":usize}}
 * or {"error":str}. Free every reply with lumen_string_free. */
char *lumen_fuse_lexical_lanes_json(const char *request_json);

/* Zero-allocation Double-Tap Modifier Hotkey state machine via lumen-domain::double_tap (#94).
 * Flat 64-byte POD state matching #[repr(C)] lumen_domain::double_tap::DoubleTapState (align 8). */
#define LUMEN_DT_MOD_CONTROL 1u
#define LUMEN_DT_MOD_ALT 2u
#define LUMEN_DT_MOD_SHIFT 3u
#define LUMEN_DT_MOD_SUPER 4u

#define LUMEN_DT_EVENT_TARGET_DOWN 1u
#define LUMEN_DT_EVENT_TARGET_UP 2u
#define LUMEN_DT_EVENT_INTERRUPT 3u

#define LUMEN_DT_ACTION_NONE 0u
#define LUMEN_DT_ACTION_TRIGGER 1u

typedef struct LumenDoubleTapState {
    uint8_t target;
    uint8_t phase;
    uint8_t has_triggered;
    uint8_t _pad[5];
    uint64_t first_down_ms;
    uint64_t first_up_ms;
    uint64_t second_down_ms;
    uint64_t last_trigger_ms;
    uint64_t max_hold_ms;
    uint64_t max_interval_ms;
    uint64_t cooldown_ms;
} LumenDoubleTapState;

/* Initialize *state for target_modifier (LUMEN_DT_MOD_*). Returns false on NULL or invalid modifier. */
bool lumen_double_tap_init(LumenDoubleTapState *state, uint8_t target_modifier);

/* Reset transient phase and timestamps while keeping target and timing configuration. NULL is a no-op. */
void lumen_double_tap_reset(LumenDoubleTapState *state);

/* Advance the double-tap state machine by one event (LUMEN_DT_EVENT_*).
 * Returns LUMEN_DT_ACTION_TRIGGER (1) on a clean double-tap completion, else LUMEN_DT_ACTION_NONE (0).
 * NULL pointers and invalid discriminants fail closed without panicking. */
uint8_t lumen_double_tap_step(
    LumenDoubleTapState *state,
    uint8_t event_kind,
    uint64_t now_ms,
    bool other_modifier_or_mouse_down
);

/* Parse Markdown in linear O(N) time and render sanitized HTML via lumen-preview::markdown.
 * request_json: {"markdown":str,"image_map"?:{raw:mapped},"include_ast"?:bool}. */
char *lumen_preview_markdown_html_json(const char *request_json);

/* Sanitize HTML fragment or inject strict offline CSP into standalone HTML via lumen-preview::html_sanitizer.
 * request_json: {"html":str,"mode"?:"fragment"|"standalone_csp","allow_classes"?:bool,"csp"?:str}. */
char *lumen_preview_sanitize_html_json(const char *request_json);

/* Probe a local or private-LAN Mira instance (`GET /.well-known/mira.json`) with bounded
 * timeout, redirect refusal, and host-parity anti-phishing validation via lumen-net::mira.
 * base_url may be NULL or "" (defaults to "http://127.0.0.1:8003").
 * When allow_lan_http is false, strictly enforces loopback-only policy; when true, permits
 * private LAN (RFC 1918), Tailscale CGNAT/ULA, .local mDNS, and *.ts.net MagicDNS.
 * Reply carries {"ok":true,"discovery":{...}} or {"ok":false,"error":str}.
 * Free every reply with lumen_string_free. */
char *lumen_discover_mira_json(const char *base_url, bool allow_lan_http);

/* Stateless read-only JSON RPC. database_path must be nonempty NUL-terminated UTF-8 for
 * "content_preview", "diagnose", "volumes", and "image_status", and may be NULL for
 * "openai_models" and "validate_local_http".
 * Supported requests:
 *   - {"id":u64,"op":"content_preview","roots":[str],"filter"?:ContentFilter}
 *   - {"id":u64,"op":"diagnose","path":str,"openai_url"?:str,"openai_model"?:str,"allow_lan_http"?:bool}
 *   - {"id":u64,"op":"openai_models","url":str,"allow_lan_http"?:bool}
 *   - {"id":u64,"op":"validate_local_http","url":str,"allow_lan_http"?:bool}
 *   - {"id":u64,"op":"volumes"}
 *   - {"id":u64,"op":"image_status"}
 *   - {"id":u64,"op":"migrate_import","path":str}
 *   - {"id":u64,"op":"rag_retrieve","query":str,"scope_dir"?:str,"files"?:[str],"max_excerpts"?:usize,"max_total_bytes"?:usize}
 * Replies carry {"id":u64,"result":<op_json>} or {"id"?:u64,"error":str}.
 * Free every reply with lumen_string_free. */
char *lumen_rpc_json(const char *database_path, const char *request_json);

/* Open a stateful semantic/image search handle lazily without starting child runtimes.
 * database_path must be nonempty NUL-terminated UTF-8. config_json is NUL-terminated
 * UTF-8 JSON: {"gemma_home"?:str,"openai_url"?:str,"openai_model"?:str,"allow_lan_http"?:bool,"projector"?:str}.
 * When projector is set, the handle opens ImageSearchSession lazily on first search;
 * otherwise it opens GemmaSearchSession (local OpenAI when openai_url + openai_model are
 * set, or built-in Gemma). Returns NULL on invalid pointers/JSON/config.
 * Serialize all calls on each handle, including lumen_semantic_close. */
LumenSemanticHandle *lumen_semantic_open_json(const char *database_path, const char *config_json);

/* Execute a semantic or image query on a LumenSemanticHandle.
 * Request JSON: {"id":u64,"query":str,"mode"?:"semantic"|"image","limit"?:usize,"check_access"?:bool}.
 * Replies carry {"id":u64,"hits":[...]} or {"id"?:u64,"error":str}.
 * Free every reply with lumen_string_free. */
char *lumen_semantic_search_json(LumenSemanticHandle *handle, const char *request_json);

/* Execute enriched clipboard search (indexed file-body lookup + text/image semantic scoring)
 * reusing a warm LumenSemanticHandle without touching the filesystem or loading mmproj.
 * handle may be NULL when only allow_file_body is enabled (using index_db_path in request).
 * Request JSON: {"id":u64,"query":str,"ui_filter"?:str,"index_db_path"?:str,
 *                "vectors_db_path":str,"live_clips":[LiveClipRef],
 *                "allow_file_body"?:bool,"allow_text_semantic"?:bool,
 *                "allow_image_semantic"?:bool,"limit"?:usize,
 *                "now_ms"?:u64,"tz_offset_secs"?:i32}.
 * (LiveClipRef accepts optional captured_at_ms, byte_size, source_app, source_bundle_id.)
 * Replies carry {"id":u64,"hits":[ClipboardSearchHit]} or {"id"?:u64,"error":str}.
 * Free every reply with lumen_string_free. */
char *lumen_semantic_clipboard_search_json(LumenSemanticHandle *handle, const char *request_json);

/* Release cached vector matrices if idle for at least max_idle_secs (0 uses the
 * hardware-adaptive idle TTL). Returns 1 if evicted, 0 if untouched, -1 on error. */
int32_t lumen_semantic_trim_idle(LumenSemanticHandle *handle, uint64_t max_idle_secs);

/* Interrupt any in-flight SQLite search query on this session lock-free.
 * Safe to call from another thread while lumen_session_search_* is executing;
 * caller must ensure lumen_session_close does not run concurrently. NULL is a no-op. */
void lumen_session_interrupt(LumenSessionHandle *handle);

/* NULL is a no-op. Release each non-NULL handle and reply exactly once. */
void lumen_session_close(LumenSessionHandle *handle);
void lumen_semantic_close(LumenSemanticHandle *handle);
void lumen_string_free(char *ptr);

/* Embedded Rust Pi-style Personal Agent C ABI.
 * All callbacks may fire on a background worker thread; do not assume main-thread delivery. */
typedef void (*LumenAgentEventCallback)(const char *event_json, void *ctx);
typedef bool (*LumenHttpChunkSink)(const uint8_t *bytes, size_t len, void *sink_ctx);
typedef bool (*LumenCancelCheck)(void *cancel_ctx);

/* Host HTTPS streaming callback (e.g. macOS URLSession honoring system proxies & root CAs).
 * request_json: {"method":"POST"|"GET","url":str,"headers":[[k,v],...],"body":str,"timeout_secs":u64}
 * Return HTTP status code (e.g. 200), 0 if cancelled, or negative on transport error. */
typedef int32_t (*LumenHttpPostStreamCallback)(
    const char *request_json,
    LumenHttpChunkSink sink,
    void *sink_ctx,
    LumenCancelCheck is_cancelled,
    void *cancel_ctx,
    char *err_buf,
    size_t err_buf_len,
    void *ctx
);

/* Open a lazy agent handle backed by private agent_db_path and agent_home_dir.
 * index_db_path, scripts_dir, and http_cb may be NULL. Free with lumen_agent_close. */
LumenAgentHandle *lumen_agent_open(
    const char *agent_db_path,
    const char *index_db_path,
    const char *agent_home_dir,
    const char *scripts_dir,
    LumenHttpPostStreamCallback http_cb,
    void *http_ctx
);

/* Synchronous session/memory/skill/backup RPC. Free reply with lumen_string_free. */
char *lumen_agent_rpc_json(LumenAgentHandle *handle, const char *request_json);

/* Start a background agent turn. Streams AgentEvent JSON via event_cb.
 * Returns {"run_id":str} or {"error":str}. Free reply with lumen_string_free. */
char *lumen_agent_start_run_json(
    LumenAgentHandle *handle,
    const char *request_json,
    LumenAgentEventCallback event_cb,
    void *event_ctx
);

/* Submit an L1/L2 approval decision: {"run_id":str,"approval_id":str,"decision":"allow_once"|"deny"|"ran_in_terminal","note"?:str}. */
char *lumen_agent_approve_json(LumenAgentHandle *handle, const char *request_json);

/* Cancel an active run (interrupts streaming, wakes pending approvals, kills child process tree). */
bool lumen_agent_cancel_run(LumenAgentHandle *handle, const char *run_id);

/* Cancel all active runs, wait for worker threads, and release the handle. NULL is a no-op. */
void lumen_agent_close(LumenAgentHandle *handle);

/* macOS ships libarchive without SDK headers; expose only the ZIP reader ABI used by LauncherUpdater. */
struct archive;
struct archive_entry;
struct archive *archive_read_new(void);
int archive_read_support_format_zip(struct archive *);
int archive_read_open_filename(struct archive *, const char *, unsigned long);
int archive_read_next_header(struct archive *, struct archive_entry **);
int archive_read_extract(struct archive *, struct archive_entry *, int);
int archive_read_free(struct archive *);
const char *archive_error_string(struct archive *);
const char *archive_entry_pathname(struct archive_entry *);
void archive_entry_set_pathname(struct archive_entry *, const char *);
#define ARCHIVE_OK 0
#define ARCHIVE_EOF 1
#define ARCHIVE_EXTRACT_NO_OVERWRITE 0x0008
#define ARCHIVE_EXTRACT_SECURE_SYMLINKS 0x0100
#define ARCHIVE_EXTRACT_SECURE_NODOTDOT 0x0200

#ifdef __cplusplus
}
#endif
#endif
