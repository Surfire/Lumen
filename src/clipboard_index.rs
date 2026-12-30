//! Private clipboard vector cache (`clipboard-vectors.sqlite`) and enriched search engine.
//!
//! Shared by macOS (via C FFI in `src/ffi.rs`) and Windows (direct Rust calls):
//! - Stores compact L2-normalized IEEE 754 f16 vectors in an owner-only (`0o600` on Unix)
//!   SQLite database configured with `secure_delete = ON` and `auto_vacuum = FULL`.
//! - Strictly skips sensitive clipboard text (secrets, API keys, JWTs, PEM private keys, OTPs)
//!   before any model worker is started or written to disk.
//! - Runs zero-filesystem-read enriched search combining `index.sqlite` file-body lookup
//!   (`availability IN ('local', 'provider_metadata_only')`) with text and image semantic scoring
//!   reusing the active [`GemmaSearchSession`] without ever loading `mmproj` on the query path.

use crate::{
    GemmaModel, GemmaSearchSession, LocalOpenAiConfig, LocalOpenAiWorker, absolute,
    content::has_table,
    diagnose::read_snapshot,
    open_private_file, open_read, secure_dir,
    vector::{dot_blob_f32, pack},
};
use anyhow::{Context, Result, bail, ensure};
use lumen_domain::{
    clipboard_policy::is_sensitive_expiring_text,
    clipboard_search::{
        ClipboardItemKind, ClipboardKindFilter, ClipboardMatchKind, ClipboardSearchHit,
        DEFAULT_EXCERPT_MAX_CHARS, build_match_excerpt, contains_cjk, fold_search_text,
        item_matches_effective_filters, matches_all_terms, parse_clipboard_query_at,
    },
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Maximum UTF-8 byte length of clipboard text passed to an embedding worker.
const MAX_CLIPBOARD_EMBED_BYTES: usize = 4096;
/// Maximum raw image bytes accepted for clipboard image embedding (16 MiB).
const MAX_CLIPBOARD_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// Minimum cosine similarity for Local OpenAI clipboard text semantic matches.
const TEXT_SEMANTIC_MIN_COSINE: f32 = 0.28;
/// Minimum cosine similarity for Local OpenAI already-indexed file document semantic matches.
const FILE_SEMANTIC_MIN_COSINE: f32 = 0.30;
/// Minimum cosine similarity for built-in EmbeddingGemma 2 text & file-text matches
/// (calibrated to EmbeddingGemma 2's anisotropic cone, matching `GEMMA_CORPUS_MIN_COSINE`).
const GEMMA_TEXT_MIN_COSINE: f32 = 0.78;
/// Standard-deviation multiplier for built-in Gemma clipboard text adaptive floor
/// (matching `semantic::GEMMA_Z_THRESHOLD`).
const GEMMA_TEXT_ADAPTIVE_Z: f64 = 2.2;
/// Standard-deviation multiplier for Local OpenAI clipboard text adaptive floor
/// (matching `semantic::LOCAL_OPENAI_Z_THRESHOLD`).
const LOCAL_OPENAI_TEXT_ADAPTIVE_Z: f64 = 1.5;
/// Minimum cosine similarity for built-in EmbeddingGemma 2 cross-modal image matches
/// (matching `image_search::MIN_COSINE`).
const GEMMA_IMAGE_MIN_COSINE: f32 = 0.65;
/// Standard-deviation multiplier for adaptive image floor when enough image candidates exist
/// (slightly stricter than 30k-photo global search to avoid borderline false positives on
/// small 20-50 image clipboards when zero true visual matches exist).
const GEMMA_IMAGE_ADAPTIVE_Z: f64 = 1.35;
/// Upper cap on the adaptive image floor so real visual matches around `0.70..0.75` still pass.
const GEMMA_IMAGE_ADAPTIVE_CAP: f32 = 0.72;
/// Minimum scored candidate count before applying the adaptive z-score floor.
const GEMMA_IMAGE_ADAPTIVE_MIN_CANDIDATES: usize = 16;

const CLIP_VECTOR_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS clip_vector (
        clip_id TEXT NOT NULL,
        digest TEXT NOT NULL,
        model_id TEXT NOT NULL,
        modality TEXT NOT NULL CHECK(modality IN ('text', 'image')),
        dims INTEGER NOT NULL CHECK(dims > 0),
        vector BLOB NOT NULL,
        updated_at INTEGER NOT NULL,
        PRIMARY KEY (clip_id, model_id, modality)
    );
    CREATE INDEX IF NOT EXISTS idx_clip_vector_model ON clip_vector(model_id, modality);
";

/// Input payload for background clipboard text embedding.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipboardTextInput {
    pub id: String,
    pub digest: String,
    pub text: String,
    #[serde(default)]
    pub sensitive: bool,
}

/// Input payload for background clipboard image embedding.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipboardImageInput {
    pub id: String,
    pub digest: String,
    #[serde(default)]
    pub png_bytes: Vec<u8>,
    #[serde(default)]
    pub image_path: Option<PathBuf>,
}

/// Active text embedding backend for background clipboard text indexing.
pub enum ClipboardEmbedBackend<'a> {
    Gemma(&'a GemmaModel),
    LocalOpenAi(&'a LocalOpenAiConfig),
}

/// Lightweight live clipboard reference passed into enriched search (zero raw text needed).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveClipRef {
    pub id: String,
    pub kind: ClipboardItemKind,
    #[serde(default)]
    pub pinned: bool,
    pub digest: String,
    #[serde(default)]
    pub file_paths: Vec<String>,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bundle_id: Option<String>,
}

/// Candidate `(id, digest)` entry for [`clipboard_vector_status`] backfill checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardVectorCandidate {
    pub id: String,
    pub digest: String,
}

/// Read-only vector coverage & missing-ID report for zero-redundant background backfill.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardVectorStatus {
    pub indexed_text_count: usize,
    pub indexed_image_count: usize,
    pub missing_text_ids: Vec<String>,
    pub missing_image_ids: Vec<String>,
}

/// Selects how [`clipboard_vector_status`] matches cached text embeddings in `clip_vector`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextModelMatcher<'a> {
    /// Match exact `clip_vector.model_id` (e.g. `crate::GEMMA_MODEL_ID` or full canonical ID).
    Exact(&'a str),
    /// Match local OpenAI embeddings by canonical model prefix (`openai-local:<sanitized>@`)
    /// with zero HTTP probes.
    LocalOpenAiModel(&'a str),
}

/// Request payload for [`search_clipboard_enriched`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipboardEnrichedRequest {
    pub query: String,
    #[serde(default)]
    pub ui_filter: ClipboardKindFilter,
    #[serde(default)]
    pub live_clips: Vec<LiveClipRef>,
    #[serde(default = "default_true")]
    pub allow_file_body: bool,
    #[serde(default = "default_true")]
    pub allow_text_semantic: bool,
    #[serde(default = "default_true")]
    pub allow_image_semantic: bool,
    #[serde(default = "default_enriched_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_ms: Option<u64>,
    #[serde(default)]
    pub tz_offset_secs: i32,
}

const fn default_true() -> bool {
    true
}

const fn default_enriched_limit() -> usize {
    50
}

fn unix_timestamp_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn l2_normalize(values: &[f32]) -> Option<Vec<f32>> {
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let norm_sq: f64 = values.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    let norm = norm_sq.sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        return None;
    }
    Some(
        values
            .iter()
            .map(|&v| (f64::from(v) / norm) as f32)
            .collect(),
    )
}

/// Returns `true` if a clipboard text item is eligible for vector indexing (strictly non-sensitive).
pub fn is_text_eligible_for_embedding(item: &ClipboardTextInput) -> bool {
    !item.sensitive
        && !item.id.trim().is_empty()
        && !item.digest.trim().is_empty()
        && !item.text.trim().is_empty()
        && !is_sensitive_expiring_text(&item.text)
}

fn open_vectors_write(vectors_db: &Path) -> Result<Connection> {
    let vectors_db = absolute(vectors_db)?;
    if let Some(parent) = vectors_db.parent().filter(|p| !p.as_os_str().is_empty()) {
        secure_dir(parent)?;
    }
    // Enforce owner-only 0o600 regular file (and non-symlink) before SQLite creates WAL files.
    let _guard_file =
        open_private_file(&vectors_db).context("open private clipboard vectors db")?;
    let conn = Connection::open_with_flags(&vectors_db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(3))?;
    // Set auto_vacuum=FULL before creating tables on a brand-new database.
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "FULL")?;
    }
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.execute_batch(CLIP_VECTOR_SCHEMA)?;
    Ok(conn)
}

fn open_vectors_read(vectors_db: &Path) -> Result<Option<Connection>> {
    let vectors_db = absolute(vectors_db)?;
    if !vectors_db.exists() {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(&vectors_db)?;
    if !meta.is_file() {
        bail!("clipboard vectors db is not a regular file");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if crate::platform::is_windows_reparse_point(meta.file_attributes()) {
            bail!("clipboard vectors db must not be a reparse point");
        }
    }
    let conn = Connection::open_with_flags(&vectors_db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_secs(3))?;
    if !has_table(&conn, "clip_vector")? {
        return Ok(None);
    }
    Ok(Some(conn))
}

/// Atomically delete cached vectors for the specified clipboard item IDs.
pub fn delete_clips(vectors_db: &Path, ids: &[String]) -> Result<usize> {
    if ids.is_empty() || !vectors_db.exists() {
        return Ok(0);
    }
    let mut conn = open_vectors_write(vectors_db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut deleted = 0usize;
    {
        let mut stmt = tx.prepare_cached("DELETE FROM clip_vector WHERE clip_id = ?1")?;
        for id in ids {
            deleted += stmt.execute(params![id])?;
        }
    }
    tx.commit()?;
    Ok(deleted)
}

/// Atomically prune all cached vectors whose `clip_id` is NOT in `live_ids`.
/// When `live_ids` is empty, removes all rows from `clip_vector`.
pub fn prune_except(vectors_db: &Path, live_ids: &[String]) -> Result<usize> {
    if !vectors_db.exists() {
        return Ok(0);
    }
    let mut conn = open_vectors_write(vectors_db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let deleted = if live_ids.is_empty() {
        tx.execute("DELETE FROM clip_vector", [])?
    } else {
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS _lumen_live_clip_ids(clip_id TEXT PRIMARY KEY);
             DELETE FROM _lumen_live_clip_ids;",
        )?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT OR IGNORE INTO _lumen_live_clip_ids(clip_id) VALUES (?1)",
            )?;
            for id in live_ids {
                ins.execute(params![id])?;
            }
        }
        let n = tx.execute(
            "DELETE FROM clip_vector WHERE clip_id NOT IN (SELECT clip_id FROM _lumen_live_clip_ids)",
            [],
        )?;
        tx.execute_batch("DROP TABLE IF EXISTS _lumen_live_clip_ids;")?;
        n
    };
    tx.commit()?;
    Ok(deleted)
}

/// Atomically erase all stored clipboard vectors.
pub fn clear_vectors(vectors_db: &Path) -> Result<usize> {
    if !vectors_db.exists() {
        return Ok(0);
    }
    let mut conn = open_vectors_write(vectors_db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let deleted = tx.execute("DELETE FROM clip_vector", [])?;
    tx.commit()?;
    Ok(deleted)
}

fn existing_digests(
    conn: &Connection,
    model_id: &str,
    modality: &str,
) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT clip_id, digest FROM clip_vector WHERE model_id = ?1 AND modality = ?2",
    )?;
    let mut rows = stmt.query(params![model_id, modality])?;
    let mut map = HashMap::new();
    while let Some(row) = rows.next()? {
        map.insert(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
    }
    Ok(map)
}

fn existing_text_digests(
    conn: &Connection,
    matcher: &TextModelMatcher<'_>,
) -> Result<HashMap<String, HashSet<String>>> {
    let mut map: HashMap<String, HashSet<String>> = HashMap::new();
    match matcher {
        TextModelMatcher::Exact(model_id) => {
            let mut stmt = conn.prepare_cached(
                "SELECT clip_id, digest FROM clip_vector WHERE model_id = ?1 AND modality = 'text'",
            )?;
            let mut rows = stmt.query(params![model_id])?;
            while let Some(row) = rows.next()? {
                map.entry(row.get::<_, String>(0)?)
                    .or_default()
                    .insert(row.get::<_, String>(1)?);
            }
        }
        TextModelMatcher::LocalOpenAiModel(model_name) => {
            let prefix = crate::local_openai::canonical_model_prefix(model_name);
            let mut stmt = conn.prepare_cached(
                "SELECT clip_id, digest
                 FROM clip_vector
                 WHERE modality = 'text' AND substr(model_id, 1, length(?1)) = ?1",
            )?;
            let mut rows = stmt.query(params![prefix])?;
            while let Some(row) = rows.next()? {
                map.entry(row.get::<_, String>(0)?)
                    .or_default()
                    .insert(row.get::<_, String>(1)?);
            }
        }
    }
    Ok(map)
}

fn dedup_vector_candidates(
    candidates: &[ClipboardVectorCandidate],
) -> Vec<&ClipboardVectorCandidate> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(candidates.len());
    let mut out = Vec::with_capacity(candidates.len());
    for cand in candidates {
        let id = cand.id.trim();
        let digest = cand.digest.trim();
        if id.is_empty() || digest.is_empty() || !seen.insert(id) {
            continue;
        }
        out.push(cand);
    }
    out
}

/// Inspect `clipboard-vectors.sqlite` strictly read-only (never creating a missing DB file) to
/// count already-indexed text/image candidates and list missing IDs in the caller's original
/// recency order (newest first).
pub fn clipboard_vector_status(
    vectors_db: &Path,
    text_candidates: &[ClipboardVectorCandidate],
    image_candidates: &[ClipboardVectorCandidate],
    text_model: Option<TextModelMatcher<'_>>,
    check_images: bool,
) -> Result<ClipboardVectorStatus> {
    let clean_text = dedup_vector_candidates(text_candidates);
    let clean_images = if check_images {
        dedup_vector_candidates(image_candidates)
    } else {
        Vec::new()
    };

    let Some(conn) = open_vectors_read(vectors_db)? else {
        return Ok(ClipboardVectorStatus {
            indexed_text_count: 0,
            indexed_image_count: 0,
            missing_text_ids: clean_text.into_iter().map(|c| c.id.clone()).collect(),
            missing_image_ids: clean_images.into_iter().map(|c| c.id.clone()).collect(),
        });
    };

    let mut status = ClipboardVectorStatus::default();

    if !clean_text.is_empty() {
        let matcher = text_model.unwrap_or(TextModelMatcher::Exact(crate::GEMMA_MODEL_ID));
        let stored = existing_text_digests(&conn, &matcher)?;
        for cand in clean_text {
            let hit = stored
                .get(&cand.id)
                .is_some_and(|digests| digests.contains(&cand.digest));
            if hit {
                status.indexed_text_count += 1;
            } else {
                status.missing_text_ids.push(cand.id.clone());
            }
        }
    }

    if check_images && !clean_images.is_empty() {
        let stored_images = existing_digests(&conn, crate::IMAGE_MODEL_ID, "image")?;
        for cand in clean_images {
            if stored_images.get(&cand.id).map(String::as_str) == Some(cand.digest.as_str()) {
                status.indexed_image_count += 1;
            } else {
                status.missing_image_ids.push(cand.id.clone());
            }
        }
    }

    Ok(status)
}

fn upsert_clip_vectors(
    conn: &mut Connection,
    model_id: &str,
    modality: &str,
    entries: &[(&str, &str, Vec<f32>)],
) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    let now = unix_timestamp_secs();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut written = 0usize;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(clip_id, model_id, modality) DO UPDATE SET
                 digest = excluded.digest,
                 dims = excluded.dims,
                 vector = excluded.vector,
                 updated_at = excluded.updated_at",
        )?;
        for (clip_id, digest, raw_vec) in entries {
            let Some(norm_vec) = l2_normalize(raw_vec) else {
                continue;
            };
            let dims = norm_vec.len() as i64;
            let blob = pack(&norm_vec);
            stmt.execute(params![
                clip_id, digest, model_id, modality, dims, blob, now
            ])?;
            written += 1;
        }
    }
    tx.commit()?;
    Ok(written)
}

fn index_clipboard_texts_with_encoder<F>(
    vectors_db: &Path,
    items: &[ClipboardTextInput],
    model_id: &str,
    expected_dims: usize,
    max_batch: usize,
    encode: F,
) -> Result<usize>
where
    F: FnOnce(&[&str]) -> Result<Vec<Option<Vec<f32>>>>,
{
    if items.is_empty() || max_batch == 0 {
        return Ok(0);
    }

    // Hard privacy guard BEFORE opening worker or touching model runtimes.
    let mut seen_ids = HashSet::new();
    let eligible: Vec<&ClipboardTextInput> = items
        .iter()
        .filter(|item| is_text_eligible_for_embedding(item) && seen_ids.insert(item.id.as_str()))
        .collect();
    if eligible.is_empty() {
        return Ok(0);
    }

    let mut conn = open_vectors_write(vectors_db)?;
    let existing = existing_digests(&conn, model_id, "text")?;
    let cap = max_batch.clamp(1, 128);
    let pending: Vec<&ClipboardTextInput> = eligible
        .into_iter()
        .filter(|item| existing.get(&item.id).map(String::as_str) != Some(item.digest.as_str()))
        .take(cap)
        .collect();
    if pending.is_empty() {
        return Ok(0);
    }

    let passages: Vec<&str> = pending
        .iter()
        .map(|item| truncate_utf8(item.text.trim(), MAX_CLIPBOARD_EMBED_BYTES))
        .collect();
    let vectors = encode(&passages)?;
    ensure!(
        vectors.len() == pending.len(),
        "clipboard text encoder returned {} vectors for {} inputs",
        vectors.len(),
        pending.len()
    );

    let mut to_store: Vec<(&str, &str, Vec<f32>)> = Vec::with_capacity(pending.len());
    for (item, maybe_vec) in pending.iter().zip(vectors) {
        if let Some(vec) = maybe_vec
            && vec.len() == expected_dims
        {
            to_store.push((item.id.as_str(), item.digest.as_str(), vec));
        }
    }

    upsert_clip_vectors(&mut conn, model_id, "text", &to_store)
}

/// Embed non-sensitive clipboard texts into `clipboard-vectors.sqlite`.
///
/// Privacy & resource guarantees:
/// - Skips any item with `sensitive == true`, empty trimmed text, or matching
///   [`is_sensitive_expiring_text`] (API keys, JWTs, PEM keys, contextual OTPs).
/// - Skips already-indexed `(clip_id, model_id, 'text')` rows with the same `digest`.
/// - Starts the embedding worker only when at least one eligible uncached item exists,
///   and drops the worker before returning (zero idle RAM).
pub fn index_clipboard_texts(
    vectors_db: &Path,
    items: &[ClipboardTextInput],
    backend: ClipboardEmbedBackend<'_>,
    max_batch: usize,
) -> Result<usize> {
    if items.is_empty() || max_batch == 0 {
        return Ok(0);
    }
    if !items.iter().any(is_text_eligible_for_embedding) {
        return Ok(0);
    }

    match backend {
        ClipboardEmbedBackend::Gemma(gemma) => index_clipboard_texts_with_encoder(
            vectors_db,
            items,
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            max_batch,
            |passages| {
                let mut worker = gemma.start()?;
                worker.encode_passages(passages)
            },
        ),
        ClipboardEmbedBackend::LocalOpenAi(config) => {
            let worker = LocalOpenAiWorker::new(config)?;
            let (model_id, dims) = worker.probe()?;
            index_clipboard_texts_with_encoder(
                vectors_db,
                items,
                &model_id,
                dims,
                max_batch,
                |passages| worker.encode_passages(passages),
            )
        }
    }
}

/// Safely read a local resident clipboard image file (never follows symlinks or materializes
/// cloud placeholders, capped to [`MAX_CLIPBOARD_IMAGE_BYTES`]).
fn read_local_clipboard_image(path: &Path) -> Option<Vec<u8>> {
    let path = absolute(path).ok()?;
    let path = path.as_path();
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt as MacMetadataExt;
            let meta = fs::symlink_metadata(path).ok()?;
            const SF_DATALESS: u32 = 0x4000_0000;
            if !meta.is_file() || (meta.st_flags() & SF_DATALESS) != 0 {
                return None;
            }
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW_ANY)
                .open(path)
                .ok()?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let meta = fs::symlink_metadata(path).ok()?;
            if !meta.is_file() {
                return None;
            }
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .ok()?
        }
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::MetadataExt;
        let meta = fs::symlink_metadata(path).ok()?;
        let attrs = meta.file_attributes();
        const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        const RECALL_ON_OPEN: u32 = 0x0004_0000;
        const OFFLINE: u32 = 0x0000_1000;
        if !meta.is_file()
            || crate::platform::is_windows_reparse_point(attrs)
            || (attrs & (RECALL_ON_DATA_ACCESS | RECALL_ON_OPEN | OFFLINE)) != 0
        {
            return None;
        }
        fs::File::open(path).ok()?
    };
    #[cfg(not(any(unix, windows)))]
    let file = {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        fs::File::open(path).ok()?
    };

    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_CLIPBOARD_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    Some(bytes)
}

fn index_clipboard_images_with_preprocess<P, F>(
    vectors_db: &Path,
    items: &[ClipboardImageInput],
    max_batch: usize,
    mut preprocess: P,
    encode: F,
) -> Result<usize>
where
    P: FnMut(&[u8]) -> Option<Vec<u8>>,
    F: FnOnce(&[&[u8]]) -> Result<Vec<Option<Vec<f32>>>>,
{
    if items.is_empty() || max_batch == 0 {
        return Ok(0);
    }

    let mut conn = open_vectors_write(vectors_db)?;
    let existing = existing_digests(&conn, crate::IMAGE_MODEL_ID, "image")?;
    let cap = max_batch.clamp(1, 8);

    let mut seen_ids = HashSet::new();
    let mut pending: Vec<(&str, &str, Vec<u8>)> = Vec::new();
    for item in items {
        if pending.len() >= cap {
            break;
        }
        if item.id.trim().is_empty()
            || item.digest.trim().is_empty()
            || !seen_ids.insert(item.id.as_str())
        {
            continue;
        }
        if existing.get(&item.id).map(String::as_str) == Some(item.digest.as_str()) {
            continue;
        }
        let raw_bytes = if !item.png_bytes.is_empty() {
            if item.png_bytes.len() as u64 > MAX_CLIPBOARD_IMAGE_BYTES {
                continue;
            }
            item.png_bytes.clone()
        } else if let Some(path) = item.image_path.as_deref() {
            match read_local_clipboard_image(path) {
                Some(bytes) => bytes,
                None => continue,
            }
        } else {
            continue;
        };
        let Some(prepared) = preprocess(&raw_bytes).filter(|b| !b.is_empty()) else {
            continue;
        };
        pending.push((item.id.as_str(), item.digest.as_str(), prepared));
    }
    if pending.is_empty() {
        return Ok(0);
    }

    let slices: Vec<&[u8]> = pending.iter().map(|(_, _, b)| b.as_slice()).collect();
    let vectors = encode(&slices)?;
    ensure!(
        vectors.len() == pending.len(),
        "clipboard image encoder returned {} vectors for {} inputs",
        vectors.len(),
        pending.len()
    );

    let mut to_store: Vec<(&str, &str, Vec<f32>)> = Vec::with_capacity(pending.len());
    for ((id, digest, _), maybe_vec) in pending.iter().zip(vectors) {
        if let Some(vec) = maybe_vec
            && vec.len() == crate::gemma::DIMENSIONS
        {
            to_store.push((*id, *digest, vec));
        }
    }

    upsert_clip_vectors(&mut conn, crate::IMAGE_MODEL_ID, "image", &to_store)
}

#[cfg(test)]
fn index_clipboard_images_with_encoder<F>(
    vectors_db: &Path,
    items: &[ClipboardImageInput],
    max_batch: usize,
    encode: F,
) -> Result<usize>
where
    F: FnOnce(&[&[u8]]) -> Result<Vec<Option<Vec<f32>>>>,
{
    index_clipboard_images_with_preprocess(
        vectors_db,
        items,
        max_batch,
        |raw| Some(raw.to_vec()),
        encode,
    )
}

/// Embed clipboard PNG/JPEG images into `clipboard-vectors.sqlite` using the Gemma multimodal
/// projector, downscaling each image to the canonical 512px `imageio512-v1` thumbnail (always
/// well under `IMAGE_MAX_BYTES = 2 MiB`) before encoding, capping each call to `max_batch.clamp(1, 8)`,
/// and dropping the projector worker immediately on return so the ~865 MB projector is never held idle.
pub fn index_clipboard_images(
    vectors_db: &Path,
    items: &[ClipboardImageInput],
    gemma: &GemmaModel,
    projector: &Path,
    max_batch: usize,
) -> Result<usize> {
    if items.is_empty() || max_batch == 0 || !projector.exists() {
        return Ok(0);
    }
    index_clipboard_images_with_preprocess(
        vectors_db,
        items,
        max_batch,
        crate::image_decode::thumbnail,
        |slices| {
            let worker = gemma.start_images(projector)?;
            let out = worker.encode_images(slices, None);
            drop(worker);
            out
        },
    )
}

#[cfg(any(windows, test))]
fn push_unique_variant(variants: &mut Vec<String>, candidate: String) {
    if !candidate.is_empty() && !variants.iter().any(|v| v == &candidate) {
        variants.push(candidate);
    }
}

#[cfg(any(windows, test))]
fn push_windows_drive_variants(variants: &mut Vec<String>, drive_path: &str) {
    let bytes = drive_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &drive_path[1..];
        let upper = format!("{}{rest}", (bytes[0] as char).to_ascii_uppercase());
        let lower = format!("{}{rest}", (bytes[0] as char).to_ascii_lowercase());
        for plain in [upper, lower] {
            let verbatim = format!(r"\\?\{plain}");
            let fwd = plain.replace('\\', "/");
            push_unique_variant(variants, plain);
            push_unique_variant(variants, verbatim);
            push_unique_variant(variants, fwd);
        }
    } else {
        push_unique_variant(variants, drive_path.to_owned());
        push_unique_variant(variants, format!(r"\\?\{drive_path}"));
        push_unique_variant(variants, drive_path.replace('\\', "/"));
    }
}

#[cfg(any(windows, test))]
fn expand_windows_path_variants(clean: &str, variants: &mut Vec<String>) {
    let back = clean.replace('/', "\\");
    push_unique_variant(variants, back.clone());
    push_unique_variant(variants, clean.replace('\\', "/"));

    if back.len() > 8 && back.as_bytes()[..8].eq_ignore_ascii_case(br"\\?\UNC\") {
        let rest = &back[8..];
        push_unique_variant(variants, format!(r"\\{rest}"));
        push_unique_variant(variants, format!(r"\\?\UNC\{rest}"));
        push_unique_variant(variants, format!("//{}", rest.replace('\\', "/")));
    } else if let Some(stripped) = back.strip_prefix(r"\\?\") {
        push_windows_drive_variants(variants, stripped);
    } else if let Some(rest) = back.strip_prefix(r"\\")
        && !rest.starts_with(r".\")
        && !rest.starts_with(r"?\")
    {
        push_unique_variant(variants, format!(r"\\?\UNC\{rest}"));
        push_unique_variant(variants, format!("//{}", rest.replace('\\', "/")));
    } else {
        let b = back.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            push_windows_drive_variants(variants, &back);
        }
    }
}

/// Expand pure string path variants (zero filesystem calls) so clipboard paths match
/// `index.sqlite` `item.path` rows across `/var` vs `/private/var` (macOS), slash forms,
/// Windows verbatim prefixes (`\\?\`, `\\?\UNC\`), and drive-letter case.
fn pure_path_lookup_variants(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut variants = Vec::with_capacity(6);
    let clean = if trimmed.len() > 1 {
        trimmed.trim_end_matches(['/', '\\'])
    } else {
        trimmed
    };
    if !clean.is_empty() {
        variants.push(clean.to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        for prefix in ["/var/", "/tmp/", "/etc/"] {
            if let Some(rest) = clean.strip_prefix(prefix) {
                variants.push(format!("/private{prefix}{rest}"));
            } else if let Some(rest) = clean.strip_prefix(&format!("/private{prefix}")) {
                variants.push(format!("{prefix}{rest}"));
            }
        }
    }
    #[cfg(windows)]
    {
        expand_windows_path_variants(clean, &mut variants);
    }
    variants
}

fn record_enriched_hit(
    best_by_id: &mut HashMap<String, ClipboardSearchHit>,
    clip_id: &str,
    match_kind: ClipboardMatchKind,
    score: f64,
    excerpt: Option<String>,
) {
    let priority = |k: ClipboardMatchKind| match k {
        ClipboardMatchKind::FileBody => 2u8,
        ClipboardMatchKind::SemanticText | ClipboardMatchKind::SemanticImage => 1u8,
        _ => 0u8,
    };
    match best_by_id.get_mut(clip_id) {
        Some(existing) => {
            let better = priority(match_kind)
                .cmp(&priority(existing.match_kind))
                .then_with(|| score.total_cmp(&existing.score))
                .is_gt();
            if better {
                existing.match_kind = match_kind;
                existing.score = score;
                existing.excerpt = excerpt;
            }
        }
        None => {
            best_by_id.insert(
                clip_id.to_owned(),
                ClipboardSearchHit {
                    id: clip_id.to_owned(),
                    match_kind,
                    score,
                    excerpt,
                },
            );
        }
    }
}

#[cfg(test)]
struct VectorScoreQuery<'a> {
    modality: &'a str,
    model_id: &'a str,
    query_vec: &'a [f32],
    min_cosine: f32,
    match_kind: ClipboardMatchKind,
}

fn collect_clip_vector_scores(
    vconn: &Connection,
    modality: &str,
    model_id: &str,
    query_vec: &[f32],
    eligible_by_id: &HashMap<&str, &LiveClipRef>,
) -> Result<Vec<(String, f32)>> {
    let dims = query_vec.len() as i64;
    let mut stmt = vconn.prepare_cached(
        "SELECT clip_id, digest, vector
         FROM clip_vector
         WHERE modality = ?1 AND model_id = ?2 AND dims = ?3",
    )?;
    let mut rows = stmt.query(params![modality, model_id, dims])?;
    let mut scored = Vec::new();
    while let Some(row) = rows.next()? {
        let clip_id: String = row.get(0)?;
        let Some(live) = eligible_by_id.get(clip_id.as_str()) else {
            continue;
        };
        let digest: String = row.get(1)?;
        if live.digest != digest {
            continue;
        }
        if let rusqlite::types::ValueRef::Blob(blob) = row.get_ref(2)?
            && let Some(cos) = dot_blob_f32(blob, query_vec)
            && cos.is_finite()
        {
            scored.push((clip_id, cos));
        }
    }
    Ok(scored)
}

#[cfg(test)]
fn score_clip_vectors(
    vconn: &Connection,
    spec: &VectorScoreQuery<'_>,
    eligible_by_id: &HashMap<&str, &LiveClipRef>,
    best_by_id: &mut HashMap<String, ClipboardSearchHit>,
) -> Result<()> {
    for (clip_id, cos) in collect_clip_vector_scores(
        vconn,
        spec.modality,
        spec.model_id,
        spec.query_vec,
        eligible_by_id,
    )? {
        if cos >= spec.min_cosine {
            record_enriched_hit(best_by_id, &clip_id, spec.match_kind, f64::from(cos), None);
        }
    }
    Ok(())
}

fn score_file_semantic_vectors_in_snapshot(
    snapshot: &Connection,
    paths: &[String],
    model_id: &str,
    query_vec: &[f32],
    min_cosine: f32,
) -> Result<HashMap<String, f32>> {
    let mut best_by_path: HashMap<String, f32> = HashMap::new();
    if paths.is_empty()
        || query_vec.is_empty()
        || !has_table(snapshot, "semantic_vector")?
        || !has_table(snapshot, "semantic_chunk")?
    {
        return Ok(best_by_path);
    }
    let paths_json = serde_json::to_string(paths)?;
    let mut stmt = snapshot.prepare_cached(
        "SELECT i.path, v.vector
         FROM item i
         JOIN semantic_chunk c ON c.document_id = i.id
         JOIN semantic_vector v ON v.chunk_id = c.id
         WHERE i.path IN (SELECT value FROM json_each(?1))
           AND i.kind = 'file'
           AND i.availability IN ('local', 'provider_metadata_only')
           AND v.model = ?2
           AND typeof(v.vector) = 'blob'",
    )?;
    let mut rows = stmt.query(params![paths_json, model_id])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        if let rusqlite::types::ValueRef::Blob(blob) = row.get_ref(1)?
            && let Some(cos) = dot_blob_f32(blob, query_vec)
            && cos.is_finite()
            && cos >= min_cosine
        {
            best_by_path
                .entry(path)
                .and_modify(|best| {
                    if cos > *best {
                        *best = cos;
                    }
                })
                .or_insert(cos);
        }
    }
    Ok(best_by_path)
}

/// Run zero-disk-I/O enriched clipboard search:
/// 1. File-body lexical matching against already-indexed `document.body` rows in `index.sqlite`
///    (strictly `availability IN ('local', 'provider_metadata_only')`).
/// 2. Text semantic scoring against `clipboard-vectors.sqlite` (`modality = 'text'`) and
///    already-indexed `semantic_vector` rows in `index.sqlite` for copied files.
/// 3. Image semantic scoring against `clipboard-vectors.sqlite` (`modality = 'image'`) and
///    already-indexed `image_embedding` rows in `index.sqlite` for copied files.
pub fn search_clipboard_enriched(
    index_db: Option<&Path>,
    vectors_db: &Path,
    session: Option<&GemmaSearchSession>,
    request: &ClipboardEnrichedRequest,
) -> Result<Vec<ClipboardSearchHit>> {
    let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
    let effective = parse_clipboard_query_at(
        &request.query,
        request.ui_filter,
        Some(now_ms),
        request.tz_offset_secs,
    );
    if effective.terms.is_empty() || request.limit == 0 || request.live_clips.is_empty() {
        return Ok(Vec::new());
    }

    let mut eligible_by_id: HashMap<&str, &LiveClipRef> = HashMap::new();
    let mut file_path_to_clips: HashMap<String, Vec<&str>> = HashMap::new();
    for clip in &request.live_clips {
        if clip.sensitive
            || !item_matches_effective_filters(
                clip.kind,
                clip.pinned,
                clip.captured_at_ms,
                clip.byte_size,
                clip.source_app.as_deref(),
                clip.source_bundle_id.as_deref(),
                &effective,
            )
        {
            continue;
        }
        eligible_by_id.insert(clip.id.as_str(), clip);
        if clip.kind == ClipboardItemKind::File {
            for raw_path in &clip.file_paths {
                for variant in pure_path_lookup_variants(raw_path) {
                    file_path_to_clips
                        .entry(variant)
                        .or_default()
                        .push(clip.id.as_str());
                }
            }
        }
    }
    if eligible_by_id.is_empty() {
        return Ok(Vec::new());
    }

    let query_paths: Vec<String> = file_path_to_clips.keys().cloned().collect();
    let index_conn = if !query_paths.is_empty()
        && (request.allow_file_body || request.allow_text_semantic || request.allow_image_semantic)
    {
        index_db.and_then(|path| open_read(path).ok())
    } else {
        None
    };

    let mut best_by_id: HashMap<String, ClipboardSearchHit> = HashMap::new();

    // Step 1: Indexed file-body lookup (0 filesystem reads -> 0 cloud hydration).
    if request.allow_file_body
        && let Some(ref iconn) = index_conn
        && !query_paths.is_empty()
    {
        let phrase = effective.terms.join(" ");
        read_snapshot(iconn, |snapshot| {
            if !has_table(snapshot, "document")? {
                return Ok(());
            }
            let paths_json = serde_json::to_string(&query_paths)?;
            let mut stmt = snapshot.prepare_cached(
                "SELECT i.path, d.body
                 FROM item i
                 JOIN document d ON d.id = i.id
                 WHERE i.path IN (SELECT value FROM json_each(?1))
                   AND i.kind = 'file'
                   AND i.availability IN ('local', 'provider_metadata_only')",
            )?;
            let mut rows = stmt.query(params![paths_json])?;
            while let Some(row) = rows.next()? {
                let path: String = row.get(0)?;
                let body: String = row.get(1)?;
                if !matches_all_terms(&body, &effective.terms) {
                    continue;
                }
                let score = if fold_search_text(&body).contains(&phrase) {
                    0.92
                } else {
                    0.82
                };
                let excerpt =
                    build_match_excerpt(&body, &effective.terms, DEFAULT_EXCERPT_MAX_CHARS);
                if let Some(clip_ids) = file_path_to_clips.get(&path) {
                    for &clip_id in clip_ids {
                        record_enriched_hit(
                            &mut best_by_id,
                            clip_id,
                            ClipboardMatchKind::FileBody,
                            score,
                            excerpt.clone(),
                        );
                    }
                }
            }
            Ok(())
        })?;
    }

    // Step 2: Text + Image semantic scoring reusing active GemmaSearchSession.
    // Decouple text and image semantic gates so single-CJK image queries (e.g. `"img 人"`)
    // always invoke `image_query("人")` (`"人的照片"`) even when text semantic is disabled.
    let run_text_semantic =
        request.allow_text_semantic && crate::query_allows_semantic(&effective.text);
    let run_image_semantic = request.allow_image_semantic
        && (crate::query_allows_semantic(&effective.text) || contains_cjk(&effective.text));
    if let Some(session) = session
        && (run_text_semantic || run_image_semantic)
    {
        let vectors_conn = open_vectors_read(vectors_db)?;
        let mut reusable_gemma_vec: Option<Vec<f32>> = None;

        if run_text_semantic
            && let Some(encoded) = session.encode_clipboard_text_query(&effective.text)?
            && let Some(norm_query) = l2_normalize(&encoded.vector)
        {
            let (clip_text_min_cosine, file_text_min_cosine, text_z) = if encoded.is_builtin_gemma {
                (
                    GEMMA_TEXT_MIN_COSINE,
                    GEMMA_TEXT_MIN_COSINE,
                    GEMMA_TEXT_ADAPTIVE_Z,
                )
            } else {
                (
                    TEXT_SEMANTIC_MIN_COSINE,
                    FILE_SEMANTIC_MIN_COSINE,
                    LOCAL_OPENAI_TEXT_ADAPTIVE_Z,
                )
            };

            // Under explicit `Image` filter (`cb img ...` / `kind:image ...`) when visual image
            // embeddings are active, exclude Image clips' OCR text-semantic vectors so loose
            // text topic associations (e.g. an article/survey screenshot) do not pollute visual
            // image search. Exact/multi-token literal OCR search still runs on the lexical path,
            // and text-only backends without `mmproj` (`!run_image_semantic`) still use OCR vectors.
            let skip_image_ocr_text_semantic =
                effective.filter == ClipboardKindFilter::Image && run_image_semantic;
            let text_eligible_owned: HashMap<&str, &LiveClipRef>;
            let text_eligible: &HashMap<&str, &LiveClipRef> = if skip_image_ocr_text_semantic {
                text_eligible_owned = eligible_by_id
                    .iter()
                    .filter(|(_, clip)| clip.kind != ClipboardItemKind::Image)
                    .map(|(&id, &clip)| (id, clip))
                    .collect();
                &text_eligible_owned
            } else {
                &eligible_by_id
            };

            if let Some(ref vconn) = vectors_conn
                && !text_eligible.is_empty()
            {
                let clip_text_scores = collect_clip_vector_scores(
                    vconn,
                    "text",
                    &encoded.model_id,
                    &norm_query,
                    text_eligible,
                )?;
                let text_floor = if clip_text_scores.len() >= GEMMA_IMAGE_ADAPTIVE_MIN_CANDIDATES {
                    let raw: Vec<f32> = clip_text_scores.iter().map(|(_, c)| *c).collect();
                    crate::vector::adaptive_floor(&raw, clip_text_min_cosine, text_z) as f32
                } else {
                    clip_text_min_cosine
                };
                for (clip_id, cos) in clip_text_scores {
                    if cos >= text_floor {
                        record_enriched_hit(
                            &mut best_by_id,
                            &clip_id,
                            ClipboardMatchKind::SemanticText,
                            f64::from(cos),
                            None,
                        );
                    }
                }
            }

            if let Some(ref iconn) = index_conn
                && !query_paths.is_empty()
            {
                let file_scores = read_snapshot(iconn, |snapshot| {
                    score_file_semantic_vectors_in_snapshot(
                        snapshot,
                        &query_paths,
                        &encoded.model_id,
                        &norm_query,
                        file_text_min_cosine,
                    )
                })?;
                for (path, cos) in file_scores {
                    if let Some(clip_ids) = file_path_to_clips.get(&path) {
                        for &clip_id in clip_ids {
                            record_enriched_hit(
                                &mut best_by_id,
                                clip_id,
                                ClipboardMatchKind::SemanticText,
                                f64::from(cos),
                                None,
                            );
                        }
                    }
                }
            }

            if encoded.is_builtin_gemma && norm_query.len() == crate::gemma::DIMENSIONS {
                reusable_gemma_vec = Some(norm_query);
            }
        }

        if run_image_semantic {
            let trimmed_query = effective.text.trim();
            let img_prompt = crate::image_search::image_query(trimmed_query);
            let norm_img_query = if img_prompt.as_ref() == trimmed_query
                && let Some(reused) = reusable_gemma_vec.take()
            {
                Some(reused)
            } else {
                session
                    .encode_clipboard_image_query(trimmed_query)?
                    .and_then(|v| l2_normalize(&v))
            };

            if let Some(ref img_query) = norm_img_query {
                let clip_image_scores = if let Some(ref vconn) = vectors_conn {
                    collect_clip_vector_scores(
                        vconn,
                        "image",
                        crate::IMAGE_MODEL_ID,
                        img_query,
                        &eligible_by_id,
                    )?
                } else {
                    Vec::new()
                };

                let file_image_scores = if let Some(ref iconn) = index_conn
                    && !query_paths.is_empty()
                {
                    read_snapshot(iconn, |snapshot| {
                        crate::image_search::score_image_paths_in_snapshot(
                            snapshot,
                            &query_paths,
                            img_query,
                            GEMMA_IMAGE_MIN_COSINE,
                        )
                    })?
                } else {
                    HashMap::new()
                };

                let mut all_scores: Vec<f32> =
                    clip_image_scores.iter().map(|(_, cos)| *cos).collect();
                all_scores.extend(file_image_scores.values().copied());
                let image_floor = if all_scores.len() >= GEMMA_IMAGE_ADAPTIVE_MIN_CANDIDATES {
                    (crate::vector::adaptive_floor(
                        &all_scores,
                        GEMMA_IMAGE_MIN_COSINE,
                        GEMMA_IMAGE_ADAPTIVE_Z,
                    ) as f32)
                        .min(GEMMA_IMAGE_ADAPTIVE_CAP)
                } else {
                    GEMMA_IMAGE_MIN_COSINE
                };

                for (clip_id, cos) in clip_image_scores {
                    if cos >= image_floor {
                        record_enriched_hit(
                            &mut best_by_id,
                            &clip_id,
                            ClipboardMatchKind::SemanticImage,
                            f64::from(cos),
                            None,
                        );
                    }
                }

                for (path, cos) in file_image_scores {
                    if cos >= image_floor
                        && let Some(clip_ids) = file_path_to_clips.get(&path)
                    {
                        for &clip_id in clip_ids {
                            record_enriched_hit(
                                &mut best_by_id,
                                clip_id,
                                ClipboardMatchKind::SemanticImage,
                                f64::from(cos),
                                None,
                            );
                        }
                    }
                }
            }
        }
    }

    let priority = |k: ClipboardMatchKind| match k {
        ClipboardMatchKind::FileBody => 2u8,
        ClipboardMatchKind::SemanticText | ClipboardMatchKind::SemanticImage => 1u8,
        _ => 0u8,
    };
    let mut hits: Vec<ClipboardSearchHit> = best_by_id.into_values().collect();
    hits.sort_by(|a, b| {
        priority(b.match_kind)
            .cmp(&priority(a.match_kind))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.id.cmp(&b.id))
    });
    hits.truncate(request.limit.clamp(1, 200));
    Ok(hits)
}

/// Decode standard base64 (optionally prefixed with `data:<mime>;base64,`) into raw bytes.
#[cfg(any(feature = "ffi", test))]
pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let trimmed = input.trim();
    let payload = trimmed
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map_or(trimmed, |(_, b64)| b64);

    let mut vals: Vec<u8> = Vec::with_capacity(payload.len());
    let mut pad_count = 0usize;
    for b in payload.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad_count += 1;
            continue;
        }
        ensure!(pad_count == 0, "invalid base64 padding");
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => bail!("invalid base64 byte"),
        };
        vals.push(v);
    }
    ensure!(pad_count <= 2, "invalid base64 padding");
    let total_chars = vals.len() + pad_count;
    ensure!(total_chars.is_multiple_of(4), "invalid base64 length");
    ensure!(vals.len() % 4 != 1, "invalid base64 quantum");

    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i + 4 <= vals.len() {
        let n = (u32::from(vals[i]) << 18)
            | (u32::from(vals[i + 1]) << 12)
            | (u32::from(vals[i + 2]) << 6)
            | u32::from(vals[i + 3]);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
        i += 4;
    }
    match vals.len() - i {
        2 => {
            let n = (u32::from(vals[i]) << 18) | (u32::from(vals[i + 1]) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        3 => {
            let n = (u32::from(vals[i]) << 18)
                | (u32::from(vals[i + 1]) << 12)
                | (u32::from(vals[i + 2]) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => {}
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let base =
                fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
            let dir = base.join(format!("lumen-cb-index-{label}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn unit_vec(dims: usize, axis: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; dims];
        v[axis] = 1.0;
        v
    }

    #[test]
    fn schema_enforces_private_permissions_and_secure_delete() {
        let tmp = TempDir::new("schema");
        let db = tmp.0.join("clipboard-vectors.sqlite");
        let conn = open_vectors_write(&db).unwrap();

        let secure_delete: i64 = conn
            .pragma_query_value(None, "secure_delete", |r| r.get(0))
            .unwrap();
        assert_eq!(secure_delete, 1);

        let auto_vacuum: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(auto_vacuum, 1); // FULL

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::symlink_metadata(&db).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn sensitive_texts_are_strictly_skipped_and_never_stored() {
        let tmp = TempDir::new("privacy");
        let db = tmp.0.join("clipboard-vectors.sqlite");
        let api_key = format!("OPENAI_KEY={}{}", "sk-", "1234567890abcdefghij1234");
        let items = vec![
            ClipboardTextInput {
                id: "secret_key".into(),
                digest: "d1".into(),
                text: api_key,
                sensitive: false,
            },
            ClipboardTextInput {
                id: "otp_msg".into(),
                digest: "d2".into(),
                text: "【银行】您的验证码 482910，请勿泄露".into(),
                sensitive: false,
            },
            ClipboardTextInput {
                id: "explicit_sensitive".into(),
                digest: "d3".into(),
                text: "ordinary looking password note".into(),
                sensitive: true,
            },
            ClipboardTextInput {
                id: "empty_ws".into(),
                digest: "d4".into(),
                text: "   \n\t  ".into(),
                sensitive: false,
            },
            ClipboardTextInput {
                id: "safe_note".into(),
                digest: "d5".into(),
                text: "Quarterly product roadmap review notes".into(),
                sensitive: false,
            },
        ];

        let mut encoded_inputs: Vec<String> = Vec::new();
        let written = index_clipboard_texts_with_encoder(
            &db,
            &items,
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |passages| {
                encoded_inputs = passages.iter().map(|s| (*s).to_owned()).collect();
                Ok(passages
                    .iter()
                    .map(|_| Some(unit_vec(crate::gemma::DIMENSIONS, 0)))
                    .collect())
            },
        )
        .unwrap();

        assert_eq!(written, 1);
        assert_eq!(
            encoded_inputs,
            vec!["Quarterly product roadmap review notes"]
        );

        let conn = open_vectors_read(&db).unwrap().unwrap();
        let stored_ids: Vec<String> = conn
            .prepare("SELECT clip_id FROM clip_vector")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(stored_ids, vec!["safe_note"]);

        // Re-running with identical digest skips encoding completely.
        let mut called = false;
        let written_again = index_clipboard_texts_with_encoder(
            &db,
            &items,
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| {
                called = true;
                Ok(Vec::new())
            },
        )
        .unwrap();
        assert_eq!(written_again, 0);
        assert!(!called);
    }

    #[test]
    fn lifecycle_delete_prune_and_clear_erase_vectors_atomically() {
        let tmp = TempDir::new("lifecycle");
        let db = tmp.0.join("clipboard-vectors.sqlite");
        let items = vec![
            ClipboardTextInput {
                id: "c1".into(),
                digest: "d1".into(),
                text: "alpha note".into(),
                sensitive: false,
            },
            ClipboardTextInput {
                id: "c2".into(),
                digest: "d2".into(),
                text: "beta note".into(),
                sensitive: false,
            },
            ClipboardTextInput {
                id: "c3".into(),
                digest: "d3".into(),
                text: "gamma note".into(),
                sensitive: false,
            },
        ];
        let written = index_clipboard_texts_with_encoder(
            &db,
            &items,
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |passages| {
                Ok(passages
                    .iter()
                    .enumerate()
                    .map(|(i, _)| Some(unit_vec(crate::gemma::DIMENSIONS, i)))
                    .collect())
            },
        )
        .unwrap();
        assert_eq!(written, 3);

        assert_eq!(delete_clips(&db, &["c1".into()]).unwrap(), 1);
        assert_eq!(prune_except(&db, &["c3".into()]).unwrap(), 1);
        let conn = open_vectors_read(&db).unwrap().unwrap();
        let remaining: Vec<String> = conn
            .prepare("SELECT clip_id FROM clip_vector")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(remaining, vec!["c3"]);
        drop(conn);

        // Empty live_ids prunes everything.
        assert_eq!(prune_except(&db, &[]).unwrap(), 1);
        assert_eq!(clear_vectors(&db).unwrap(), 0);

        // Re-populate and test clear_vectors.
        index_clipboard_texts_with_encoder(
            &db,
            &items[..2],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |passages| {
                Ok(passages
                    .iter()
                    .map(|_| Some(unit_vec(crate::gemma::DIMENSIONS, 0)))
                    .collect())
            },
        )
        .unwrap();
        assert_eq!(clear_vectors(&db).unwrap(), 2);
    }

    #[test]
    fn enriched_file_body_matches_local_and_skips_cloud_only_without_disk_reads() {
        let tmp = TempDir::new("file-body");
        let docs_dir = tmp.0.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();
        let local_file = docs_dir.join("budget.txt");
        let cloud_file = docs_dir.join("cloud_budget.txt");
        fs::write(&local_file, "Quarterly budget approval memo for Q4 2026.").unwrap();
        fs::write(&cloud_file, "Cloud budget approval memo.").unwrap();

        let index_db = tmp.0.join("index.sqlite");
        let scope = crate::Scope {
            roots: vec![docs_dir.clone()],
            documents: true,
            content_roots: Some(vec![docs_dir.clone()]),
            ..crate::Scope::default()
        };
        crate::scan(&index_db, &scope).unwrap();
        crate::index_content(&index_db, 100).unwrap();

        let cloud_path = fs::canonicalize(&cloud_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let local_path = fs::canonicalize(&local_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();

        // Remove both files from disk AND mark cloud_file as `placeholder` in SQLite.
        // Because enriched search must NEVER read disk, local_file STILL matches from index.sqlite,
        // while cloud_file (`placeholder`) MUST be strictly skipped.
        fs::remove_file(&local_file).unwrap();
        fs::remove_file(&cloud_file).unwrap();
        {
            let conn = Connection::open(&index_db).unwrap();
            conn.execute(
                "UPDATE item SET availability = 'placeholder' WHERE path = ?1",
                params![cloud_path],
            )
            .unwrap();
        }

        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");
        let req = ClipboardEnrichedRequest {
            query: "budget approval".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: vec![
                LiveClipRef {
                    id: "clip_local".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "dl".into(),
                    file_paths: vec![local_path],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "clip_cloud".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "dc".into(),
                    file_paths: vec![cloud_path],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "clip_unindexed".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "du".into(),
                    file_paths: vec!["/nonexistent/unindexed.txt".into()],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
            ],
            allow_file_body: true,
            allow_text_semantic: false,
            allow_image_semantic: false,
            limit: 10,
            now_ms: None,
            tz_offset_secs: 0,
        };

        let hits = search_clipboard_enriched(Some(&index_db), &vectors_db, None, &req).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "clip_local");
        assert_eq!(hits[0].match_kind, ClipboardMatchKind::FileBody);
        assert!(
            hits[0]
                .excerpt
                .as_deref()
                .unwrap()
                .contains("budget approval")
        );
    }

    #[test]
    fn enriched_semantic_scores_f16_text_and_image_vectors_with_model_dims_isolation() {
        let tmp = TempDir::new("semantic-score");
        let docs_dir = tmp.0.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();
        let img_file = docs_dir.join("cat.png");
        let doc_file = docs_dir.join("design.txt");
        let cloud_doc = docs_dir.join("cloud_design.txt");
        fs::write(&img_file, b"not-read-during-query").unwrap();
        fs::write(&doc_file, "architecture design notes").unwrap();
        fs::write(&cloud_doc, "cloud architecture design notes").unwrap();

        let index_db = tmp.0.join("index.sqlite");
        crate::scan(
            &index_db,
            &crate::Scope {
                roots: vec![docs_dir.clone()],
                documents: true,
                content_roots: Some(vec![docs_dir.clone()]),
                ..crate::Scope::default()
            },
        )
        .unwrap();
        crate::index_content(&index_db, 50).unwrap();
        let img_path = fs::canonicalize(&img_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let doc_path = fs::canonicalize(&doc_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let cloud_doc_path = fs::canonicalize(&cloud_doc)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        {
            let conn = Connection::open(&index_db).unwrap();
            let packed = pack(&unit_vec(crate::gemma::DIMENSIONS, 0));
            conn.execute(
                "INSERT INTO image_embedding SELECT id, ?1, 'stamp', ?2 FROM item WHERE path = ?3",
                params![crate::IMAGE_MODEL_ID, packed, img_path],
            )
            .unwrap();
            for p in [&doc_path, &cloud_doc_path] {
                let doc_id: i64 = conn
                    .query_row("SELECT id FROM item WHERE path = ?1", params![p], |r| {
                        r.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO semantic_chunk(document_id, start_byte, end_byte) VALUES(?1, 0, 20)",
                    params![doc_id],
                )
                .unwrap();
                let chunk_id = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO semantic_vector(model, chunk_id, vector) VALUES(?1, ?2, ?3)",
                    params![crate::GEMMA_MODEL_ID, chunk_id, packed],
                )
                .unwrap();
            }
            conn.execute(
                "UPDATE item SET availability = 'placeholder' WHERE path = ?1",
                params![cloud_doc_path],
            )
            .unwrap();
        }

        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");
        // Store Gemma 768d text vectors: c_hit matches axis 0, c_miss is orthogonal (axis 1).
        index_clipboard_texts_with_encoder(
            &vectors_db,
            &[
                ClipboardTextInput {
                    id: "c_gemma_hit".into(),
                    digest: "dg1".into(),
                    text: "design architecture document".into(),
                    sensitive: false,
                },
                ClipboardTextInput {
                    id: "c_gemma_miss".into(),
                    digest: "dg2".into(),
                    text: "completely orthogonal topic".into(),
                    sensitive: false,
                },
            ],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| {
                Ok(vec![
                    Some(unit_vec(crate::gemma::DIMENSIONS, 0)),
                    Some(unit_vec(crate::gemma::DIMENSIONS, 1)),
                ])
            },
        )
        .unwrap();

        // Store an OpenAI 384d text vector on axis 0 under a different model_id & dims.
        index_clipboard_texts_with_encoder(
            &vectors_db,
            &[ClipboardTextInput {
                id: "c_openai_384".into(),
                digest: "do1".into(),
                text: "openai 384d vector".into(),
                sensitive: false,
            }],
            "openai/text-embedding-3-small/384",
            384,
            16,
            |_| Ok(vec![Some(unit_vec(384, 0))]),
        )
        .unwrap();

        // Store a clipboard image vector matching axis 0.
        index_clipboard_images_with_encoder(
            &vectors_db,
            &[ClipboardImageInput {
                id: "c_clip_img".into(),
                digest: "di1".into(),
                png_bytes: vec![0x89, b'P', b'N', b'G'],
                image_path: None,
            }],
            8,
            |_| Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))]),
        )
        .unwrap();

        // Query using a Gemma 768d fixture session on axis 0.
        let session = GemmaSearchSession::open_image_fixture_for_test(&index_db, || {
            unit_vec(crate::gemma::DIMENSIONS, 0)
        })
        .unwrap();

        let req = ClipboardEnrichedRequest {
            query: "architecture design".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: vec![
                LiveClipRef {
                    id: "c_gemma_hit".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "dg1".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_gemma_miss".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "dg2".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_openai_384".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "do1".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_clip_img".into(),
                    kind: ClipboardItemKind::Image,
                    pinned: false,
                    digest: "di1".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_file_img".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "dfi1".into(),
                    file_paths: vec![img_path],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_file_doc".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "dfd1".into(),
                    file_paths: vec![doc_path],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "c_file_cloud".into(),
                    kind: ClipboardItemKind::File,
                    pinned: false,
                    digest: "dfc1".into(),
                    file_paths: vec![cloud_doc_path],
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
            ],
            allow_file_body: false,
            allow_text_semantic: true,
            allow_image_semantic: true,
            limit: 10,
            now_ms: None,
            tz_offset_secs: 0,
        };

        let hits =
            search_clipboard_enriched(Some(&index_db), &vectors_db, Some(&session), &req).unwrap();
        let hit_map: HashMap<&str, ClipboardMatchKind> =
            hits.iter().map(|h| (h.id.as_str(), h.match_kind)).collect();

        // Gemma 768d text hit, local indexed doc vector, clipboard image hit, and indexed image file hit all match;
        // orthogonal c_gemma_miss, cloud placeholder c_file_cloud, and different-model c_openai_384 MUST NOT match.
        assert_eq!(
            hit_map.get("c_gemma_hit"),
            Some(&ClipboardMatchKind::SemanticText)
        );
        assert_eq!(
            hit_map.get("c_file_doc"),
            Some(&ClipboardMatchKind::SemanticText)
        );
        assert_eq!(
            hit_map.get("c_clip_img"),
            Some(&ClipboardMatchKind::SemanticImage)
        );
        assert_eq!(
            hit_map.get("c_file_img"),
            Some(&ClipboardMatchKind::SemanticImage)
        );
        assert!(!hit_map.contains_key("c_gemma_miss"));
        assert!(!hit_map.contains_key("c_file_cloud"));
        assert!(!hit_map.contains_key("c_openai_384"));

        // Verify OpenAI 384d scoring isolates strictly to the 384d model_id and never collides with Gemma 768d.
        let vconn = open_vectors_read(&vectors_db).unwrap().unwrap();
        let live_refs: HashMap<&str, &LiveClipRef> =
            req.live_clips.iter().map(|c| (c.id.as_str(), c)).collect();
        let mut openai_hits = HashMap::new();
        score_clip_vectors(
            &vconn,
            &VectorScoreQuery {
                modality: "text",
                model_id: "openai/text-embedding-3-small/384",
                query_vec: &unit_vec(384, 0),
                min_cosine: TEXT_SEMANTIC_MIN_COSINE,
                match_kind: ClipboardMatchKind::SemanticText,
            },
            &live_refs,
            &mut openai_hits,
        )
        .unwrap();
        assert_eq!(openai_hits.len(), 1);
        assert!(openai_hits.contains_key("c_openai_384"));
    }

    #[test]
    fn base64_decoder_handles_standard_and_data_uri() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(
            decode_base64("data:image/png;base64,iVBORw==").unwrap(),
            vec![0x89, 0x50, 0x4e, 0x47]
        );
        assert!(decode_base64("not!valid").is_err());
    }

    #[test]
    fn windows_path_lookup_variants_cover_verbatim_drive_case_and_unc() {
        let expand = |raw: &str| {
            let clean = raw.trim().trim_end_matches(['/', '\\']);
            let mut out = vec![clean.to_owned()];
            expand_windows_path_variants(clean, &mut out);
            out
        };

        // Verbatim drive path matches plain uppercase/lowercase and forward-slash forms.
        let from_verbatim = expand(r"\\?\C:\Users\Alice\report.pdf");
        assert!(from_verbatim.contains(&r"C:\Users\Alice\report.pdf".to_string()));
        assert!(from_verbatim.contains(&r"c:\Users\Alice\report.pdf".to_string()));
        assert!(from_verbatim.contains(&r"\\?\c:\Users\Alice\report.pdf".to_string()));
        assert!(from_verbatim.contains(&"C:/Users/Alice/report.pdf".to_string()));

        // Lowercase drive path (e.g. VS Code / CLI copy) matches uppercase Win32 & verbatim paths.
        let from_lower = expand(r"c:\Users\Alice\report.pdf");
        assert!(from_lower.contains(&r"C:\Users\Alice\report.pdf".to_string()));
        assert!(from_lower.contains(&r"\\?\C:\Users\Alice\report.pdf".to_string()));
        assert!(from_lower.contains(&r"\\?\c:\Users\Alice\report.pdf".to_string()));

        // Uppercase plain drive path matches verbatim & lowercase variants.
        let from_upper = expand(r"C:\Users\Alice\report.pdf");
        assert!(from_upper.contains(&r"\\?\C:\Users\Alice\report.pdf".to_string()));
        assert!(from_upper.contains(&r"c:\Users\Alice\report.pdf".to_string()));

        // Verbatim UNC <-> standard UNC bidirectional matching.
        let from_verbatim_unc = expand(r"\\?\UNC\fileserver\team\spec.docx");
        assert!(from_verbatim_unc.contains(&r"\\fileserver\team\spec.docx".to_string()));
        assert!(from_verbatim_unc.contains(&"//fileserver/team/spec.docx".to_string()));

        let from_plain_unc = expand(r"\\fileserver\team\spec.docx");
        assert!(from_plain_unc.contains(&r"\\?\UNC\fileserver\team\spec.docx".to_string()));

        // Regression: CJK Windows paths where byte offset 8 falls inside a multi-byte UTF-8 scalar
        // must never panic and must still emit verbatim, drive-case, and UNC variants cleanly.
        let cjk_invoice = expand(r"C:\发票.pdf");
        assert!(cjk_invoice.contains(&r"c:\发票.pdf".to_string()));
        assert!(cjk_invoice.contains(&r"\\?\C:\发票.pdf".to_string()));

        let cjk_verbatim = expand(r"\\?\C:\发票.pdf");
        assert!(cjk_verbatim.contains(&r"C:\发票.pdf".to_string()));
        assert!(cjk_verbatim.contains(&r"c:\发票.pdf".to_string()));

        let cjk_short = expand(r"C:\发.pdf");
        assert!(cjk_short.contains(&r"\\?\C:\发.pdf".to_string()));
        assert!(cjk_short.contains(&r"c:\发.pdf".to_string()));

        let cjk_unc = expand(r"\\?\UNC\服务器\共享\发票.pdf");
        assert!(cjk_unc.contains(&r"\\服务器\共享\发票.pdf".to_string()));
        assert!(cjk_unc.contains(&"//服务器/共享/发票.pdf".to_string()));
    }

    #[test]
    fn single_cjk_img_query_scores_image_vectors_and_applies_structured_filters() {
        assert_eq!(crate::image_search::image_query("人").as_ref(), "人的照片");

        let tmp = TempDir::new("cjk-img-filters");
        let docs_dir = tmp.0.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();
        let img_file = docs_dir.join("portrait.png");
        fs::write(&img_file, b"not-read-during-query").unwrap();

        let index_db = tmp.0.join("index.sqlite");
        crate::scan(
            &index_db,
            &crate::Scope {
                roots: vec![docs_dir.clone()],
                documents: true,
                content_roots: Some(vec![docs_dir.clone()]),
                ..crate::Scope::default()
            },
        )
        .unwrap();
        let img_path = fs::canonicalize(&img_file)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        {
            let conn = Connection::open(&index_db).unwrap();
            let packed = pack(&unit_vec(crate::gemma::DIMENSIONS, 0));
            conn.execute(
                "INSERT INTO image_embedding SELECT id, ?1, 'stamp', ?2 FROM item WHERE path = ?3",
                params![crate::IMAGE_MODEL_ID, packed, img_path],
            )
            .unwrap();
        }

        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");
        index_clipboard_images_with_encoder(
            &vectors_db,
            &[
                ClipboardImageInput {
                    id: "clip_img_match".into(),
                    digest: "di1".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
                ClipboardImageInput {
                    id: "clip_img_filtered_out".into(),
                    digest: "di2".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
            ],
            8,
            |_| {
                Ok(vec![
                    Some(unit_vec(crate::gemma::DIMENSIONS, 0)),
                    Some(unit_vec(crate::gemma::DIMENSIONS, 0)),
                ])
            },
        )
        .unwrap();

        let session = GemmaSearchSession::open_image_fixture_for_test(&index_db, || {
            unit_vec(crate::gemma::DIMENSIONS, 0)
        })
        .unwrap();

        let now_ms: u64 = 1_775_044_800_000;
        let day_ms: u64 = 86_400_000;
        let clips = vec![
            LiveClipRef {
                id: "clip_img_match".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                digest: "di1".into(),
                file_paths: Vec::new(),
                sensitive: false,
                captured_at_ms: Some(now_ms - day_ms),
                byte_size: Some(200 * 1024),
                source_app: Some("WeChat".into()),
                source_bundle_id: Some("com.tencent.xinWeChat".into()),
            },
            LiveClipRef {
                id: "clip_img_filtered_out".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                digest: "di2".into(),
                file_paths: Vec::new(),
                sensitive: false,
                captured_at_ms: Some(now_ms - 20 * day_ms),
                byte_size: Some(10 * 1024),
                source_app: Some("Safari".into()),
                source_bundle_id: Some("com.apple.Safari".into()),
            },
            LiveClipRef {
                id: "clip_file_img".into(),
                kind: ClipboardItemKind::File,
                pinned: false,
                digest: "dfi1".into(),
                file_paths: vec![img_path],
                sensitive: false,
                captured_at_ms: Some(now_ms - day_ms),
                byte_size: Some(500 * 1024),
                source_app: Some("Finder".into()),
                source_bundle_id: Some("com.apple.finder".into()),
            },
        ];

        // 1. `"img 人"` parses as Image filter + `"人"`, scores clip_vector(modality='image')
        // even when allow_text_semantic is false.
        let req_img_only = ClipboardEnrichedRequest {
            query: "img 人".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: clips.clone(),
            allow_file_body: false,
            allow_text_semantic: false,
            allow_image_semantic: true,
            limit: 10,
            now_ms: Some(now_ms),
            tz_offset_secs: 0,
        };
        let hits_img =
            search_clipboard_enriched(Some(&index_db), &vectors_db, Some(&session), &req_img_only)
                .unwrap();
        let ids_img: HashSet<&str> = hits_img.iter().map(|h| h.id.as_str()).collect();
        assert!(ids_img.contains("clip_img_match"));
        assert!(ids_img.contains("clip_img_filtered_out"));
        assert!(!ids_img.contains("clip_file_img")); // File excluded by `img` kind filter

        // 2. Plain single-CJK `"人"` under All scores BOTH clipboard image AND indexed image file.
        let req_all = ClipboardEnrichedRequest {
            query: "人".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: clips.clone(),
            allow_file_body: false,
            allow_text_semantic: false,
            allow_image_semantic: true,
            limit: 10,
            now_ms: Some(now_ms),
            tz_offset_secs: 0,
        };
        let hits_all =
            search_clipboard_enriched(Some(&index_db), &vectors_db, Some(&session), &req_all)
                .unwrap();
        let ids_all: HashSet<&str> = hits_all.iter().map(|h| h.id.as_str()).collect();
        assert!(ids_all.contains("clip_img_match"));
        assert!(ids_all.contains("clip_file_img"));
        assert!(
            hits_all
                .iter()
                .all(|h| h.match_kind == ClipboardMatchKind::SemanticImage)
        );

        // 3. Structured `size:`, `time:`, `app:` filters narrow enriched semantic hits.
        let req_filtered = ClipboardEnrichedRequest {
            query: "img size:>100kb time:7d app:wechat 人".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: clips,
            allow_file_body: false,
            allow_text_semantic: false,
            allow_image_semantic: true,
            limit: 10,
            now_ms: Some(now_ms),
            tz_offset_secs: 0,
        };
        let hits_filtered =
            search_clipboard_enriched(Some(&index_db), &vectors_db, Some(&session), &req_filtered)
                .unwrap();
        assert_eq!(hits_filtered.len(), 1);
        assert_eq!(hits_filtered[0].id, "clip_img_match");
        assert_eq!(
            hits_filtered[0].match_kind,
            ClipboardMatchKind::SemanticImage
        );
    }

    #[test]
    fn clipboard_vector_status_is_readonly_preserves_recency_and_matches_openai_prefix() {
        let tmp = TempDir::new("vector-status");
        let db = tmp.0.join("clipboard-vectors.sqlite");

        let text_cands = vec![
            ClipboardVectorCandidate {
                id: "t_newest".into(),
                digest: "d_new".into(),
            },
            ClipboardVectorCandidate {
                id: "t_mid".into(),
                digest: "d_mid".into(),
            },
            ClipboardVectorCandidate {
                id: "t_oldest".into(),
                digest: "d_old".into(),
            },
        ];
        let img_cands = vec![
            ClipboardVectorCandidate {
                id: "i_newest".into(),
                digest: "di_new".into(),
            },
            ClipboardVectorCandidate {
                id: "i_oldest".into(),
                digest: "di_old".into(),
            },
        ];

        // 1. Missing DB: strictly read-only (never creates DB file) and returns all missing in order.
        let s0 = clipboard_vector_status(&db, &text_cands, &img_cands, None, true).unwrap();
        assert!(!db.exists(), "status must never create missing DB file");
        assert_eq!(s0.indexed_text_count, 0);
        assert_eq!(s0.indexed_image_count, 0);
        assert_eq!(s0.missing_text_ids, vec!["t_newest", "t_mid", "t_oldest"]);
        assert_eq!(s0.missing_image_ids, vec!["i_newest", "i_oldest"]);

        // 2. Partially index Gemma text (`t_mid`) and image (`i_oldest`).
        index_clipboard_texts_with_encoder(
            &db,
            &[ClipboardTextInput {
                id: "t_mid".into(),
                digest: "d_mid".into(),
                text: "middle note".into(),
                sensitive: false,
            }],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))]),
        )
        .unwrap();
        index_clipboard_images_with_encoder(
            &db,
            &[ClipboardImageInput {
                id: "i_oldest".into(),
                digest: "di_old".into(),
                png_bytes: vec![0x89, b'P', b'N', b'G'],
                image_path: None,
            }],
            8,
            |_| Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))]),
        )
        .unwrap();

        let s1 = clipboard_vector_status(&db, &text_cands, &img_cands, None, true).unwrap();
        assert_eq!(s1.indexed_text_count, 1);
        assert_eq!(s1.indexed_image_count, 1);
        assert_eq!(s1.missing_text_ids, vec!["t_newest", "t_oldest"]);
        assert_eq!(s1.missing_image_ids, vec!["i_newest"]);

        // `check_images = false` skips image lookup cleanly.
        let s_no_img = clipboard_vector_status(&db, &text_cands, &img_cands, None, false).unwrap();
        assert_eq!(s_no_img.indexed_image_count, 0);
        assert!(s_no_img.missing_image_ids.is_empty());

        // 3. Index remaining Gemma texts + image -> 0 missing.
        index_clipboard_texts_with_encoder(
            &db,
            &[
                ClipboardTextInput {
                    id: "t_newest".into(),
                    digest: "d_new".into(),
                    text: "newest note".into(),
                    sensitive: false,
                },
                ClipboardTextInput {
                    id: "t_oldest".into(),
                    digest: "d_old".into(),
                    text: "oldest note".into(),
                    sensitive: false,
                },
            ],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| {
                Ok(vec![
                    Some(unit_vec(crate::gemma::DIMENSIONS, 0)),
                    Some(unit_vec(crate::gemma::DIMENSIONS, 1)),
                ])
            },
        )
        .unwrap();
        index_clipboard_images_with_encoder(
            &db,
            &[ClipboardImageInput {
                id: "i_newest".into(),
                digest: "di_new".into(),
                png_bytes: vec![0x89, b'P', b'N', b'G'],
                image_path: None,
            }],
            8,
            |_| Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))]),
        )
        .unwrap();

        let s2 = clipboard_vector_status(&db, &text_cands, &img_cands, None, true).unwrap();
        assert_eq!(s2.indexed_text_count, 3);
        assert_eq!(s2.indexed_image_count, 2);
        assert!(s2.missing_text_ids.is_empty());
        assert!(s2.missing_image_ids.is_empty());

        // 4. LocalOpenAiModel prefix matching resolves dims-suffixed canonical IDs with zero HTTP probes.
        let openai_model_id = crate::local_openai::canonical_model_id("bge-m3", 1024);
        index_clipboard_texts_with_encoder(
            &db,
            &[ClipboardTextInput {
                id: "t_newest".into(),
                digest: "d_new".into(),
                text: "newest note".into(),
                sensitive: false,
            }],
            &openai_model_id,
            1024,
            16,
            |_| Ok(vec![Some(unit_vec(1024, 0))]),
        )
        .unwrap();

        let s_openai = clipboard_vector_status(
            &db,
            &text_cands,
            &img_cands,
            Some(TextModelMatcher::LocalOpenAiModel("bge-m3")),
            false,
        )
        .unwrap();
        assert_eq!(s_openai.indexed_text_count, 1);
        assert_eq!(s_openai.missing_text_ids, vec!["t_mid", "t_oldest"]);
    }

    fn vec_with_cosine_to_axis0(dims: usize, cos: f32) -> Vec<f32> {
        let mut v = vec![0.0_f32; dims];
        v[0] = cos;
        v[1] = (1.0 - cos * cos).max(0.0).sqrt();
        v
    }

    #[test]
    fn calibrated_gemma_vs_local_openai_cosine_floors_and_adaptive_image_floor() {
        let tmp = TempDir::new("calibrated-floors");
        let index_db = tmp.0.join("index.sqlite");
        crate::open_write(&index_db, false).unwrap();
        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");

        // 1. Built-in Gemma image floor (0.65): 0.60 noise REJECTED, 0.71 signal PASSES.
        //    Built-in Gemma text floor (0.78): 0.65 noise REJECTED, 0.85 signal PASSES.
        index_clipboard_images_with_encoder(
            &vectors_db,
            &[
                ClipboardImageInput {
                    id: "img_noise_60".into(),
                    digest: "di60".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
                ClipboardImageInput {
                    id: "img_hit_71".into(),
                    digest: "di71".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
            ],
            8,
            |_| {
                Ok(vec![
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.60)),
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.71)),
                ])
            },
        )
        .unwrap();

        index_clipboard_texts_with_encoder(
            &vectors_db,
            &[
                ClipboardTextInput {
                    id: "txt_gemma_noise_65".into(),
                    digest: "dt65".into(),
                    text: "gemma anisotropic background noise".into(),
                    sensitive: false,
                },
                ClipboardTextInput {
                    id: "txt_gemma_hit_85".into(),
                    digest: "dt85".into(),
                    text: "gemma true semantic match".into(),
                    sensitive: false,
                },
            ],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| {
                Ok(vec![
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.65)),
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.85)),
                ])
            },
        )
        .unwrap();

        let gemma_session = GemmaSearchSession::open_image_fixture_for_test(&index_db, || {
            unit_vec(crate::gemma::DIMENSIONS, 0)
        })
        .unwrap();

        // Also verify `encode_clipboard_image_query` accepts single-CJK & mixed CJK (`"人 png"`).
        assert!(
            gemma_session
                .encode_clipboard_image_query("人")
                .unwrap()
                .is_some()
        );
        assert!(
            gemma_session
                .encode_clipboard_image_query("人 png")
                .unwrap()
                .is_some()
        );

        let gemma_req = ClipboardEnrichedRequest {
            query: "architecture design".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: vec![
                LiveClipRef {
                    id: "img_noise_60".into(),
                    kind: ClipboardItemKind::Image,
                    pinned: false,
                    digest: "di60".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "img_hit_71".into(),
                    kind: ClipboardItemKind::Image,
                    pinned: false,
                    digest: "di71".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "txt_gemma_noise_65".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "dt65".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "txt_gemma_hit_85".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "dt85".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
            ],
            allow_file_body: false,
            allow_text_semantic: true,
            allow_image_semantic: true,
            limit: 10,
            now_ms: None,
            tz_offset_secs: 0,
        };
        let gemma_hits = search_clipboard_enriched(
            Some(&index_db),
            &vectors_db,
            Some(&gemma_session),
            &gemma_req,
        )
        .unwrap();
        let hit_ids: HashSet<&str> = gemma_hits.iter().map(|h| h.id.as_str()).collect();
        assert!(
            !hit_ids.contains("img_noise_60"),
            "0.60 Gemma image noise must be rejected"
        );
        assert!(
            hit_ids.contains("img_hit_71"),
            "0.71 Gemma image signal must pass"
        );
        assert!(
            !hit_ids.contains("txt_gemma_noise_65"),
            "0.65 Gemma text noise must be rejected"
        );
        assert!(
            hit_ids.contains("txt_gemma_hit_85"),
            "0.85 Gemma text signal must pass"
        );

        // 2. Local OpenAI text floor (0.28): 0.35 passes while 0.20 is rejected.
        let openai_model = crate::local_openai::canonical_model_id("nomic-embed-text", 384);
        index_clipboard_texts_with_encoder(
            &vectors_db,
            &[
                ClipboardTextInput {
                    id: "txt_openai_hit_35".into(),
                    digest: "do35".into(),
                    text: "openai moderate match".into(),
                    sensitive: false,
                },
                ClipboardTextInput {
                    id: "txt_openai_noise_20".into(),
                    digest: "do20".into(),
                    text: "openai low noise".into(),
                    sensitive: false,
                },
            ],
            &openai_model,
            384,
            16,
            |_| {
                Ok(vec![
                    Some(vec_with_cosine_to_axis0(384, 0.35)),
                    Some(vec_with_cosine_to_axis0(384, 0.20)),
                ])
            },
        )
        .unwrap();
        let openai_session = GemmaSearchSession::open_local_openai_fixture_for_test(
            &index_db,
            openai_model,
            384,
            || unit_vec(384, 0),
            None,
        )
        .unwrap();
        let openai_req = ClipboardEnrichedRequest {
            query: "moderate match".into(),
            ui_filter: ClipboardKindFilter::All,
            live_clips: vec![
                LiveClipRef {
                    id: "txt_openai_hit_35".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "do35".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
                LiveClipRef {
                    id: "txt_openai_noise_20".into(),
                    kind: ClipboardItemKind::Text,
                    pinned: false,
                    digest: "do20".into(),
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                },
            ],
            allow_file_body: false,
            allow_text_semantic: true,
            allow_image_semantic: false,
            limit: 10,
            now_ms: None,
            tz_offset_secs: 0,
        };
        let openai_hits = search_clipboard_enriched(
            Some(&index_db),
            &vectors_db,
            Some(&openai_session),
            &openai_req,
        )
        .unwrap();
        assert_eq!(openai_hits.len(), 1);
        assert_eq!(openai_hits[0].id, "txt_openai_hit_35");

        // 3. Adaptive image floor (>= 16 candidates, capped at 0.70):
        //    16 background images clustered at 0.65..0.67 push adaptive floor above 0.67 while
        //    remaining capped <= 0.70, rejecting 0.66 noise while keeping real 0.72 portrait match.
        let adapt_db = tmp.0.join("adaptive-vectors.sqlite");
        let mut live_adapt = Vec::new();
        for batch in 0..2 {
            let mut batch_inputs = Vec::new();
            let mut batch_cos = Vec::new();
            for j in 0..8 {
                let idx = batch * 8 + j;
                let id = format!("bg_{idx}");
                let digest = format!("dbg_{idx}");
                let cos = 0.655 + (idx as f32) * 0.001; // 0.655..0.670
                batch_inputs.push(ClipboardImageInput {
                    id: id.clone(),
                    digest: digest.clone(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                });
                batch_cos.push(cos);
                live_adapt.push(LiveClipRef {
                    id,
                    kind: ClipboardItemKind::Image,
                    pinned: false,
                    digest,
                    file_paths: Vec::new(),
                    sensitive: false,
                    captured_at_ms: None,
                    byte_size: None,
                    source_app: None,
                    source_bundle_id: None,
                });
            }
            index_clipboard_images_with_encoder(&adapt_db, &batch_inputs, 8, |_| {
                Ok(batch_cos
                    .iter()
                    .map(|&c| Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, c)))
                    .collect())
            })
            .unwrap();
        }
        index_clipboard_images_with_encoder(
            &adapt_db,
            &[ClipboardImageInput {
                id: "real_portrait_72".into(),
                digest: "d_real".into(),
                png_bytes: vec![0x89, b'P', b'N', b'G'],
                image_path: None,
            }],
            8,
            |_| {
                Ok(vec![Some(vec_with_cosine_to_axis0(
                    crate::gemma::DIMENSIONS,
                    0.72,
                ))])
            },
        )
        .unwrap();
        live_adapt.push(LiveClipRef {
            id: "real_portrait_72".into(),
            kind: ClipboardItemKind::Image,
            pinned: false,
            digest: "d_real".into(),
            file_paths: Vec::new(),
            sensitive: false,
            captured_at_ms: None,
            byte_size: None,
            source_app: None,
            source_bundle_id: None,
        });

        let adapt_hits = search_clipboard_enriched(
            Some(&index_db),
            &adapt_db,
            Some(&gemma_session),
            &ClipboardEnrichedRequest {
                query: "img 人".into(),
                ui_filter: ClipboardKindFilter::All,
                live_clips: live_adapt,
                allow_file_body: false,
                allow_text_semantic: false,
                allow_image_semantic: true,
                limit: 20,
                now_ms: None,
                tz_offset_secs: 0,
            },
        )
        .unwrap();
        let adapt_ids: HashSet<&str> = adapt_hits.iter().map(|h| h.id.as_str()).collect();
        assert!(adapt_ids.contains("real_portrait_72"));
        assert!(
            !adapt_ids.contains("bg_0"),
            "0.655 background noise must be filtered by adaptive floor"
        );
        assert!(
            !adapt_ids.contains("bg_5"),
            "0.660 background noise must be filtered by adaptive floor"
        );
    }

    #[test]
    fn visual_image_search_excludes_ocr_text_semantic_topic_drift_but_keeps_text_only_fallback() {
        let tmp = TempDir::new("img-ocr-isolation");
        let index_db = tmp.0.join("index.sqlite");
        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");
        let _ = crate::open_write(&index_db, false).unwrap();

        // A survey screenshot has a very high OCR text-semantic score (0.95) for a loosely
        // related topic query, but a low visual image score (0.60).
        index_clipboard_texts_with_encoder(
            &vectors_db,
            &[ClipboardTextInput {
                id: "survey_shot".into(),
                digest: "d_survey".into(),
                text: "survey article screenshot ocr text".into(),
                sensitive: false,
            }],
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            16,
            |_| {
                Ok(vec![Some(vec_with_cosine_to_axis0(
                    crate::gemma::DIMENSIONS,
                    0.95,
                ))])
            },
        )
        .unwrap();
        index_clipboard_images_with_encoder(
            &vectors_db,
            &[
                ClipboardImageInput {
                    id: "survey_shot".into(),
                    digest: "d_survey".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
                ClipboardImageInput {
                    id: "visual_match".into(),
                    digest: "d_visual".into(),
                    png_bytes: vec![0x89, b'P', b'N', b'G'],
                    image_path: None,
                },
            ],
            8,
            |_| {
                Ok(vec![
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.60)),
                    Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, 0.74)),
                ])
            },
        )
        .unwrap();

        let gemma_session = GemmaSearchSession::open_image_fixture_for_test(&index_db, || {
            unit_vec(crate::gemma::DIMENSIONS, 0)
        })
        .unwrap();

        let clips = vec![
            LiveClipRef {
                id: "survey_shot".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                digest: "d_survey".into(),
                file_paths: Vec::new(),
                sensitive: false,
                captured_at_ms: None,
                byte_size: None,
                source_app: None,
                source_bundle_id: None,
            },
            LiveClipRef {
                id: "visual_match".into(),
                kind: ClipboardItemKind::Image,
                pinned: false,
                digest: "d_visual".into(),
                file_paths: Vec::new(),
                sensitive: false,
                captured_at_ms: None,
                byte_size: None,
                source_app: None,
                source_bundle_id: None,
            },
        ];

        // With visual image search enabled (`img ...`), OCR text-semantic must NOT pull in
        // `survey_shot`; only `visual_match` matches.
        let visual_hits = search_clipboard_enriched(
            Some(&index_db),
            &vectors_db,
            Some(&gemma_session),
            &ClipboardEnrichedRequest {
                query: "img 风景".into(),
                ui_filter: ClipboardKindFilter::All,
                live_clips: clips.clone(),
                allow_file_body: false,
                allow_text_semantic: true,
                allow_image_semantic: true,
                limit: 10,
                now_ms: None,
                tz_offset_secs: 0,
            },
        )
        .unwrap();
        assert_eq!(visual_hits.len(), 1);
        assert_eq!(visual_hits[0].id, "visual_match");
        assert_eq!(visual_hits[0].match_kind, ClipboardMatchKind::SemanticImage);

        // When visual image search is disabled (`allow_image_semantic = false`, e.g. text-only
        // backend without mmproj), OCR text-semantic still acts as fallback.
        let fallback_hits = search_clipboard_enriched(
            Some(&index_db),
            &vectors_db,
            Some(&gemma_session),
            &ClipboardEnrichedRequest {
                query: "img 风景".into(),
                ui_filter: ClipboardKindFilter::All,
                live_clips: clips,
                allow_file_body: false,
                allow_text_semantic: true,
                allow_image_semantic: false,
                limit: 10,
                now_ms: None,
                tz_offset_secs: 0,
            },
        )
        .unwrap();
        assert_eq!(fallback_hits.len(), 1);
        assert_eq!(fallback_hits[0].id, "survey_shot");
        assert_eq!(
            fallback_hits[0].match_kind,
            ClipboardMatchKind::SemanticText
        );
    }

    #[test]
    fn gemma_text_semantic_applies_adaptive_floor_against_high_background_cluster() {
        let tmp = TempDir::new("text-adapt");
        let index_db = tmp.0.join("index.sqlite");
        let vectors_db = tmp.0.join("clipboard-vectors.sqlite");
        let _ = crate::open_write(&index_db, false).unwrap();

        let mut inputs = Vec::new();
        let mut cosines = Vec::new();
        let mut live = Vec::new();
        for idx in 0..16 {
            let id = format!("tbg_{idx}");
            let digest = format!("dtbg_{idx}");
            let cos = 0.785 + (idx as f32) * 0.001; // 0.785..0.800
            inputs.push(ClipboardTextInput {
                id: id.clone(),
                digest: digest.clone(),
                text: format!("background text note {idx}"),
                sensitive: false,
            });
            cosines.push(cos);
            live.push(LiveClipRef {
                id,
                kind: ClipboardItemKind::Text,
                pinned: false,
                digest,
                file_paths: Vec::new(),
                sensitive: false,
                captured_at_ms: None,
                byte_size: None,
                source_app: None,
                source_bundle_id: None,
            });
        }
        inputs.push(ClipboardTextInput {
            id: "real_text_hit".into(),
            digest: "d_real_txt".into(),
            text: "strongly matching target note".into(),
            sensitive: false,
        });
        cosines.push(0.92);
        live.push(LiveClipRef {
            id: "real_text_hit".into(),
            kind: ClipboardItemKind::Text,
            pinned: false,
            digest: "d_real_txt".into(),
            file_paths: Vec::new(),
            sensitive: false,
            captured_at_ms: None,
            byte_size: None,
            source_app: None,
            source_bundle_id: None,
        });

        index_clipboard_texts_with_encoder(
            &vectors_db,
            &inputs,
            crate::GEMMA_MODEL_ID,
            crate::gemma::DIMENSIONS,
            32,
            |_| {
                Ok(cosines
                    .iter()
                    .map(|&c| Some(vec_with_cosine_to_axis0(crate::gemma::DIMENSIONS, c)))
                    .collect())
            },
        )
        .unwrap();

        let gemma_session = GemmaSearchSession::open_image_fixture_for_test(&index_db, || {
            unit_vec(crate::gemma::DIMENSIONS, 0)
        })
        .unwrap();

        let hits = search_clipboard_enriched(
            Some(&index_db),
            &vectors_db,
            Some(&gemma_session),
            &ClipboardEnrichedRequest {
                query: "target note".into(),
                ui_filter: ClipboardKindFilter::Text,
                live_clips: live,
                allow_file_body: false,
                allow_text_semantic: true,
                allow_image_semantic: false,
                limit: 20,
                now_ms: None,
                tz_offset_secs: 0,
            },
        )
        .unwrap();
        let hit_ids: HashSet<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert!(hit_ids.contains("real_text_hit"));
        assert!(!hit_ids.contains("tbg_0"));
        assert!(!hit_ids.contains("tbg_15"));
    }

    #[test]
    fn image_preprocess_skips_corrupt_sibling_without_aborting_batch() {
        let tmp = TempDir::new("img-preprocess");
        let db = tmp.0.join("clipboard-vectors.sqlite");
        let mut received_lens = Vec::new();
        let written = index_clipboard_images_with_preprocess(
            &db,
            &[
                ClipboardImageInput {
                    id: "bad_img".into(),
                    digest: "dbad".into(),
                    png_bytes: b"not-a-valid-image".to_vec(),
                    image_path: None,
                },
                ClipboardImageInput {
                    id: "good_img".into(),
                    digest: "dgood".into(),
                    png_bytes: vec![1, 2, 3, 4],
                    image_path: None,
                },
            ],
            4,
            |raw| (raw.len() == 4).then(|| vec![9, 9]),
            |slices| {
                received_lens = slices.iter().map(|s| s.len()).collect();
                Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))])
            },
        )
        .unwrap();
        assert_eq!(written, 1);
        assert_eq!(received_lens, vec![2]);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn real_thumbnail_downscales_oversized_retina_png_below_2mib() {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;

        // Build an uncompressed/noisy 900x900 RGB PNG (> 2 MiB raw PNG bytes) to prove
        // `crate::image_decode::thumbnail` shrinks it well below `IMAGE_MAX_BYTES = 2 MiB`.
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFF_u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if (crc & 1) != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc_buf = Vec::with_capacity(4 + data.len());
            crc_buf.extend_from_slice(tag);
            crc_buf.extend_from_slice(data);
            out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
        }
        let (w, h) = (900_u32, 900_u32);
        let row_bytes = w as usize * 3 + 1;
        let mut raw_scanlines = vec![0u8; row_bytes * h as usize];
        let mut seed: u32 = 0x9E37_79B9;
        for row in raw_scanlines.chunks_exact_mut(row_bytes) {
            for pixel in &mut row[1..] {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *pixel = (seed >> 24) as u8;
            }
        }
        let mut z = ZlibEncoder::new(Vec::new(), Compression::none());
        z.write_all(&raw_scanlines).unwrap();
        let idat = z.finish().unwrap();
        let mut big_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
        push_chunk(&mut big_png, b"IHDR", &ihdr);
        push_chunk(&mut big_png, b"IDAT", &idat);
        push_chunk(&mut big_png, b"IEND", &[]);
        assert!(
            big_png.len() > 2 * 1024 * 1024,
            "fixture PNG must exceed 2 MiB IMAGE_MAX_BYTES, got {} bytes",
            big_png.len()
        );

        let tmp = TempDir::new("retina-thumb");
        let db = tmp.0.join("clipboard-vectors.sqlite");
        let mut encoded_sizes = Vec::new();
        let written = index_clipboard_images_with_preprocess(
            &db,
            &[
                ClipboardImageInput {
                    id: "corrupt_sibling".into(),
                    digest: "dbad".into(),
                    png_bytes: b"corrupt-png-bytes".to_vec(),
                    image_path: None,
                },
                ClipboardImageInput {
                    id: "retina_clip".into(),
                    digest: "dretina".into(),
                    png_bytes: big_png,
                    image_path: None,
                },
            ],
            4,
            crate::image_decode::thumbnail,
            |slices| {
                encoded_sizes = slices.iter().map(|s| s.len()).collect();
                Ok(vec![Some(unit_vec(crate::gemma::DIMENSIONS, 0))])
            },
        )
        .unwrap();
        assert_eq!(written, 1);
        assert_eq!(encoded_sizes.len(), 1);
        assert!(
            encoded_sizes[0] < 2 * 1024 * 1024,
            "thumbnail must shrink >2 MiB Retina PNG below IMAGE_MAX_BYTES, got {} bytes",
            encoded_sizes[0]
        );
    }
}
