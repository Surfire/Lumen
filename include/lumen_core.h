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
 * Returns NULL on failure. Serialize all calls on each handle, including close. */
LumenSessionHandle *lumen_session_open(const char *database_path, const char *root_path);
LumenSessionHandle *lumen_session_open_lane(const char *database_path, const char *root_path,
                                            bool with_name_index);

/* One NUL-terminated UTF-8 JSON request (no line framing). Use the lumen serve
 * name/text search, cached-hit validation, status, or excerpt fields; op may be omitted,
 * otherwise it must match the function. Status accepts optional include_scope,
 * openai_url, and openai_model (when both openai_* fields are set, status includes
 * local_openai coverage and scope if include_scope is true). Replies carry id and
 * hits/valid/status/context, or error (with id if decoded). Free every reply with
 * lumen_string_free. */
char *lumen_session_search_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_validate_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_status_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_excerpt_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_session_recent_json(LumenSessionHandle *handle, const char *request_json);
char *lumen_preview_xlsx_json(const uint8_t *bytes, size_t len);

/* Stateless read-only JSON RPC. database_path must be nonempty NUL-terminated UTF-8 for
 * "content_preview", "diagnose", "volumes", and "image_status", and may be NULL for
 * "openai_models".
 * Supported requests:
 *   - {"id":u64,"op":"content_preview","roots":[str],"filter"?:ContentFilter}
 *   - {"id":u64,"op":"diagnose","path":str,"openai_url"?:str,"openai_model"?:str}
 *   - {"id":u64,"op":"openai_models","url":str}
 *   - {"id":u64,"op":"volumes"}
 *   - {"id":u64,"op":"image_status"}
 *   - {"id":u64,"op":"migrate_import","path":str}
 *   - {"id":u64,"op":"rag_retrieve","query":str,"scope_dir"?:str,"files"?:[str],"max_excerpts"?:usize,"max_total_bytes"?:usize}
 * Replies carry {"id":u64,"result":<op_json>} or {"id"?:u64,"error":str}.
 * Free every reply with lumen_string_free. */
char *lumen_rpc_json(const char *database_path, const char *request_json);

/* Open a stateful semantic/image search handle lazily without starting child runtimes.
 * database_path must be nonempty NUL-terminated UTF-8. config_json is NUL-terminated
 * UTF-8 JSON: {"gemma_home"?:str,"openai_url"?:str,"openai_model"?:str,"projector"?:str}.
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

/* Release cached vector matrices if idle for at least max_idle_secs (0 uses the
 * hardware-adaptive idle TTL). Returns 1 if evicted, 0 if untouched, -1 on error. */
int32_t lumen_semantic_trim_idle(LumenSemanticHandle *handle, uint64_t max_idle_secs);

/* NULL is a no-op. Release each non-NULL handle and reply exactly once. */
void lumen_session_close(LumenSessionHandle *handle);
void lumen_semantic_close(LumenSemanticHandle *handle);
void lumen_string_free(char *ptr);

/* Embedded Rust Pi-style Personal Agent C ABI.
 * All callbacks may fire on a background worker thread; do not assume main-thread delivery. */
typedef void (*LumenAgentEventCallback)(const char *event_json, void *ctx);
typedef bool (*LumenHttpChunkSink)(const uint8_t *bytes, size_t len, void *sink_ctx);
typedef bool (*LumenCancelCheck)(void *cancel_ctx);

/* Host HTTPS POST streaming callback (e.g. macOS URLSession honoring system proxies & root CAs).
 * request_json: {"url":str,"headers":[[k,v],...],"body":str,"timeout_secs":u64}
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
