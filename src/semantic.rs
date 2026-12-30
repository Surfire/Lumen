use crate::{
    Hit, Model, ModelBackend, PdfHelperPolicy, Scope, absolute,
    diagnose::read_snapshot,
    document_stamp_sql, gemma,
    index::{DocumentKind, in_explicit_content_root},
    local_openai::{LocalOpenAiConfig, LocalOpenAiWorker, canonical_model_prefix},
    model::{Role, Unencodable},
    open_write, read_document_stamp, row_hit, saved_index_scope,
    vector::{
        DeltaOutcome, DeltaWatermark, Matrix, QuantizedMatrix, QuantizedMatrixCache, SidecarRow,
        adaptive_floor, dot_blob_f32, fnv1a_64, pack, quantized_row_bytes, read_i64_le,
        read_i64_le_stream, read_sidecar_str, read_sidecar_str_stream, read_u64_le,
        read_u64_le_stream, sidecar_path_for, write_sidecar_str,
    },
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    collections::HashMap,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const CHUNK_CHARS: usize = 512;
const OVERLAP_CHARS: usize = 96;
const EARLIEST_BREAK: usize = 320;
const MAX_DOCUMENT_CHUNKS: usize = 128;
const LEGACY_COUNT_FALLBACK_THRESHOLD: i64 = 1024;
/// Structured/log text files remain lexical-only (FTS5) and are excluded from semantic vectors.
const LEXICAL_ONLY_TEXT_EXTENSIONS: &[&str] = &["log", "csv", "tsv"];
const LOW_RAM_MIN_TEXT_VECTOR_BYTES: u64 = 32 * 1024 * 1024;
const LOW_RAM_MAX_TEXT_VECTOR_BYTES: u64 = 64 * 1024 * 1024;
const BALANCED_MAX_TEXT_VECTOR_BYTES: u64 = 512 * 1024 * 1024;
const MIN_TEXT_VECTOR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEXT_VECTOR_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_BATCH: usize = 1000;

pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS semantic_state(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        model TEXT, dimensions INTEGER CHECK(dimensions BETWEEN 8 AND 4096),
        vectors INTEGER NOT NULL DEFAULT 0 CHECK(vectors>=0)
    );
    INSERT OR IGNORE INTO semantic_state(singleton) VALUES(1);
    CREATE TABLE IF NOT EXISTS semantic_document(
        document_id INTEGER PRIMARY KEY,
        prepared INTEGER NOT NULL DEFAULT 0
    );
    INSERT OR IGNORE INTO semantic_document(document_id) SELECT id FROM document;
    CREATE INDEX IF NOT EXISTS semantic_document_pending ON semantic_document(document_id) WHERE prepared=0;
    CREATE TABLE IF NOT EXISTS semantic_chunk(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        document_id INTEGER NOT NULL,
        start_byte INTEGER NOT NULL CHECK(start_byte>=0),
        end_byte INTEGER NOT NULL CHECK(end_byte>start_byte),
        vector BLOB,
        UNIQUE(document_id,start_byte)
    );
    CREATE INDEX IF NOT EXISTS semantic_pending ON semantic_chunk(id) WHERE vector IS NULL;
    CREATE TRIGGER IF NOT EXISTS semantic_vector_updated AFTER UPDATE OF vector ON semantic_chunk
        WHEN (old.vector IS NULL) != (new.vector IS NULL)
    BEGIN
        UPDATE semantic_state SET vectors = vectors + CASE WHEN new.vector IS NULL THEN -1 ELSE 1 END;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_vector_deleted AFTER DELETE ON semantic_chunk
        WHEN old.vector IS NOT NULL
    BEGIN
        UPDATE semantic_state SET vectors = vectors - 1;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_document_inserted AFTER INSERT ON document
    BEGIN
        INSERT INTO semantic_document(document_id) VALUES(new.id);
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_document_deleted AFTER DELETE ON document
    BEGIN
        DELETE FROM semantic_document WHERE document_id=old.id;
        DELETE FROM semantic_chunk WHERE document_id=old.id;
    END;
    DELETE FROM embedding WHERE EXISTS(SELECT 1 FROM info WHERE key='model');
    DELETE FROM info WHERE key='model';
";

pub(super) const SKIP_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS semantic_skip(chunk_id INTEGER PRIMARY KEY, model TEXT NOT NULL);
    CREATE TRIGGER IF NOT EXISTS semantic_skip_deleted AFTER DELETE ON semantic_chunk
    BEGIN
        DELETE FROM semantic_skip WHERE chunk_id=old.id;
    END;
";

macro_rules! versioned_count_triggers_sql {
    () => {
        "
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_chunk_deleted BEFORE DELETE ON semantic_chunk
    BEGIN
        DELETE FROM semantic_vector WHERE chunk_id=old.id;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_vector_inserted AFTER INSERT ON semantic_vector
        WHEN typeof(new.vector)='blob' AND length(new.vector)>=16
         AND EXISTS(
             SELECT 1 FROM semantic_chunk c
             JOIN item i ON i.id=c.document_id
             JOIN document_state ds ON ds.id=c.document_id
             WHERE c.id=new.chunk_id
               AND i.availability IN ('local','provider_metadata_only')
         )
    BEGIN
        INSERT INTO semantic_vector_count(model, vectors, skipped) VALUES(new.model, 1, 0)
            ON CONFLICT(model) DO UPDATE SET vectors=vectors+1;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_vector_deleted AFTER DELETE ON semantic_vector
        WHEN typeof(old.vector)='blob' AND length(old.vector)>=16
         AND EXISTS(
             SELECT 1 FROM semantic_chunk c
             JOIN item i ON i.id=c.document_id
             JOIN document_state ds ON ds.id=c.document_id
             WHERE c.id=old.chunk_id
               AND i.availability IN ('local','provider_metadata_only')
         )
    BEGIN
        UPDATE semantic_vector_count SET vectors=max(0, vectors-1) WHERE model=old.model;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_vector_skipped_inserted AFTER INSERT ON semantic_vector
        WHEN new.vector IS NULL
         AND EXISTS(
             SELECT 1 FROM semantic_chunk c
             JOIN item i ON i.id=c.document_id
             JOIN document_state ds ON ds.id=c.document_id
             WHERE c.id=new.chunk_id
               AND i.availability IN ('local','provider_metadata_only')
         )
    BEGIN
        INSERT INTO semantic_vector_count(model, vectors, skipped) VALUES(new.model, 0, 1)
            ON CONFLICT(model) DO UPDATE SET skipped=skipped+1;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_vector_skipped_deleted AFTER DELETE ON semantic_vector
        WHEN old.vector IS NULL
         AND EXISTS(
             SELECT 1 FROM semantic_chunk c
             JOIN item i ON i.id=c.document_id
             JOIN document_state ds ON ds.id=c.document_id
             WHERE c.id=old.chunk_id
               AND i.availability IN ('local','provider_metadata_only')
         )
    BEGIN
        UPDATE semantic_vector_count SET skipped=max(0, skipped-1) WHERE model=old.model;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_vector_updated AFTER UPDATE OF vector ON semantic_vector
        WHEN (
            (typeof(old.vector)='blob' AND length(old.vector)>=16)
                != (typeof(new.vector)='blob' AND length(new.vector)>=16)
            OR (old.vector IS NULL) != (new.vector IS NULL)
        )
         AND EXISTS(
             SELECT 1 FROM semantic_chunk c
             JOIN item i ON i.id=c.document_id
             JOIN document_state ds ON ds.id=c.document_id
             WHERE c.id=new.chunk_id
               AND i.availability IN ('local','provider_metadata_only')
         )
    BEGIN
        INSERT INTO semantic_vector_count(model, vectors, skipped)
        VALUES(
            new.model,
            CASE WHEN typeof(new.vector)='blob' AND length(new.vector)>=16 THEN 1 ELSE 0 END,
            CASE WHEN new.vector IS NULL THEN 1 ELSE 0 END
        )
        ON CONFLICT(model) DO UPDATE SET
            vectors=max(0, vectors
                + (CASE WHEN typeof(new.vector)='blob' AND length(new.vector)>=16 THEN 1 ELSE 0 END)
                - (CASE WHEN typeof(old.vector)='blob' AND length(old.vector)>=16 THEN 1 ELSE 0 END)),
            skipped=max(0, skipped
                + (CASE WHEN new.vector IS NULL THEN 1 ELSE 0 END)
                - (CASE WHEN old.vector IS NULL THEN 1 ELSE 0 END));
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_item_availability_left AFTER UPDATE OF availability ON item
        WHEN old.availability IN ('local','provider_metadata_only')
         AND new.availability NOT IN ('local','provider_metadata_only')
         AND EXISTS(SELECT 1 FROM document_state WHERE id=old.id)
         AND EXISTS(SELECT 1 FROM semantic_chunk WHERE document_id=old.id)
    BEGIN
        UPDATE semantic_vector_count
        SET vectors=max(0, vectors - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND typeof(v.vector)='blob' AND length(v.vector)>=16
            ), 0)),
            skipped=max(0, skipped - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND v.vector IS NULL
            ), 0))
        WHERE model IN (
            SELECT DISTINCT v.model FROM semantic_chunk c
            JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
            WHERE c.document_id=old.id
        );
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_item_availability_entered AFTER UPDATE OF availability ON item
        WHEN old.availability NOT IN ('local','provider_metadata_only')
         AND new.availability IN ('local','provider_metadata_only')
         AND EXISTS(SELECT 1 FROM document_state WHERE id=new.id)
         AND EXISTS(SELECT 1 FROM semantic_chunk WHERE document_id=new.id)
    BEGIN
        INSERT INTO semantic_vector_count(model, vectors, skipped)
        SELECT model, vecs, skips FROM (
            SELECT v.model AS model,
                   coalesce(sum(CASE WHEN typeof(v.vector)='blob' AND length(v.vector)>=16 THEN 1 ELSE 0 END), 0) AS vecs,
                   coalesce(sum(CASE WHEN v.vector IS NULL THEN 1 ELSE 0 END), 0) AS skips
            FROM semantic_chunk c
            JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
            WHERE c.document_id=new.id
            GROUP BY v.model
        ) WHERE vecs > 0 OR skips > 0
        ON CONFLICT(model) DO UPDATE SET
            vectors=vectors + excluded.vectors,
            skipped=skipped + excluded.skipped;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_item_deleted BEFORE DELETE ON item
        WHEN old.availability IN ('local','provider_metadata_only')
         AND EXISTS(SELECT 1 FROM document_state WHERE id=old.id)
         AND EXISTS(SELECT 1 FROM semantic_chunk WHERE document_id=old.id)
    BEGIN
        UPDATE semantic_vector_count
        SET vectors=max(0, vectors - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND typeof(v.vector)='blob' AND length(v.vector)>=16
            ), 0)),
            skipped=max(0, skipped - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND v.vector IS NULL
            ), 0))
        WHERE model IN (
            SELECT DISTINCT v.model FROM semantic_chunk c
            JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
            WHERE c.document_id=old.id
        );
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_doc_state_inserted AFTER INSERT ON document_state
        WHEN EXISTS(SELECT 1 FROM item WHERE id=new.id AND availability IN ('local','provider_metadata_only'))
         AND EXISTS(SELECT 1 FROM semantic_chunk WHERE document_id=new.id)
    BEGIN
        INSERT INTO semantic_vector_count(model, vectors, skipped)
        SELECT model, vecs, skips FROM (
            SELECT v.model AS model,
                   coalesce(sum(CASE WHEN typeof(v.vector)='blob' AND length(v.vector)>=16 THEN 1 ELSE 0 END), 0) AS vecs,
                   coalesce(sum(CASE WHEN v.vector IS NULL THEN 1 ELSE 0 END), 0) AS skips
            FROM semantic_chunk c
            JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
            WHERE c.document_id=new.id
            GROUP BY v.model
        ) WHERE vecs > 0 OR skips > 0
        ON CONFLICT(model) DO UPDATE SET
            vectors=vectors + excluded.vectors,
            skipped=skipped + excluded.skipped;
    END;
    CREATE TRIGGER IF NOT EXISTS semantic_versioned_doc_state_deleted BEFORE DELETE ON document_state
        WHEN EXISTS(SELECT 1 FROM item WHERE id=old.id AND availability IN ('local','provider_metadata_only'))
         AND EXISTS(SELECT 1 FROM semantic_chunk WHERE document_id=old.id)
    BEGIN
        UPDATE semantic_vector_count
        SET vectors=max(0, vectors - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND typeof(v.vector)='blob' AND length(v.vector)>=16
            ), 0)),
            skipped=max(0, skipped - coalesce((
                SELECT count(*) FROM semantic_chunk c
                JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
                WHERE c.document_id=old.id AND v.model=semantic_vector_count.model
                  AND v.vector IS NULL
            ), 0))
        WHERE model IN (
            SELECT DISTINCT v.model FROM semantic_chunk c
            JOIN semantic_vector v INDEXED BY semantic_vector_chunk ON v.chunk_id=c.id
            WHERE c.document_id=old.id
        );
    END;
"
    };
}

const VERSIONED_COUNT_TRIGGERS: &str = versioned_count_triggers_sql!();

// Additive to the legacy helper slot. The versioned store allows upgrades
// without changing the legacy vectors or stranding them on rollback.
pub(super) const VERSIONED_SCHEMA: &str = concat!(
    "
    CREATE TABLE IF NOT EXISTS semantic_vector(
        model TEXT NOT NULL, chunk_id INTEGER NOT NULL,
        vector BLOB, PRIMARY KEY(model,chunk_id)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS semantic_vector_chunk ON semantic_vector(chunk_id);
    CREATE TABLE IF NOT EXISTS semantic_vector_count(
        model TEXT PRIMARY KEY,
        vectors INTEGER NOT NULL CHECK(vectors>=0),
        skipped INTEGER NOT NULL DEFAULT 0 CHECK(skipped>=0)
    ) WITHOUT ROWID;",
    versioned_count_triggers_sql!()
);

/// Returns `true` when `path` belongs to a natural-language document category
/// eligible for semantic chunking & vector embedding. Source code
/// (`CODE_EXTENSIONS`) and structured/log text (`.log`, `.csv`, `.tsv`) remain
/// lexical-only (FTS5) even when `ContentFilter::enable_code` is enabled.
pub(crate) fn is_semantic_eligible_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    if LEXICAL_ONLY_TEXT_EXTENSIONS.contains(&lower.as_str())
        || crate::CODE_EXTENSIONS.contains(&lower.as_str())
    {
        return false;
    }
    DocumentKind::for_path(path).is_some()
}

fn has_live_vector_count_schema(conn: &Connection) -> Result<bool> {
    let has_skipped: bool = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('semantic_vector_count') WHERE name='skipped')",
        )?
        .query_row([], |r| r.get(0))?;
    if !has_skipped {
        return Ok(false);
    }
    Ok(conn
        .prepare_cached(
            "SELECT count(*)=11 FROM sqlite_schema
             WHERE type='trigger' AND name IN (
                 'semantic_versioned_chunk_deleted',
                 'semantic_versioned_vector_inserted',
                 'semantic_versioned_vector_deleted',
                 'semantic_versioned_vector_skipped_inserted',
                 'semantic_versioned_vector_skipped_deleted',
                 'semantic_versioned_vector_updated',
                 'semantic_versioned_item_availability_left',
                 'semantic_versioned_item_availability_entered',
                 'semantic_versioned_item_deleted',
                 'semantic_versioned_doc_state_inserted',
                 'semantic_versioned_doc_state_deleted'
             )",
        )?
        .query_row([], |r| r.get(0))?)
}

fn ensure_vector_count_schema(conn: &Connection) -> Result<()> {
    if !has_gemma_store(conn)? || has_live_vector_count_schema(conn)? {
        return Ok(());
    }
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let db = tx.as_deref().unwrap_or(conn);
    let has_table: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='semantic_vector_count')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        db.execute_batch(
            "CREATE TABLE semantic_vector_count(
                 model TEXT PRIMARY KEY,
                 vectors INTEGER NOT NULL CHECK(vectors>=0),
                 skipped INTEGER NOT NULL DEFAULT 0 CHECK(skipped>=0)
             ) WITHOUT ROWID;",
        )?;
    } else {
        let has_skipped: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('semantic_vector_count') WHERE name='skipped')",
            [],
            |r| r.get(0),
        )?;
        if !has_skipped {
            db.execute_batch(
                "ALTER TABLE semantic_vector_count ADD COLUMN skipped INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
    }
    db.execute_batch(
        "DROP TRIGGER IF EXISTS semantic_versioned_chunk_deleted;
         DROP TRIGGER IF EXISTS semantic_versioned_vector_inserted;
         DROP TRIGGER IF EXISTS semantic_versioned_vector_deleted;
         DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_inserted;
         DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_deleted;
         DROP TRIGGER IF EXISTS semantic_versioned_vector_updated;
         DROP TRIGGER IF EXISTS semantic_versioned_item_availability_left;
         DROP TRIGGER IF EXISTS semantic_versioned_item_availability_entered;
         DROP TRIGGER IF EXISTS semantic_versioned_item_deleted;
         DROP TRIGGER IF EXISTS semantic_versioned_doc_state_inserted;
         DROP TRIGGER IF EXISTS semantic_versioned_doc_state_deleted;",
    )?;
    db.execute_batch(VERSIONED_COUNT_TRIGGERS)?;
    db.execute("DELETE FROM semantic_vector_count", [])?;
    db.execute(
        "INSERT INTO semantic_vector_count(model, vectors, skipped)
         SELECT v.model,
                coalesce(sum(CASE WHEN typeof(v.vector)='blob' AND length(v.vector)>=16 THEN 1 ELSE 0 END), 0),
                coalesce(sum(CASE WHEN v.vector IS NULL THEN 1 ELSE 0 END), 0)
         FROM semantic_vector v
         JOIN semantic_chunk c ON c.id=v.chunk_id
         JOIN item i ON i.id=c.document_id
         JOIN document_state ds ON ds.id=c.document_id
         WHERE i.availability IN ('local','provider_metadata_only')
         GROUP BY v.model",
        [],
    )?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(())
}

fn item_has_path_column(conn: &Connection) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM pragma_table_info('item') WHERE name='path')")?
        .query_row([], |r| r.get(0))?)
}

fn has_eligible_documents_without_store(conn: &Connection) -> Result<bool> {
    if !item_has_path_column(conn)? {
        return Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM document JOIN item USING(id) WHERE availability IN ('local','provider_metadata_only'))",
            [],
            |row| row.get(0),
        )?);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT i.path FROM document JOIN item i USING(id) WHERE i.availability IN ('local','provider_metadata_only')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_pending_unprepared_document(conn: &Connection) -> Result<bool> {
    if !item_has_path_column(conn)? {
        return Ok(conn
            .prepare_cached(
                "SELECT EXISTS(
                    SELECT 1 FROM semantic_document p JOIN item i ON i.id=p.document_id
                    JOIN document_state ds ON ds.id=p.document_id
                    WHERE p.prepared=0 AND i.availability IN ('local','provider_metadata_only')
                )",
            )?
            .query_row([], |r| r.get(0))?);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT i.path FROM semantic_document p
         JOIN item i ON i.id=p.document_id
         JOIN document_state ds ON ds.id=p.document_id
         WHERE p.prepared=0 AND i.availability IN ('local','provider_metadata_only')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_model_counts(conn: &Connection, model_id: &str, dims: usize) -> Result<(i64, i64)> {
    if has_live_vector_count_schema(conn)? {
        // O(1) point lookup on PRIMARY KEY(model); triggers keep vectors & skipped
        // synchronized with live ('local'|'provider_metadata_only' + document_state) rows.
        let counts: Option<(i64, i64)> = conn
            .prepare_cached("SELECT vectors, skipped FROM semantic_vector_count WHERE model=?1")?
            .query_row([model_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        return Ok(counts.unwrap_or((0, 0)));
    }

    // Legacy read-only catalog before open_write installs `skipped` + live triggers:
    // keep large legacy databases O(1) by reading `semantic_vector_count.vectors` directly
    // (subtracting any unverified items via `item_unverified`), while falling back to the
    // exact scan only for tiny legacy fixtures (<= 1024 vectors).
    let raw_vectors = model_count(conn, model_id)?;
    if raw_vectors > LEGACY_COUNT_FALLBACK_THRESHOLD {
        let has_unverified: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM item WHERE availability='unverified')")?
            .query_row([], |r| r.get(0))?;
        let unverified = if has_unverified {
            conn.prepare_cached(
                "SELECT count(*)
                 FROM item i
                 JOIN semantic_chunk c ON c.document_id=i.id
                 JOIN semantic_vector v INDEXED BY semantic_vector_chunk
                   ON v.chunk_id=c.id AND v.model=?1
                 WHERE i.availability='unverified'
                   AND typeof(v.vector)='blob' AND length(v.vector) IN (?2/2,?2)",
            )?
            .query_row(params![model_id, vector_bytes(dims)], |r| {
                r.get::<_, i64>(0)
            })?
        } else {
            0
        };
        return Ok(((raw_vectors - unverified).max(0), 0));
    }
    if raw_vectors == 0 {
        let any_row: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM semantic_vector WHERE model=?1 LIMIT 1)")?
            .query_row([model_id], |r| r.get(0))?;
        if !any_row {
            return Ok((0, 0));
        }
    }

    Ok(conn
        .prepare_cached(&format!(
            "SELECT count(*) FILTER (WHERE {GEMMA_VECTOR}), count(*) FILTER (WHERE v.vector IS NULL) {GEMMA_LIVE}"
        ))?
        .query_row(params![model_id, vector_bytes(dims)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?)
}

#[derive(serde::Serialize)]
pub struct GemmaCoverage {
    pub documents_enabled: bool,
    pub embedded_chunks: i64,
    pub skipped_chunks: i64,
    pub pending: bool,
    pub limited: bool,
    pub chunk_limit: i64,
}

impl GemmaCoverage {
    pub fn searchable(&self) -> bool {
        self.documents_enabled && self.embedded_chunks > 0
    }
}

pub fn gemma_coverage(conn: &Connection) -> Result<GemmaCoverage> {
    local_openai_coverage(conn, gemma::ID, gemma::DIMENSIONS)
}

pub fn local_openai_coverage(
    conn: &Connection,
    model_id: &str,
    dims: usize,
) -> Result<GemmaCoverage> {
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let coverage = read_model_coverage(tx.as_deref().unwrap_or(conn), model_id, dims)?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(coverage)
}

fn read_model_coverage(conn: &Connection, model_id: &str, dims: usize) -> Result<GemmaCoverage> {
    let mut coverage = GemmaCoverage {
        documents_enabled: documents_enabled(conn)?,
        embedded_chunks: 0,
        skipped_chunks: 0,
        pending: false,
        limited: false,
        chunk_limit: vector_limit(dims as i64),
    };
    if !coverage.documents_enabled {
        return Ok(coverage);
    }
    // Provider documents are created only within explicit content roots and
    // pruned on scope changes, just like the rest of the document store.
    if !has_gemma_store(conn)? {
        coverage.pending = has_eligible_documents_without_store(conn)?;
        return Ok(coverage);
    }
    (coverage.embedded_chunks, coverage.skipped_chunks) = read_model_counts(conn, model_id, dims)?;
    coverage.pending = model_pending(conn, model_id)?;
    coverage.limited = coverage.pending
        && coverage.chunk_limit > 0
        && model_count(conn, model_id)? >= coverage.chunk_limit;
    Ok(coverage)
}

fn parse_prefixed_model_dims(model_id: &str, prefix: &str) -> Option<usize> {
    let suffix = model_id.strip_prefix(prefix)?;
    let dims: usize = suffix.parse().ok()?;
    (8..=4096).contains(&dims).then_some(dims)
}

const LOCAL_OPENAI_STATUS_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

pub(crate) fn resolve_stored_local_openai_model(
    conn: &Connection,
    model_name: &str,
) -> Result<Option<(String, usize)>> {
    if crate::local_openai::sanitize_model_name(model_name).is_empty() {
        return Ok(None);
    }
    let prefix = canonical_model_prefix(model_name);
    let pending: Option<String> = conn
        .prepare_cached("SELECT value FROM info WHERE key='gemma_pending_model'")?
        .query_row([], |row| row.get(0))
        .optional()?;
    if let Some(model_id) = pending
        && let Some(dims) = parse_prefixed_model_dims(&model_id, &prefix)
    {
        return Ok(Some((model_id, dims)));
    }
    if !has_gemma_store(conn)? {
        return Ok(None);
    }
    // prefix always ends with '@' (0x40); upper bound swaps '@' -> 'A' (0x41)
    // for an exact B-tree range lookup on PRIMARY KEY(model, ...).
    let mut upper = prefix.clone();
    upper.pop();
    upper.push('A');
    let from_counts: Option<String> = conn
        .prepare_cached(
            "SELECT model FROM semantic_vector_count
             WHERE model >= ?1 AND model < ?2
             ORDER BY vectors DESC, model ASC LIMIT 1",
        )?
        .query_row(params![&prefix, &upper], |row| row.get(0))
        .optional()?;
    if let Some(model_id) = from_counts
        && let Some(dims) = parse_prefixed_model_dims(&model_id, &prefix)
    {
        return Ok(Some((model_id, dims)));
    }
    let from_vectors: Option<String> = conn
        .prepare_cached(
            "SELECT model FROM semantic_vector
             WHERE model >= ?1 AND model < ?2
             LIMIT 1",
        )?
        .query_row(params![&prefix, &upper], |row| row.get(0))
        .optional()?;
    if let Some(model_id) = from_vectors
        && let Some(dims) = parse_prefixed_model_dims(&model_id, &prefix)
    {
        return Ok(Some((model_id, dims)));
    }
    Ok(None)
}

pub(crate) fn resolve_local_openai_target(
    conn: &Connection,
    config: &LocalOpenAiConfig,
) -> Result<Option<(String, usize)>> {
    let model = config.model.trim();
    if model.is_empty() {
        return Ok(None);
    }
    if let Ok(worker) = LocalOpenAiWorker::new(config)
        && let Ok(live) = worker.probe_with_timeout(LOCAL_OPENAI_STATUS_PROBE_TIMEOUT)
    {
        return Ok(Some(live));
    }
    resolve_stored_local_openai_model(conn, model)
}

fn coverage_for_optional_target(
    conn: &Connection,
    target: Option<(String, usize)>,
) -> Result<(Option<String>, Option<usize>, GemmaCoverage)> {
    if let Some((model_id, dims)) = target {
        let coverage = local_openai_coverage(conn, &model_id, dims)?;
        return Ok((Some(model_id), Some(dims), coverage));
    }
    let docs_enabled = documents_enabled(conn)?;
    let pending = if !docs_enabled {
        false
    } else if !has_gemma_store(conn)? {
        has_eligible_documents_without_store(conn)?
    } else {
        let has_chunk = if item_has_path_column(conn)? {
            let mut stmt = conn.prepare_cached(
                "SELECT i.path FROM semantic_chunk c JOIN item i ON i.id=c.document_id
                 JOIN document_state ds ON ds.id=c.document_id
                 WHERE i.availability IN ('local','provider_metadata_only')",
            )?;
            let mut rows = stmt.query([])?;
            let mut found = false;
            while let Some(row) = rows.next()? {
                if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
                    found = true;
                    break;
                }
            }
            found
        } else {
            conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM semantic_chunk c JOIN item i ON i.id=c.document_id
                    JOIN document_state ds ON ds.id=c.document_id
                    WHERE i.availability IN ('local','provider_metadata_only')
                 )",
                [],
                |row| row.get(0),
            )?
        };
        has_chunk || has_pending_unprepared_document(conn)?
    };
    Ok((
        None,
        None,
        GemmaCoverage {
            documents_enabled: docs_enabled,
            embedded_chunks: 0,
            skipped_chunks: 0,
            pending,
            limited: false,
            chunk_limit: 0,
        },
    ))
}

/// Read-only stored coverage check for a local OpenAI embedding model without network probes.
pub fn local_openai_stored_coverage(conn: &Connection, model_name: &str) -> Result<GemmaCoverage> {
    let target = resolve_stored_local_openai_model(conn, model_name.trim())?;
    Ok(coverage_for_optional_target(conn, target)?.2)
}

pub(crate) fn local_openai_status_coverage(
    conn: &Connection,
    config: &LocalOpenAiConfig,
) -> Result<(Option<String>, Option<usize>, GemmaCoverage)> {
    let target = resolve_local_openai_target(conn, config)?;
    coverage_for_optional_target(conn, target)
}

pub(crate) fn has_gemma_store(conn: &Connection) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT count(*)=2 FROM sqlite_schema
         WHERE type='table' AND name IN ('semantic_vector','semantic_chunk')",
        )?
        .query_row([], |row| row.get(0))?)
}

fn model_searchable(conn: &Connection, model_id: &str, dims: usize) -> Result<bool> {
    read_snapshot(conn, |snapshot| {
        read_model_searchable(snapshot, model_id, dims)
    })
}

fn gemma_searchable(conn: &Connection) -> Result<bool> {
    model_searchable(conn, gemma::ID, gemma::DIMENSIONS)
}

fn read_model_searchable(conn: &Connection, model_id: &str, dims: usize) -> Result<bool> {
    if !documents_enabled(conn)? || !has_gemma_store(conn)? {
        return Ok(false);
    }
    if has_live_vector_count_schema(conn)? && model_count(conn, model_id)? == 0 {
        return Ok(false);
    }
    Ok(conn
        .prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 {GEMMA_LIVE} AND {GEMMA_VECTOR})"
        ))?
        .query_row(params![model_id, vector_bytes(dims)], |row| {
            row.get::<_, bool>(0)
        })?)
}

fn read_gemma_searchable(conn: &Connection) -> Result<bool> {
    read_model_searchable(conn, gemma::ID, gemma::DIMENSIONS)
}

fn vector_bytes(dims: usize) -> i64 {
    (dims * size_of::<f32>()) as i64
}

#[cfg(test)]
const GEMMA_VECTOR_BYTES: i64 = (gemma::DIMENSIONS * size_of::<f32>()) as i64;

const GEMMA_LIVE: &str = "FROM semantic_vector v JOIN semantic_chunk c ON c.id=v.chunk_id
    JOIN item i ON i.id=c.document_id JOIN document_state ds ON ds.id=c.document_id
    WHERE v.model=?1 AND i.availability IN ('local','provider_metadata_only')";
const GEMMA_VECTOR: &str = "typeof(v.vector)='blob' AND length(v.vector) IN (?2/2,?2)";
const GEMMA_MIN_COSINE: f32 = f32::MIN_POSITIVE;
const GEMMA_CORPUS_MIN_COSINE: f32 = 0.78;
const GEMMA_Z_THRESHOLD: f64 = 2.2;
const LOCAL_OPENAI_CORPUS_MIN_COSINE: f32 = 0.25;
const LOCAL_OPENAI_Z_THRESHOLD: f64 = 1.5;
const GEMMA_MIN_CHUNK_BYTES: usize = 24;

pub(crate) fn scope_state(conn: &Connection) -> Result<(Option<String>, bool)> {
    let saved: Option<String> = conn
        .query_row("SELECT value FROM info WHERE key='scope'", [], |row| {
            row.get(0)
        })
        .optional()?;
    let enabled = saved
        .as_deref()
        .map(serde_json::from_str::<crate::Scope>)
        .transpose()?
        .is_some_and(|scope| scope.documents);
    Ok((saved, enabled))
}

fn documents_enabled(conn: &Connection) -> Result<bool> {
    Ok(scope_state(conn)?.1)
}

const GEMMA_QUEUE: &str = "FROM semantic_chunk c JOIN item i ON i.id=c.document_id
    JOIN document_state ds ON ds.id=c.document_id WHERE i.availability IN ('local','provider_metadata_only') AND NOT EXISTS
       (SELECT 1 FROM semantic_vector v INDEXED BY semantic_vector_chunk WHERE v.model=?1 AND v.chunk_id=c.id)";

const GEMMA_QUEUE_FAST: &str = "FROM gemma_pending_chunk CROSS JOIN semantic_chunk c ON c.id=gemma_pending_chunk.chunk_id CROSS JOIN item i ON i.id=c.document_id CROSS JOIN document_state ds ON ds.id=c.document_id WHERE i.availability IN ('local','provider_metadata_only')";

fn has_model_pending_queue(conn: &Connection, model_id: &str) -> Result<bool> {
    let tables: bool = conn
        .prepare_cached(
            "SELECT count(*)=2 FROM sqlite_schema
             WHERE type='table' AND name IN ('gemma_pending_chunk','semantic_vector')",
        )?
        .query_row([], |row| row.get(0))?;
    if !tables {
        return Ok(false);
    }
    let model: Option<String> = conn
        .prepare_cached("SELECT value FROM info WHERE key='gemma_pending_model'")?
        .query_row([], |row| row.get(0))
        .optional()?;
    Ok(model.as_deref() == Some(model_id))
}

#[cfg(test)]
fn has_gemma_pending_queue(conn: &Connection) -> Result<bool> {
    has_model_pending_queue(conn, gemma::ID)
}

/// Preserve an already-active `openai-local:` or built-in Gemma pending queue on
/// generic writer opens (`watch`/`content`), initializing Gemma when absent or stale.
pub(crate) fn ensure_active_pending_queue(conn: &Connection) -> Result<()> {
    if !has_gemma_store(conn)? {
        return Ok(());
    }
    ensure_vector_count_schema(conn)?;
    let tables: bool = conn
        .prepare_cached(
            "SELECT count(*)=2 FROM sqlite_schema
             WHERE type='table' AND name IN ('gemma_pending_chunk','semantic_vector')",
        )?
        .query_row([], |row| row.get(0))?;
    if tables {
        let model: Option<String> = conn
            .prepare_cached("SELECT value FROM info WHERE key='gemma_pending_model'")?
            .query_row([], |row| row.get(0))
            .optional()?;
        if model
            .as_deref()
            .is_some_and(|m| m == gemma::ID || m.starts_with("openai-local:"))
        {
            return Ok(());
        }
    }
    ensure_model_queue(conn, gemma::ID)
}

pub(crate) fn ensure_model_queue(conn: &Connection, model_id: &str) -> Result<()> {
    if !has_gemma_store(conn)? {
        return Ok(());
    }
    ensure_vector_count_schema(conn)?;
    if has_model_pending_queue(conn, model_id)? {
        return Ok(());
    }
    let model_sql = model_id.replace('\'', "''");
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS gemma_pending_chunk(chunk_id INTEGER PRIMARY KEY);
         DROP TRIGGER IF EXISTS gemma_pending_chunk_inserted;
         CREATE TRIGGER gemma_pending_chunk_inserted AFTER INSERT ON semantic_chunk
         BEGIN
             INSERT OR IGNORE INTO gemma_pending_chunk(chunk_id)
             SELECT new.id WHERE NOT EXISTS(
                 SELECT 1 FROM semantic_vector WHERE model='{model_sql}' AND chunk_id=new.id
             );
         END;
         DROP TRIGGER IF EXISTS gemma_pending_chunk_deleted;
         CREATE TRIGGER gemma_pending_chunk_deleted AFTER DELETE ON semantic_chunk
         BEGIN
             DELETE FROM gemma_pending_chunk WHERE chunk_id=old.id;
         END;
         DROP TRIGGER IF EXISTS gemma_pending_vector_inserted;
         CREATE TRIGGER gemma_pending_vector_inserted AFTER INSERT ON semantic_vector
             WHEN new.model='{model_sql}'
         BEGIN
             DELETE FROM gemma_pending_chunk WHERE chunk_id=new.chunk_id;
         END;
         DROP TRIGGER IF EXISTS gemma_pending_vector_deleted;
         CREATE TRIGGER gemma_pending_vector_deleted AFTER DELETE ON semantic_vector
             WHEN old.model='{model_sql}'
         BEGIN
             INSERT OR IGNORE INTO gemma_pending_chunk(chunk_id)
             SELECT old.chunk_id WHERE EXISTS(
                 SELECT 1 FROM semantic_chunk WHERE id=old.chunk_id
             );
         END;"
    );
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let db = tx.as_deref().unwrap_or(conn);
    db.execute_batch(&ddl)?;
    db.execute("DELETE FROM gemma_pending_chunk", [])?;
    db.execute(
        "INSERT OR IGNORE INTO gemma_pending_chunk(chunk_id)
         SELECT c.id FROM semantic_chunk c
         WHERE NOT EXISTS (
             SELECT 1 FROM semantic_vector v INDEXED BY semantic_vector_chunk
             WHERE v.model=?1 AND v.chunk_id=c.id
         )",
        [model_id],
    )?;
    db.execute(
        "INSERT OR REPLACE INTO info(key,value) VALUES('gemma_pending_model',?1)",
        [model_id],
    )?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(())
}

pub(crate) fn ensure_gemma_queue(conn: &Connection) -> Result<()> {
    ensure_model_queue(conn, gemma::ID)
}

fn gemma_queue_fetch_sql(fast: bool) -> String {
    if fast {
        format!(
            "WITH next AS (SELECT c.id,c.document_id,c.start_byte,c.end_byte,i.mtime,i.path {GEMMA_QUEUE_FAST} AND gemma_pending_chunk.chunk_id>?1 ORDER BY i.mtime DESC,c.id LIMIT ?2)
             SELECT n.id, CAST(substr(CAST(d.body AS BLOB),n.start_byte+1,n.end_byte-n.start_byte) AS TEXT), n.path
             FROM next n JOIN document d ON d.id=n.document_id ORDER BY n.mtime DESC,n.id"
        )
    } else {
        format!(
            "WITH next AS (SELECT c.id,c.document_id,c.start_byte,c.end_byte,i.mtime,i.path {GEMMA_QUEUE} AND c.id>?2 ORDER BY i.mtime DESC,c.id LIMIT ?3)
             SELECT n.id, CAST(substr(CAST(d.body AS BLOB),n.start_byte+1,n.end_byte-n.start_byte) AS TEXT), n.path
             FROM next n JOIN document d ON d.id=n.document_id ORDER BY n.mtime DESC,n.id"
        )
    }
}

fn model_pending(conn: &Connection, model_id: &str) -> Result<bool> {
    let has_path = item_has_path_column(conn)?;
    let has_chunk = if has_model_pending_queue(conn, model_id)? {
        if has_path {
            let mut stmt = conn.prepare_cached(&format!("SELECT i.path {GEMMA_QUEUE_FAST}"))?;
            let mut rows = stmt.query([])?;
            let mut found = false;
            while let Some(row) = rows.next()? {
                if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
                    found = true;
                    break;
                }
            }
            found
        } else {
            conn.prepare_cached(&format!("SELECT EXISTS(SELECT 1 {GEMMA_QUEUE_FAST})"))?
                .query_row([], |row| row.get(0))?
        }
    } else if has_path {
        let mut stmt = conn.prepare_cached(&format!("SELECT i.path {GEMMA_QUEUE}"))?;
        let mut rows = stmt.query([model_id])?;
        let mut found = false;
        while let Some(row) = rows.next()? {
            if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
                found = true;
                break;
            }
        }
        found
    } else {
        conn.prepare_cached(&format!("SELECT EXISTS(SELECT 1 {GEMMA_QUEUE})"))?
            .query_row([model_id], |row| row.get(0))?
    };
    Ok(has_chunk || has_pending_unprepared_document(conn)?)
}

#[cfg(test)]
fn gemma_pending(conn: &Connection) -> Result<bool> {
    model_pending(conn, gemma::ID)
}

fn model_count(conn: &Connection, model_id: &str) -> Result<i64> {
    Ok(conn
        .prepare_cached(
            "SELECT coalesce((SELECT vectors FROM semantic_vector_count WHERE model=?1),0)",
        )?
        .query_row([model_id], |row| row.get(0))?)
}

pub(super) fn diagnose_model(
    conn: &Connection,
    document: i64,
    model_id: &str,
    dims: usize,
) -> Result<crate::diagnose::Reason> {
    use crate::diagnose::Reason;
    if !has_gemma_store(conn)? {
        return Ok(Reason::PendingGemma);
    }
    let (total, indexed, skipped, marked): (i64, i64, i64, i64) = conn
        .prepare_cached(&format!(
            "SELECT count(c.id),count(*) FILTER (WHERE {GEMMA_VECTOR}),
            count(v.chunk_id) FILTER (WHERE v.vector IS NULL),count(v.chunk_id)
         FROM semantic_chunk c LEFT JOIN semantic_vector v ON v.chunk_id=c.id AND v.model=?1
         WHERE c.document_id=?3"
        ))?
        .query_row(params![model_id, vector_bytes(dims), document], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
    if indexed > 0 {
        return Ok(Reason::Indexed);
    }
    if marked > skipped {
        return Ok(Reason::Unknown);
    }
    let prepared: Option<bool> = conn
        .prepare_cached("SELECT prepared FROM semantic_document WHERE document_id=?1")?
        .query_row([document], |r| r.get(0))
        .optional()?;
    if prepared == Some(true) && total == skipped {
        return Ok(Reason::GemmaSkipped);
    }
    let limit = vector_limit(dims as i64);
    if limit > 0 && model_count(conn, model_id)? >= limit {
        return Ok(Reason::GemmaLimited);
    }
    Ok(Reason::PendingGemma)
}

pub(super) fn diagnose_gemma(conn: &Connection, document: i64) -> Result<crate::diagnose::Reason> {
    diagnose_model(conn, document, gemma::ID, gemma::DIMENSIONS)
}

fn gemma_limit() -> i64 {
    vector_limit(gemma::DIMENSIONS as i64)
}

pub(crate) mod http_pool {
    use crate::model::Unencodable;
    use anyhow::{Context, Result, ensure};
    use std::{
        io,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    pub(crate) trait HttpStream: Sized {
        fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
        fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
        fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize>;
        fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize>;
    }

    pub(crate) struct HttpPool<S> {
        idle: Mutex<Vec<S>>,
        max_idle: usize,
    }

    impl<S> HttpPool<S> {
        pub(crate) const fn new(max_idle: usize) -> Self {
            Self {
                idle: Mutex::new(Vec::new()),
                max_idle,
            }
        }

        pub(crate) fn pop(&self) -> Option<S> {
            self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop()
        }

        pub(crate) fn put(&self, stream: S) {
            let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() < self.max_idle {
                guard.push(stream);
            }
        }

        pub(crate) fn clear(&self) {
            self.idle.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }

        #[cfg(test)]
        pub(crate) fn idle_len(&self) -> usize {
            self.idle.lock().unwrap_or_else(|e| e.into_inner()).len()
        }
    }

    pub(crate) struct ResponseLimits {
        pub(crate) label: &'static str,
        pub(crate) max_headers: usize,
        pub(crate) max_body: usize,
        pub(crate) max_chunk_line: usize,
        pub(crate) max_trailers: usize,
        pub(crate) reject_redirects: bool,
    }

    enum AttemptError {
        RetryableStale(anyhow::Error),
        Fatal(anyhow::Error),
    }

    impl From<anyhow::Error> for AttemptError {
        fn from(err: anyhow::Error) -> Self {
            Self::Fatal(err)
        }
    }

    fn is_stale_io_error(err: &io::Error) -> bool {
        matches!(
            err.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                // macOS/Darwin returns ENOTCONN (os error 57) when writing to a
                // pooled Unix/TCP socket whose peer already closed the connection.
                | io::ErrorKind::NotConnected
        )
    }

    fn remaining(deadline: Instant, label: &str) -> io::Result<Duration> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{label} request deadline elapsed"),
            ))
        } else {
            Ok(left)
        }
    }

    fn read_chunk<S: HttpStream>(
        stream: &mut S,
        buf: &mut [u8],
        deadline: Instant,
        label: &str,
    ) -> io::Result<usize> {
        loop {
            // macOS rejects socket options with EINVAL once the peer has hung up;
            // buffered reply bytes and EOF remain readable without blocking.
            match stream.set_read_timeout(Some(remaining(deadline, label)?)) {
                Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
                result => result?,
            }
            match stream.read_raw(buf) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }

    fn write_all_deadline<S: HttpStream>(
        stream: &mut S,
        mut data: &[u8],
        deadline: Instant,
        label: &str,
    ) -> io::Result<()> {
        while !data.is_empty() {
            match stream.set_write_timeout(Some(remaining(deadline, label)?)) {
                Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
                result => result?,
            }
            match stream.write_raw(data) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        format!("failed to write request to {label} endpoint"),
                    ));
                }
                Ok(n) => data = &data[n..],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    pub(crate) fn send_request<S: HttpStream>(
        pool: &HttpPool<S>,
        connect: impl Fn(Instant) -> Result<S>,
        request_bytes: &[u8],
        deadline: Instant,
        limits: &ResponseLimits,
    ) -> Result<(u16, Vec<u8>)> {
        if let Some(mut pooled) = pool.pop() {
            match send_once(&mut pooled, request_bytes, deadline, limits, true) {
                Ok((status, body, keep_alive)) => {
                    if keep_alive {
                        pool.put(pooled);
                    }
                    return Ok((status, body));
                }
                Err(AttemptError::RetryableStale(_)) => {
                    drop(pooled);
                }
                Err(AttemptError::Fatal(err)) => return Err(err),
            }
        }
        let mut fresh = connect(deadline)?;
        match send_once(&mut fresh, request_bytes, deadline, limits, false) {
            Ok((status, body, keep_alive)) => {
                if keep_alive {
                    pool.put(fresh);
                }
                Ok((status, body))
            }
            Err(AttemptError::RetryableStale(err) | AttemptError::Fatal(err)) => Err(err),
        }
    }

    fn send_once<S: HttpStream>(
        stream: &mut S,
        request_bytes: &[u8],
        deadline: Instant,
        limits: &ResponseLimits,
        from_pool: bool,
    ) -> std::result::Result<(u16, Vec<u8>, bool), AttemptError> {
        if let Err(err) = write_all_deadline(stream, request_bytes, deadline, limits.label) {
            if from_pool && is_stale_io_error(&err) {
                return Err(AttemptError::RetryableStale(err.into()));
            }
            return Err(AttemptError::Fatal(err.into()));
        }
        read_http_response(stream, deadline, limits, from_pool)
    }

    fn read_http_response<S: HttpStream>(
        stream: &mut S,
        deadline: Instant,
        limits: &ResponseLimits,
        from_pool: bool,
    ) -> std::result::Result<(u16, Vec<u8>, bool), AttemptError> {
        let label = limits.label;
        let mut raw = Vec::new();
        let mut scratch = [0_u8; 8192];
        let mut allow_stale_retry = from_pool;
        for interim_count in 0..=4 {
            let header_end = loop {
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                if raw.len() >= limits.max_headers {
                    return Err(AttemptError::Fatal(anyhow::anyhow!(
                        "{label} response headers exceeded limit"
                    )));
                }
                let n = match read_chunk(stream, &mut scratch, deadline, label) {
                    Ok(n) => n,
                    Err(err) => {
                        if allow_stale_retry && raw.is_empty() && is_stale_io_error(&err) {
                            return Err(AttemptError::RetryableStale(err.into()));
                        }
                        return Err(AttemptError::Fatal(err.into()));
                    }
                };
                if n == 0 {
                    let err = io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("unexpected EOF while reading {label} headers"),
                    );
                    if allow_stale_retry && raw.is_empty() {
                        return Err(AttemptError::RetryableStale(err.into()));
                    }
                    return Err(AttemptError::Fatal(err.into()));
                }
                raw.extend_from_slice(&scratch[..n]);
            };

            let header_str = std::str::from_utf8(&raw[..header_end])
                .with_context(|| format!("{label} response headers are not valid UTF-8"))?;
            let mut lines = header_str.split("\r\n");
            let status_line = lines
                .next()
                .with_context(|| format!("missing HTTP status line from {label} endpoint"))?;
            let mut status_parts = status_line.split_whitespace();
            let version = status_parts.next().unwrap_or_default();
            let is_http_11 = version == "HTTP/1.1";
            let is_http_10 = version == "HTTP/1.0";
            if !is_http_11 && !is_http_10 {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "unsupported HTTP version '{version}' from {label} endpoint"
                )));
            }
            let status: u16 = status_parts
                .next()
                .with_context(|| format!("missing HTTP status code from {label} endpoint"))?
                .parse()
                .with_context(|| format!("invalid HTTP status code from {label} endpoint"))?;
            if limits.reject_redirects && (300..=399).contains(&status) {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "{label} endpoint returned HTTP {status} redirect; redirects are rejected"
                )));
            }

            let mut is_chunked = false;
            let mut content_length: Option<usize> = None;
            let mut conn_close = false;
            let mut conn_keep_alive = false;
            for line in lines {
                let Some((name, value)) = line.split_once(':') else {
                    continue;
                };
                let name = name.trim();
                let value = value.trim();
                if name.eq_ignore_ascii_case("transfer-encoding") {
                    for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                        if token.eq_ignore_ascii_case("chunked") {
                            is_chunked = true;
                        } else if !token.eq_ignore_ascii_case("identity") {
                            return Err(AttemptError::Fatal(anyhow::anyhow!(
                                "unsupported Transfer-Encoding '{token}' from {label} endpoint"
                            )));
                        }
                    }
                } else if name.eq_ignore_ascii_case("content-length") {
                    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(AttemptError::Fatal(anyhow::anyhow!(
                            "invalid Content-Length header '{value}'"
                        )));
                    }
                    let parsed: usize = value.parse().context("Content-Length overflow")?;
                    if let Some(prev) = content_length
                        && prev != parsed
                    {
                        return Err(AttemptError::Fatal(anyhow::anyhow!(
                            "conflicting Content-Length headers"
                        )));
                    }
                    content_length = Some(parsed);
                } else if name.eq_ignore_ascii_case("connection") {
                    for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                        if token.eq_ignore_ascii_case("close") {
                            conn_close = true;
                        } else if token.eq_ignore_ascii_case("keep-alive") {
                            conn_keep_alive = true;
                        }
                    }
                }
            }

            let rest = raw.split_off(header_end + 4);
            if status == 101 {
                return Ok((status, rest, false));
            }
            if (100..200).contains(&status) {
                if interim_count == 4 {
                    return Err(AttemptError::Fatal(anyhow::anyhow!(
                        "{label} sent too many interim 1xx responses"
                    )));
                }
                // After receiving an interim response block, the request was delivered
                // cleanly so never issue a duplicate stale retry on subsequent reads.
                allow_stale_retry = false;
                raw = rest;
                continue;
            }
            let (body, framing_reusable) = if is_chunked {
                let (body, clean_end) = read_chunked_body(stream, rest, deadline, limits)?;
                (body, clean_end && content_length.is_none())
            } else if let Some(expected) = content_length {
                let body = read_fixed_body(stream, rest, expected, deadline, limits)?;
                (body, true)
            } else if status == 204 || status == 304 {
                let clean = rest.is_empty();
                (rest, clean)
            } else {
                let body = read_eof_body(stream, rest, deadline, limits)?;
                (body, false)
            };

            let keep_alive =
                framing_reusable && !conn_close && (is_http_11 || (is_http_10 && conn_keep_alive));
            return Ok((status, body, keep_alive));
        }
        Err(AttemptError::Fatal(anyhow::anyhow!(
            "{label} sent too many interim 1xx responses"
        )))
    }

    fn read_fixed_body<S: HttpStream>(
        stream: &mut S,
        mut buf: Vec<u8>,
        expected: usize,
        deadline: Instant,
        limits: &ResponseLimits,
    ) -> Result<Vec<u8>> {
        let label = limits.label;
        ensure!(
            expected <= limits.max_body,
            "{label} response exceeded body cap"
        );
        ensure!(
            buf.len() <= expected,
            "{label} response body exceeded Content-Length"
        );
        let mut scratch = [0_u8; 8192];
        while buf.len() < expected {
            let want = (expected - buf.len()).min(scratch.len());
            let n = read_chunk(stream, &mut scratch[..want], deadline, label)?;
            ensure!(n > 0, "truncated {label} response body");
            buf.extend_from_slice(&scratch[..n]);
        }
        Ok(buf)
    }

    fn read_eof_body<S: HttpStream>(
        stream: &mut S,
        mut buf: Vec<u8>,
        deadline: Instant,
        limits: &ResponseLimits,
    ) -> Result<Vec<u8>> {
        let label = limits.label;
        ensure!(
            buf.len() <= limits.max_body,
            "{label} response exceeded body cap"
        );
        let mut scratch = [0_u8; 8192];
        loop {
            let n = read_chunk(stream, &mut scratch, deadline, label)?;
            if n == 0 {
                break;
            }
            ensure!(
                buf.len().saturating_add(n) <= limits.max_body,
                "{label} response exceeded body cap"
            );
            buf.extend_from_slice(&scratch[..n]);
        }
        Ok(buf)
    }

    fn read_chunked_body<S: HttpStream>(
        stream: &mut S,
        mut buf: Vec<u8>,
        deadline: Instant,
        limits: &ResponseLimits,
    ) -> Result<(Vec<u8>, bool)> {
        let label = limits.label;
        let mut cursor = 0usize;
        let mut decoded = Vec::new();
        let mut scratch = [0_u8; 8192];

        let read_more = |stream: &mut S, buf: &mut Vec<u8>, scratch: &mut [u8; 8192]| {
            let n = read_chunk(stream, scratch, deadline, label)?;
            if n > 0 {
                buf.extend_from_slice(&scratch[..n]);
            }
            Ok::<usize, anyhow::Error>(n)
        };

        loop {
            let line_end = loop {
                if let Some(rel) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                    break cursor + rel;
                }
                ensure!(
                    buf.len() - cursor <= limits.max_chunk_line,
                    "malformed chunked response size line"
                );
                let n = read_more(stream, &mut buf, &mut scratch)?;
                ensure!(n > 0, "unexpected EOF while reading chunk size");
            };
            let line = std::str::from_utf8(&buf[cursor..line_end])
                .context("chunk size line is not valid UTF-8")?;
            let hex = line.split(';').next().unwrap_or("").trim();
            ensure!(
                !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid chunked transfer size '{hex}'"
            );
            let size = usize::from_str_radix(hex, 16).context("chunk size overflow")?;
            cursor = line_end + 2;

            if size == 0 {
                let mut trailer_bytes = 0usize;
                loop {
                    let trailer_end = loop {
                        if let Some(rel) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                            break Some(cursor + rel);
                        }
                        ensure!(
                            trailer_bytes + (buf.len() - cursor) <= limits.max_trailers,
                            "chunked response trailers exceeded limit"
                        );
                        let n = read_more(stream, &mut buf, &mut scratch)?;
                        if n == 0 {
                            break None;
                        }
                    };
                    match trailer_end {
                        None => anyhow::bail!("truncated chunked response trailer"),
                        Some(end) if end == cursor => {
                            cursor = end + 2;
                            break;
                        }
                        Some(end) => {
                            trailer_bytes += (end - cursor) + 2;
                            ensure!(
                                trailer_bytes <= limits.max_trailers,
                                "chunked response trailers exceeded limit"
                            );
                            cursor = end + 2;
                        }
                    }
                }
                break;
            }

            ensure!(
                decoded.len().saturating_add(size) <= limits.max_body,
                "{label} chunked response exceeded body cap"
            );
            let need = size.checked_add(2).context("chunk size overflow")?;
            while buf.len() - cursor < need {
                let n = read_more(stream, &mut buf, &mut scratch)?;
                ensure!(n > 0, "truncated chunked response body");
            }
            decoded.extend_from_slice(&buf[cursor..cursor + size]);
            ensure!(
                &buf[cursor + size..cursor + size + 2] == b"\r\n",
                "missing CRLF after chunk payload"
            );
            cursor += need;

            if cursor >= 65_536 || cursor == buf.len() {
                buf.drain(..cursor);
                cursor = 0;
            }
        }

        Ok((decoded, cursor == buf.len()))
    }

    pub(crate) fn encode_passages_concurrent(
        texts: &[&str],
        max_batch: usize,
        max_batch_bytes: usize,
        max_concurrency: usize,
        encodable: impl Fn(&str) -> bool + Sync,
        embed_slice: impl Fn(&[&str]) -> Result<Vec<Vec<f32>>> + Sync,
    ) -> Result<Vec<Option<Vec<f32>>>> {
        let mut vectors = vec![None; texts.len()];
        let valid: Vec<usize> = (0..texts.len()).filter(|&i| encodable(texts[i])).collect();
        if valid.is_empty() {
            return Ok(vectors);
        }
        let mut groups: Vec<&[usize]> = Vec::new();
        let mut start = 0;
        while start < valid.len() {
            let mut end = start;
            let mut bytes = 0;
            while end < valid.len()
                && end - start < max_batch
                && (end == start || bytes + texts[valid[end]].len() <= max_batch_bytes)
            {
                bytes += texts[valid[end]].len();
                end += 1;
            }
            groups.push(&valid[start..end]);
            start = end;
        }
        let workers = groups.len().min(max_concurrency.max(1));
        if workers == 1 {
            for &group in &groups {
                let slice: Vec<&str> = group.iter().map(|&i| texts[i]).collect();
                for (&i, vector) in group.iter().zip(encode_bisect(&slice, &embed_slice)?) {
                    vectors[i] = vector;
                }
            }
            return Ok(vectors);
        }

        type GroupVectors = Vec<Option<Vec<f32>>>;
        let next = AtomicUsize::new(0);
        let first_error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let group_results: Mutex<Vec<Option<GroupVectors>>> = Mutex::new(vec![None; groups.len()]);
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        if first_error
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .is_some()
                        {
                            break;
                        }
                        let idx = next.fetch_add(1, Ordering::AcqRel);
                        if idx >= groups.len() {
                            break;
                        }
                        let group = groups[idx];
                        let slice: Vec<&str> = group.iter().map(|&i| texts[i]).collect();
                        match encode_bisect(&slice, &embed_slice) {
                            Ok(encoded) => {
                                group_results.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                    Some(encoded);
                            }
                            Err(err) => {
                                let mut latch =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if latch.is_none() {
                                    *latch = Some(err);
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });
        if let Some(err) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return Err(err);
        }
        for (group, encoded) in groups.into_iter().zip(
            group_results
                .into_inner()
                .unwrap_or_else(|e| e.into_inner()),
        ) {
            if let Some(encoded) = encoded {
                for (&i, vector) in group.iter().zip(encoded) {
                    vectors[i] = vector;
                }
            }
        }
        Ok(vectors)
    }

    fn encode_bisect(
        texts: &[&str],
        embed_slice: &(impl Fn(&[&str]) -> Result<Vec<Vec<f32>>> + Sync),
    ) -> Result<Vec<Option<Vec<f32>>>> {
        match embed_slice(texts) {
            Err(error) if error.is::<Unencodable>() && texts.len() == 1 => Ok(vec![None]),
            Err(error) if error.is::<Unencodable>() => {
                let mid = texts.len() / 2;
                let mut vectors = encode_bisect(&texts[..mid], embed_slice)?;
                vectors.extend(encode_bisect(&texts[mid..], embed_slice)?);
                Ok(vectors)
            }
            Ok(vectors) => Ok(vectors.into_iter().map(Some).collect()),
            Err(error) => Err(error),
        }
    }

    #[cfg(test)]
    mod stale_retry_tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FakeStream {
            fail_write_not_connected: bool,
            reply: Vec<u8>,
            cursor: usize,
        }

        impl HttpStream for FakeStream {
            fn set_read_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
                Ok(())
            }
            fn set_write_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
                Ok(())
            }
            fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let rem = &self.reply[self.cursor..];
                let n = rem.len().min(buf.len());
                buf[..n].copy_from_slice(&rem[..n]);
                self.cursor += n;
                Ok(n)
            }
            fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.fail_write_not_connected {
                    return Err(io::Error::from(io::ErrorKind::NotConnected));
                }
                Ok(buf.len())
            }
        }

        #[test]
        fn send_request_retries_fresh_socket_on_darwin_not_connected() {
            let pool = HttpPool::new(2);
            pool.put(FakeStream {
                fail_write_not_connected: true,
                reply: Vec::new(),
                cursor: 0,
            });
            let connects = AtomicUsize::new(0);
            let limits = ResponseLimits {
                label: "test",
                max_headers: 4096,
                max_body: 4096,
                max_chunk_line: 128,
                max_trailers: 128,
                reject_redirects: true,
            };
            let (status, body) = send_request(
                &pool,
                |_| {
                    connects.fetch_add(1, Ordering::SeqCst);
                    Ok(FakeStream {
                        fail_write_not_connected: false,
                        reply: b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
                        cursor: 0,
                    })
                },
                b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n",
                Instant::now() + Duration::from_secs(5),
                &limits,
            )
            .expect("pooled ENOTCONN must retry on a fresh connection");
            assert_eq!(status, 200);
            assert_eq!(body, b"ok");
            assert_eq!(connects.load(Ordering::SeqCst), 1);
        }
    }
}

trait PassageEncoder {
    fn encode_passage(&mut self, text: &str) -> Result<Vec<f32>>;

    /// Passages handed to one `encode_passages` call between stop checks.
    fn batch_size(&self) -> usize {
        1
    }

    /// `None` marks an unencodable passage; `Err` is a hard runtime failure.
    fn encode_passages(&mut self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
        texts
            .iter()
            .map(|text| match self.encode_passage(text) {
                Ok(vector) => Ok(Some(vector)),
                Err(error) if error.is::<Unencodable>() => Ok(None),
                Err(error) => Err(error),
            })
            .collect()
    }
}

impl PassageEncoder for gemma::GemmaWorker {
    fn encode_passage(&mut self, text: &str) -> Result<Vec<f32>> {
        self.encode(Role::Passage, text)
    }

    fn batch_size(&self) -> usize {
        gemma::PASSAGE_BATCH * gemma::PARALLEL_SLOTS
    }

    fn encode_passages(&mut self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
        gemma::GemmaWorker::encode_passages(self, texts)
    }
}

impl PassageEncoder for LocalOpenAiWorker {
    fn encode_passage(&mut self, text: &str) -> Result<Vec<f32>> {
        LocalOpenAiWorker::encode_passage(self, text)
    }

    fn batch_size(&self) -> usize {
        crate::local_openai::PASSAGE_BATCH * crate::local_openai::PARALLEL_SLOTS
    }

    fn encode_passages(&mut self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
        LocalOpenAiWorker::encode_passages(self, texts)
    }
}

fn embed_model_batch(
    conn: &mut Connection,
    model_id: &str,
    dims: usize,
    encoder: &mut impl PassageEncoder,
    max: usize,
    initial_scope: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<(EmbedBatch, bool)> {
    let (batch, yielded, _) =
        embed_model_batch_with_progress(conn, model_id, dims, encoder, max, initial_scope, stop)?;
    Ok((batch, yielded))
}

fn embed_model_batch_with_progress(
    conn: &mut Connection,
    model_id: &str,
    dims: usize,
    encoder: &mut impl PassageEncoder,
    max: usize,
    initial_scope: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<(EmbedBatch, bool, bool)> {
    let (scope_now, enabled) = scope_state(conn)?;
    if !enabled || initial_scope.is_some_and(|expected| scope_now.as_deref() != Some(expected)) {
        return Ok((EmbedBatch::default(), true, false));
    }
    let limit = vector_limit(dims as i64);
    if model_count(conn, model_id)? >= limit || !model_pending(conn, model_id)? {
        return Ok((EmbedBatch::default(), false, false));
    }
    let max = max.clamp(1, MAX_BATCH);
    let mut items = Vec::with_capacity(max);
    let mut prepared = 0;
    let mut cleaned_stale = false;
    let mut after = 0_i64;
    let extra_budget = max.max(32);
    let fast_queue = has_model_pending_queue(conn, model_id)?;
    let fetch_sql = gemma_queue_fetch_sql(fast_queue);
    while items.len() < max {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok((EmbedBatch::default(), true, prepared > 0 || cleaned_stale));
        }
        let (scope_now, enabled) = scope_state(conn)?;
        if !enabled || initial_scope.is_some_and(|expected| scope_now.as_deref() != Some(expected))
        {
            return Ok((EmbedBatch::default(), true, prepared > 0 || cleaned_stale));
        }
        let remaining = (max - items.len()) as i64;
        let mut stmt = conn.prepare_cached(&fetch_sql)?;
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        };
        let rows = if fast_queue {
            stmt.query_map(params![after, remaining], map_row)?
        } else {
            stmt.query_map(params![model_id, after, remaining], map_row)?
        };
        // A short fetch drains the queue, so later chunks come from newly
        // prepared documents whose AUTOINCREMENT ids exceed every fetched id.
        let mut fetched = 0;
        let mut stale_lexical_chunks = Vec::new();
        for row in rows {
            let (id, text, path) = row?;
            after = after.max(id);
            fetched += 1;
            if !is_semantic_eligible_path(Path::new(&path)) {
                stale_lexical_chunks.push(id);
                continue;
            }
            items.push((id, text));
        }
        drop(stmt);
        if !stale_lexical_chunks.is_empty() {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut del = tx.prepare_cached("DELETE FROM semantic_chunk WHERE id=?1")?;
            for id in stale_lexical_chunks {
                del.execute([id])?;
            }
            drop(del);
            tx.commit()?;
            cleaned_stale = true;
        }
        if fetched == 0 {
            if prepared >= extra_budget || !prepare_next_document(conn, true)? {
                break;
            }
            prepared += 1;
        }
    }
    if items.is_empty() {
        let (scope_now, enabled) = scope_state(conn)?;
        let scope_mismatch =
            initial_scope.is_some_and(|expected| scope_now.as_deref() != Some(expected));
        let has_more = enabled
            && !scope_mismatch
            && model_count(conn, model_id)? < limit
            && model_pending(conn, model_id)?;
        return Ok((
            EmbedBatch {
                has_more,
                ..EmbedBatch::default()
            },
            !enabled || scope_mismatch,
            prepared > 0 || cleaned_stale,
        ));
    }

    let remaining_cap = (limit - model_count(conn, model_id)?).max(0) as usize;
    let mut encoded = Vec::with_capacity(items.len());
    let mut valid_encoded = 0usize;
    let mut stopped = false;
    for group in items.chunks(encoder.batch_size().max(1)) {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            stopped = true;
            break;
        }
        if valid_encoded >= remaining_cap {
            break;
        }
        let texts: Vec<&str> = group.iter().map(|(_, text)| text.as_str()).collect();
        let vectors = encoder
            .encode_passages(&texts)
            .context("compute next semantic document chunk")?;
        ensure!(
            vectors.len() == group.len(),
            "embedding encoder returned a mismatched passage batch"
        );
        for ((id, _), vector) in group.iter().zip(vectors) {
            if let Some(ref values) = vector {
                ensure!(
                    values.len() == dims,
                    "embedding encoder returned {} dimensions, expected {dims}",
                    values.len()
                );
            }
            valid_encoded += usize::from(vector.is_some());
            encoded.push((*id, vector.map(|vector| pack(&vector))));
        }
    }

    let mut report = EmbedBatch::default();
    let mut scope_changed = false;
    if !encoded.is_empty() {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (scope_now, enabled) = scope_state(&tx)?;
        if !enabled || initial_scope.is_some_and(|expected| scope_now.as_deref() != Some(expected))
        {
            scope_changed = true;
        } else {
            let mut count = model_count(&tx, model_id)?;
            let mut insert = tx.prepare_cached(
                "INSERT OR IGNORE INTO semantic_vector(model,chunk_id,vector)
                 SELECT ?1,c.id,?3 FROM semantic_chunk c JOIN item i ON i.id=c.document_id
                 JOIN document_state ds ON ds.id=c.document_id WHERE c.id=?2 AND i.availability IN ('local','provider_metadata_only')",
            )?;
            for (id, vector) in encoded {
                if vector.is_some() && count >= limit {
                    break;
                }
                let saved = insert.execute(params![model_id, id, vector])?;
                if vector.is_some() {
                    count += saved as i64;
                    report.new_embeddings += saved;
                } else {
                    report.skipped_chunks += saved;
                }
            }
            drop(insert);
            tx.commit()?;
        }
    }
    let (scope_now, enabled) = scope_state(conn)?;
    let scope_mismatch =
        initial_scope.is_some_and(|expected| scope_now.as_deref() != Some(expected));
    report.has_more = enabled
        && !scope_mismatch
        && model_count(conn, model_id)? < limit
        && model_pending(conn, model_id)?;
    let yielded = stopped || scope_changed || !enabled || scope_mismatch;
    Ok((report, yielded, prepared > 0 || cleaned_stale))
}

fn embed_gemma_batch(
    conn: &mut Connection,
    encoder: &mut impl PassageEncoder,
    max: usize,
    initial_scope: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<(EmbedBatch, bool)> {
    embed_model_batch(
        conn,
        gemma::ID,
        gemma::DIMENSIONS,
        encoder,
        max,
        initial_scope,
        stop,
    )
}

fn embed_gemma(conn: &mut Connection, model: &crate::GemmaModel, max: usize) -> Result<EmbedBatch> {
    ensure!(
        documents_enabled(conn)?,
        "Gemma requires explicit document indexing scope"
    );
    ensure_gemma_queue(conn)?;
    if model_count(conn, gemma::ID)? >= gemma_limit() || !model_pending(conn, gemma::ID)? {
        return Ok(EmbedBatch::default());
    }
    let mut encoder = model.start()?;
    Ok(embed_gemma_batch(conn, &mut encoder, max, None, None)?.0)
}

fn stream_model_with<E: PassageEncoder>(
    conn: &mut Connection,
    model_id: &str,
    dims: usize,
    max: usize,
    stop: &AtomicBool,
    connect: impl FnOnce() -> Result<E>,
    mut emit: impl FnMut(&EmbedBatch) -> Result<()>,
) -> Result<()> {
    let (initial_scope, enabled) = scope_state(conn)?;
    ensure!(
        enabled,
        "semantic indexing requires explicit document indexing scope"
    );
    ensure_model_queue(conn, model_id)?;
    let limit = vector_limit(dims as i64);
    if model_count(conn, model_id)? >= limit || !model_pending(conn, model_id)? {
        emit(&EmbedBatch::default())?;
        return Ok(());
    }
    let mut encoder = connect()?;
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let started = Instant::now();
        let (batch, yielded, prepared_docs) = embed_model_batch_with_progress(
            conn,
            model_id,
            dims,
            &mut encoder,
            max,
            initial_scope.as_deref(),
            Some(stop),
        )?;
        if yielded && batch.new_embeddings == 0 && batch.skipped_chunks == 0 {
            break;
        }
        let progressed = batch.new_embeddings + batch.skipped_chunks > 0 || prepared_docs;
        let done = !batch.has_more || !progressed || yielded;
        emit(&batch)?;
        if done {
            break;
        }
        crate::platform::pace_stream_batch(started.elapsed(), stop);
    }
    Ok(())
}

fn stream_gemma_with<E: PassageEncoder>(
    conn: &mut Connection,
    max: usize,
    stop: &AtomicBool,
    connect: impl FnOnce() -> Result<E>,
    emit: impl FnMut(&EmbedBatch) -> Result<()>,
) -> Result<()> {
    stream_model_with(conn, gemma::ID, gemma::DIMENSIONS, max, stop, connect, emit)
}

pub fn embed_local_openai(
    database: &Path,
    config: &LocalOpenAiConfig,
    max: usize,
) -> Result<usize> {
    Ok(embed_local_openai_batch(database, config, max)?.new_embeddings)
}

pub fn embed_local_openai_batch(
    database: &Path,
    config: &LocalOpenAiConfig,
    max: usize,
) -> Result<EmbedBatch> {
    let database = absolute(database)?;
    ensure!(
        crate::open_read(&database).and_then(|conn| documents_enabled(&conn))?,
        "local OpenAI embedding requires explicit document indexing scope"
    );
    let mut worker = LocalOpenAiWorker::new(config)?;
    let (model_id, dims) = worker.probe()?;
    let (mut conn, _lease) = open_write(&database, false)?;
    ensure_model_queue(&conn, &model_id)?;
    if model_count(&conn, &model_id)? >= vector_limit(dims as i64)
        || !model_pending(&conn, &model_id)?
    {
        return Ok(EmbedBatch::default());
    }
    Ok(embed_model_batch(&mut conn, &model_id, dims, &mut worker, max, None, None)?.0)
}

pub fn stream_local_openai(
    database: &Path,
    config: &LocalOpenAiConfig,
    max: usize,
    stop: &AtomicBool,
    emit: impl FnMut(&EmbedBatch) -> Result<()>,
) -> Result<()> {
    let database = absolute(database)?;
    ensure!(
        crate::open_read(&database).and_then(|conn| documents_enabled(&conn))?,
        "local OpenAI embedding requires explicit document indexing scope"
    );
    let worker = LocalOpenAiWorker::new(config)?;
    let (model_id, dims) = worker.probe()?;
    let (mut conn, _lease) = open_write(&database, false)?;
    let mut worker = Some(worker);
    stream_model_with(
        &mut conn,
        &model_id,
        dims,
        max,
        stop,
        || worker.take().context("local OpenAI worker already started"),
        emit,
    )
}

pub(super) enum LocalOpenAiImageBackend {
    None,
    Ready(gemma::GemmaWorker),
    LazyHome(Option<PathBuf>),
    #[cfg(test)]
    Fixture(Box<dyn FnMut() -> Vec<f32> + Send>),
}

impl LocalOpenAiImageBackend {
    fn ensure_started(&mut self) -> Result<bool> {
        if let Self::LazyHome(home) = self {
            let model = crate::GemmaModel::installed(home.as_deref())?;
            if !model.has_image_projector() {
                *self = Self::None;
                return Ok(false);
            }
            let started = model.start()?;
            *self = Self::Ready(started);
        }
        Ok(match self {
            Self::None | Self::LazyHome(_) => false,
            Self::Ready(_) => true,
            #[cfg(test)]
            Self::Fixture(_) => true,
        })
    }

    fn is_started(&self) -> bool {
        match self {
            Self::None | Self::LazyHome(_) => false,
            Self::Ready(_) => true,
            #[cfg(test)]
            Self::Fixture(_) => true,
        }
    }
}

pub(super) enum GemmaQuery {
    Worker(gemma::GemmaWorker),
    LocalOpenAi {
        worker: LocalOpenAiWorker,
        model_id: String,
        dims: usize,
        image_backend: LocalOpenAiImageBackend,
    },
    #[cfg(test)]
    Fixture(Box<dyn FnMut() -> Vec<f32> + Send>),
    #[cfg(test)]
    LocalOpenAiFixture {
        model_id: String,
        dims: usize,
        encode: Box<dyn FnMut() -> Vec<f32> + Send>,
        image_backend: LocalOpenAiImageBackend,
    },
}

impl GemmaQuery {
    pub fn encode(&mut self, text: &str) -> Result<Vec<f32>> {
        match self {
            Self::Worker(worker) => worker.encode(Role::Query, text),
            Self::LocalOpenAi { worker, .. } => worker.encode_query(text),
            #[cfg(test)]
            Self::Fixture(encode) => Ok(encode()),
            #[cfg(test)]
            Self::LocalOpenAiFixture { encode, .. } => Ok(encode()),
        }
    }
}

pub type SemanticSearchSession = GemmaSearchSession;

pub(crate) struct EncodedClipboardQuery {
    pub(crate) model_id: String,
    #[allow(dead_code)]
    pub(crate) dims: usize,
    pub(crate) vector: Vec<f32>,
    pub(crate) is_builtin_gemma: bool,
}

struct TextSearchState {
    conn: Connection,
    matrix: QuantizedMatrixCache<Paragraph>,
}

struct ImageSearchState {
    conn: Connection,
    images: crate::image_search::ImageCache,
    last_image_query: Option<(String, Vec<f32>)>,
}

#[cfg(test)]
pub(crate) struct TextStateTestLock<'a>(
    #[allow(dead_code)] std::sync::MutexGuard<'a, TextSearchState>,
);

pub struct GemmaSearchSession {
    worker: Mutex<GemmaQuery>,
    text_state: Mutex<TextSearchState>,
    /// Present when the Gemma image projector is installed: stored image
    /// vectors are blended into unified semantic results for built-in Gemma,
    /// and queried independently via `search_images` for Local OpenAI sessions.
    image_state: Mutex<Option<ImageSearchState>>,
    image_worker_ready: AtomicBool,
}

/// At most this share of a semantic result list comes from image vectors.
const IMAGE_BLEND_DIVISOR: usize = 4;

/// Insert image hits among document hits by score, keeping the document
/// order intact. Reserve slots for cross-modal image hits (capped to at most
/// the image share) so higher-scoring text hits do not squeeze them out.
fn blend_image_hits(hits: &mut Vec<Hit>, images: Vec<Hit>, limit: usize) {
    let mut deduped = Vec::new();
    for image in images {
        if !hits.iter().any(|hit| hit.path == image.path)
            && !deduped.iter().any(|hit: &Hit| hit.path == image.path)
        {
            deduped.push(image);
        }
    }
    let existing_images = hits
        .iter()
        .filter(|hit| hit.matched_by == "image_embedding")
        .count();
    let max_images = if limit == 0 {
        0
    } else {
        (limit / IMAGE_BLEND_DIVISOR).max(1).min(limit)
    };
    let reserved = deduped
        .len()
        .min(max_images.saturating_sub(existing_images));
    hits.truncate(limit.saturating_sub(reserved));
    for image in deduped {
        let score = image.score.unwrap_or(f64::MIN);
        let at = hits
            .iter()
            .position(|hit| hit.score.unwrap_or(f64::MIN) < score)
            .unwrap_or(hits.len());
        hits.insert(at, image);
    }
    hits.truncate(limit);
}

impl GemmaSearchSession {
    pub fn open(database: &Path, model: &crate::GemmaModel) -> Result<Self> {
        let text_conn = crate::open_read(database)?;
        let has_projector = model.has_image_projector();
        let can_search = |conn: &Connection| -> Result<bool> {
            Ok(gemma_searchable(conn)?
                || (has_projector && crate::image_search::has_vectors(conn)?))
        };
        ensure!(
            can_search(&text_conn)?,
            "no current Gemma embeddings: run lumen embed --gemma or image-index first"
        );
        let worker = model.start()?;
        ensure!(
            can_search(&text_conn)?,
            "Gemma document or image coverage changed while starting the runtime"
        );
        let image_state = if has_projector {
            Some(ImageSearchState {
                conn: crate::open_read(database)?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(GemmaQuery::Worker(worker)),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(has_projector),
        })
    }

    pub fn open_local_openai(
        database: &Path,
        config: &LocalOpenAiConfig,
        image_gemma: Option<&crate::GemmaModel>,
    ) -> Result<Self> {
        let text_conn = crate::open_read(database)?;
        let worker = LocalOpenAiWorker::new(config)?;
        let (model_id, dims) = worker.probe()?;
        let has_text = model_searchable(&text_conn, &model_id, dims)?;
        let has_projector = image_gemma.is_some_and(crate::GemmaModel::has_image_projector);
        let has_images = has_projector && crate::image_search::has_vectors(&text_conn)?;
        ensure!(
            has_text || has_images,
            "no current local OpenAI embeddings: run lumen embed --openai-url ... --openai-model ... first"
        );
        let image_backend = if has_images {
            let model = image_gemma.expect("image_gemma present when has_images");
            match model.start() {
                Ok(w) => LocalOpenAiImageBackend::Ready(w),
                Err(_) if has_text => LocalOpenAiImageBackend::None,
                Err(err) => return Err(err),
            }
        } else if has_projector {
            LocalOpenAiImageBackend::LazyHome(image_gemma.map(|m| m.home().to_path_buf()))
        } else {
            LocalOpenAiImageBackend::None
        };
        let image_ready = image_backend.is_started();
        let image_state = if !matches!(image_backend, LocalOpenAiImageBackend::None) {
            Some(ImageSearchState {
                conn: crate::open_read(database)?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(GemmaQuery::LocalOpenAi {
                worker,
                model_id,
                dims,
                image_backend,
            }),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(image_ready),
        })
    }

    /// Open a Local OpenAI text session while deferring built-in Gemma startup
    /// until `search_images` is explicitly called, avoiding cold-start overhead
    /// on pure text queries.
    pub fn open_local_openai_with_gemma_home(
        database: &Path,
        config: &LocalOpenAiConfig,
        gemma_home: Option<&Path>,
    ) -> Result<Self> {
        let text_conn = crate::open_read(database)?;
        let worker = LocalOpenAiWorker::new(config)?;
        let (model_id, dims) = worker.probe()?;
        let has_text = model_searchable(&text_conn, &model_id, dims)?;
        let has_projector =
            crate::GemmaModel::installed(gemma_home).is_ok_and(|m| m.has_image_projector());
        let has_images = has_projector && crate::image_search::has_vectors(&text_conn)?;
        ensure!(
            has_text || has_images,
            "no current local OpenAI embeddings: run lumen embed --openai-url ... --openai-model ... first"
        );
        let image_backend = if has_projector {
            LocalOpenAiImageBackend::LazyHome(gemma_home.map(Path::to_path_buf))
        } else {
            LocalOpenAiImageBackend::None
        };
        let image_state = if has_projector {
            Some(ImageSearchState {
                conn: crate::open_read(database)?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(GemmaQuery::LocalOpenAi {
                worker,
                model_id,
                dims,
                image_backend,
            }),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(false),
        })
    }

    /// Opens a built-in Gemma query session for clipboard semantic search even when `index.sqlite`
    /// has zero file text/image vectors (or does not exist yet).
    pub fn open_for_clipboard(database: Option<&Path>, model: &crate::GemmaModel) -> Result<Self> {
        let open_conn = || -> Result<Connection> {
            match database.filter(|p| p.exists()) {
                Some(path) => crate::open_read(path),
                None => Ok(Connection::open_in_memory()?),
            }
        };
        let text_conn = open_conn()?;
        let worker = model.start()?;
        let has_projector = model.has_image_projector();
        let image_state = if has_projector {
            Some(ImageSearchState {
                conn: open_conn()?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(GemmaQuery::Worker(worker)),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(has_projector),
        })
    }

    /// Opens a Local OpenAI query session for clipboard semantic search even when `index.sqlite`
    /// has zero file vectors (or does not exist yet), lazily wiring Gemma's text tower for image
    /// queries whenever `has_image_projector()` is true.
    pub fn open_local_openai_for_clipboard(
        database: Option<&Path>,
        config: &LocalOpenAiConfig,
        gemma_home: Option<&Path>,
    ) -> Result<Self> {
        let open_conn = || -> Result<Connection> {
            match database.filter(|p| p.exists()) {
                Some(path) => crate::open_read(path),
                None => Ok(Connection::open_in_memory()?),
            }
        };
        let text_conn = open_conn()?;
        let worker = LocalOpenAiWorker::new(config)?;
        let (model_id, dims) = worker.probe()?;
        let has_projector =
            crate::GemmaModel::installed(gemma_home).is_ok_and(|m| m.has_image_projector());
        let image_backend = if has_projector {
            LocalOpenAiImageBackend::LazyHome(gemma_home.map(Path::to_path_buf))
        } else {
            LocalOpenAiImageBackend::None
        };
        let image_state = if has_projector {
            Some(ImageSearchState {
                conn: open_conn()?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(GemmaQuery::LocalOpenAi {
                worker,
                model_id,
                dims,
                image_backend,
            }),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(false),
        })
    }

    #[cfg(test)]
    fn new_for_test(database: &Path, worker: GemmaQuery, with_images: bool) -> Result<Self> {
        let image_ready = with_images
            && match &worker {
                GemmaQuery::Worker(_) => true,
                GemmaQuery::LocalOpenAi { image_backend, .. }
                | GemmaQuery::LocalOpenAiFixture { image_backend, .. } => {
                    image_backend.is_started()
                }
                GemmaQuery::Fixture(_) => true,
            };
        let text_conn = crate::open_read(database)?;
        let image_state = if with_images {
            Some(ImageSearchState {
                conn: crate::open_read(database)?,
                images: Default::default(),
                last_image_query: None,
            })
        } else {
            None
        };
        Ok(Self {
            worker: Mutex::new(worker),
            text_state: Mutex::new(TextSearchState {
                conn: text_conn,
                matrix: QuantizedMatrixCache::default(),
            }),
            image_state: Mutex::new(image_state),
            image_worker_ready: AtomicBool::new(image_ready),
        })
    }

    #[cfg(test)]
    pub(crate) fn open_image_fixture_for_test(
        database: &Path,
        encode: impl FnMut() -> Vec<f32> + Send + 'static,
    ) -> Result<Self> {
        Self::new_for_test(database, GemmaQuery::Fixture(Box::new(encode)), true)
    }

    #[cfg(test)]
    pub(crate) fn open_local_openai_fixture_for_test(
        database: &Path,
        model_id: impl Into<String>,
        dims: usize,
        encode: impl FnMut() -> Vec<f32> + Send + 'static,
        image_encode: Option<Box<dyn FnMut() -> Vec<f32> + Send>>,
    ) -> Result<Self> {
        let with_images = image_encode.is_some();
        let image_backend = match image_encode {
            Some(f) => LocalOpenAiImageBackend::Fixture(f),
            None => LocalOpenAiImageBackend::None,
        };
        Self::new_for_test(
            database,
            GemmaQuery::LocalOpenAiFixture {
                model_id: model_id.into(),
                dims,
                encode: Box::new(encode),
                image_backend,
            },
            with_images,
        )
    }

    #[cfg(test)]
    pub(crate) fn lock_text_state_for_test(&self) -> TextStateTestLock<'_> {
        TextStateTestLock(
            self.text_state
                .lock()
                .unwrap_or_else(|err| err.into_inner()),
        )
    }

    pub fn release_cached_matrices(&self) -> bool {
        let mut released = {
            let mut text = self
                .text_state
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            text.matrix.clear()
        };
        {
            let mut img_guard = self
                .image_state
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if let Some(img) = img_guard.as_mut() {
                img.last_image_query = None;
                released |= img.images.clear();
            }
        }
        released
    }

    pub fn evict_idle(&self, max_idle: Duration) -> bool {
        let mut evicted = false;
        if let Ok(mut text) = self.text_state.try_lock() {
            evicted |= text.matrix.evict_if_idle(max_idle);
        }
        if let Ok(mut img_guard) = self.image_state.try_lock()
            && let Some(img) = img_guard.as_mut()
            && img.images.evict_if_idle(max_idle)
        {
            img.last_image_query = None;
            evicted = true;
        }
        evicted
    }

    pub fn cached_matrix_bytes(&self) -> usize {
        let text_bytes = self
            .text_state
            .try_lock()
            .map_or(0, |text| text.matrix.approx_bytes());
        let image_bytes = self.image_state.try_lock().map_or(0, |img| {
            img.as_ref().map_or(0, |state| state.images.approx_bytes())
        });
        text_bytes + image_bytes
    }

    pub fn is_images_warm(&self) -> bool {
        self.image_worker_ready.load(Ordering::Acquire)
            && self
                .image_state
                .try_lock()
                .is_ok_and(|guard| guard.as_ref().is_some_and(|img| img.images.is_loaded()))
    }

    /// Prewarm image retrieval (lazy built-in Gemma text worker if needed + image
    /// `QuantizedMatrixCache` from sidecar/SQLite) without loading or locking text paragraph vectors.
    pub fn warm_images(&self) -> Result<()> {
        let has_vectors = {
            let guard = self
                .image_state
                .lock()
                .map_err(|_| anyhow::anyhow!("image state lock poisoned"))?;
            let Some(img) = guard.as_ref() else {
                return Ok(());
            };
            crate::image_search::has_vectors(&img.conn)?
        };
        if !has_vectors {
            return Ok(());
        }

        let mut clear_last_query = false;
        let mut backend_unavailable = false;
        {
            let mut worker = self
                .worker
                .lock()
                .map_err(|_| anyhow::anyhow!("semantic worker lock poisoned"))?;
            if let GemmaQuery::LocalOpenAi { image_backend, .. } = &mut *worker {
                let was_started = image_backend.is_started();
                if !image_backend.ensure_started()? {
                    self.image_worker_ready.store(false, Ordering::Release);
                    clear_last_query = true;
                    backend_unavailable = true;
                } else {
                    self.image_worker_ready.store(true, Ordering::Release);
                    if !was_started {
                        clear_last_query = true;
                    }
                }
            }
        }

        let mut guard = self
            .image_state
            .lock()
            .map_err(|_| anyhow::anyhow!("image state lock poisoned"))?;
        let Some(img) = guard.as_mut() else {
            return Ok(());
        };
        if clear_last_query {
            img.last_image_query = None;
        }
        if backend_unavailable {
            return Ok(());
        }
        read_snapshot(&img.conn, |snapshot| {
            crate::image_search::warm_cache_in_snapshot(snapshot, &mut img.images)
        })
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || !crate::query_allows_semantic(query) {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 100);

        enum EncodedTextQuery {
            LocalOpenAi {
                model_id: String,
                dims: usize,
                vector: Vec<f32>,
            },
            Gemma(Vec<f32>),
        }

        // 1. Encode query under `worker` lock ONLY, then drop immediately before any matrix I/O.
        let encoded = {
            let mut worker = self
                .worker
                .lock()
                .map_err(|_| anyhow::anyhow!("semantic worker lock poisoned"))?;
            match &mut *worker {
                GemmaQuery::LocalOpenAi {
                    worker,
                    model_id,
                    dims,
                    ..
                } => {
                    let vector = match worker.encode_query(query) {
                        Ok(vector) => vector,
                        Err(error) if error.is::<Unencodable>() => return Ok(Vec::new()),
                        Err(error) => return Err(error),
                    };
                    ensure!(
                        vector.len() == *dims,
                        "local OpenAI query vector dimensions ({}) differ from expected ({dims})",
                        vector.len()
                    );
                    EncodedTextQuery::LocalOpenAi {
                        model_id: model_id.clone(),
                        dims: *dims,
                        vector,
                    }
                }
                other => {
                    let vector = match other.encode(query) {
                        Ok(vector) => vector,
                        Err(error) if error.is::<Unencodable>() => return Ok(Vec::new()),
                        Err(error) => return Err(error),
                    };
                    EncodedTextQuery::Gemma(vector)
                }
            }
        };

        match encoded {
            EncodedTextQuery::LocalOpenAi {
                model_id,
                dims,
                vector,
            } => {
                // Local OpenAI text search is strictly decoupled from Gemma image vectors.
                let mut hits = {
                    let mut text = self
                        .text_state
                        .lock()
                        .map_err(|_| anyhow::anyhow!("text state lock poisoned"))?;
                    let TextSearchState { conn, matrix } = &mut *text;
                    read_snapshot(conn, |snapshot| {
                        rank_model(snapshot, &model_id, dims, &vector, limit, matrix)
                    })?
                };
                hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                Ok(hits)
            }
            EncodedTextQuery::Gemma(vector) => {
                // 2. Rank text paragraphs under `text_state` lock, then drop before touching `image_state`.
                let mut hits = {
                    let mut text = self
                        .text_state
                        .lock()
                        .map_err(|_| anyhow::anyhow!("text state lock poisoned"))?;
                    let TextSearchState { conn, matrix } = &mut *text;
                    read_snapshot(conn, |snapshot| {
                        rank_gemma(snapshot, &vector, limit, matrix)
                    })?
                };

                // 3. Rank blended images under `image_state` lock without holding `text_state`.
                let image_hits = {
                    let mut img_guard = self
                        .image_state
                        .lock()
                        .map_err(|_| anyhow::anyhow!("image state lock poisoned"))?;
                    if let Some(img) = img_guard.as_mut() {
                        let cap = (limit / IMAGE_BLEND_DIVISOR).max(1);
                        Some(crate::image_search::rank_with_query(
                            &img.conn,
                            &mut img.images,
                            &vector,
                            cap,
                        )?)
                    } else {
                        None
                    }
                };
                if let Some(image_hits) = image_hits {
                    blend_image_hits(&mut hits, image_hits, limit);
                }
                hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                Ok(hits)
            }
        }
    }

    /// Non-blocking keystroke fast-path text search: returns `None` immediately when the text
    /// matrix is not yet loaded or when `worker` / `text_state` is currently busy on another thread.
    pub fn try_search_nonblocking(&self, query: &str, limit: usize) -> Option<Result<Vec<Hit>>> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || !crate::query_allows_semantic(query) {
            return Some(Ok(Vec::new()));
        }
        let limit = limit.clamp(1, 100);

        {
            let text = self.text_state.try_lock().ok()?;
            if !text.matrix.is_loaded() {
                return None;
            }
        }

        enum EncodedTextQuery {
            LocalOpenAi {
                model_id: String,
                dims: usize,
                vector: Vec<f32>,
            },
            Gemma(Vec<f32>),
        }

        let encoded = {
            let mut worker = self.worker.try_lock().ok()?;
            match &mut *worker {
                GemmaQuery::LocalOpenAi {
                    worker,
                    model_id,
                    dims,
                    ..
                } => {
                    let vector = match worker.encode_query(query) {
                        Ok(vector) => vector,
                        Err(error) if error.is::<Unencodable>() => return Some(Ok(Vec::new())),
                        Err(error) => return Some(Err(error)),
                    };
                    if vector.len() != *dims {
                        return Some(Err(anyhow::anyhow!(
                            "local OpenAI query vector dimensions ({}) differ from expected ({dims})",
                            vector.len()
                        )));
                    }
                    EncodedTextQuery::LocalOpenAi {
                        model_id: model_id.clone(),
                        dims: *dims,
                        vector,
                    }
                }
                other => match other.encode(query) {
                    Ok(vector) => EncodedTextQuery::Gemma(vector),
                    Err(error) if error.is::<Unencodable>() => return Some(Ok(Vec::new())),
                    Err(error) => return Some(Err(error)),
                },
            }
        };

        match encoded {
            EncodedTextQuery::LocalOpenAi {
                model_id,
                dims,
                vector,
            } => {
                let mut text = self.text_state.try_lock().ok()?;
                if !text.matrix.is_loaded() {
                    return None;
                }
                let TextSearchState { conn, matrix } = &mut *text;
                let res = read_snapshot(conn, |snapshot| {
                    rank_model(snapshot, &model_id, dims, &vector, limit, matrix)
                })
                .map(|mut hits| {
                    hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                    hits
                });
                Some(res)
            }
            EncodedTextQuery::Gemma(vector) => {
                let mut hits = {
                    let mut text = self.text_state.try_lock().ok()?;
                    if !text.matrix.is_loaded() {
                        return None;
                    }
                    let TextSearchState { conn, matrix } = &mut *text;
                    match read_snapshot(conn, |snapshot| {
                        rank_gemma(snapshot, &vector, limit, matrix)
                    }) {
                        Ok(hits) => hits,
                        Err(err) => return Some(Err(err)),
                    }
                };
                if let Ok(mut img_guard) = self.image_state.try_lock()
                    && let Some(img) = img_guard.as_mut()
                    && img.images.is_loaded()
                {
                    let cap = (limit / IMAGE_BLEND_DIVISOR).max(1);
                    if let Ok(image_hits) = crate::image_search::rank_with_query(
                        &img.conn,
                        &mut img.images,
                        &vector,
                        cap,
                    ) {
                        blend_image_hits(&mut hits, image_hits, limit);
                    }
                }
                hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                Some(Ok(hits))
            }
        }
    }

    pub fn search_images(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || !crate::query_allows_semantic(query) {
            return Ok(Vec::new());
        }
        let clamped_limit = limit.clamp(1, crate::image_search::MAX_IMAGE_RESULTS);
        let prompt = crate::image_search::image_query(query);

        // 1. Check 1-entry query vector cache under `image_state` lock (never touches `text_state`).
        {
            let mut guard = self
                .image_state
                .lock()
                .map_err(|_| anyhow::anyhow!("image state lock poisoned"))?;
            let Some(img) = guard.as_mut() else {
                return Ok(Vec::new());
            };
            if self.image_worker_ready.load(Ordering::Acquire)
                && let Some((cached_prompt, cached_vec)) = img.last_image_query.as_ref()
                && cached_prompt == prompt.as_ref()
            {
                let cached = cached_vec.clone();
                let mut hits = crate::image_search::rank_with_query(
                    &img.conn,
                    &mut img.images,
                    &cached,
                    clamped_limit,
                )?;
                hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                return Ok(hits);
            }
        }

        // 2. Cache miss -> drop `image_state` lock and encode under `worker` lock (~4 ms).
        let encoded = {
            let mut worker = self
                .worker
                .lock()
                .map_err(|_| anyhow::anyhow!("semantic worker lock poisoned"))?;
            match &mut *worker {
                GemmaQuery::LocalOpenAi { image_backend, .. } => {
                    // Image search always uses built-in Gemma 2 text tower, never external OpenAI vectors.
                    match image_backend.ensure_started() {
                        Ok(false) => {
                            self.image_worker_ready.store(false, Ordering::Release);
                            None
                        }
                        Err(error) => {
                            drop(worker);
                            self.clear_last_image_query();
                            return Err(error);
                        }
                        Ok(true) => {
                            self.image_worker_ready.store(true, Ordering::Release);
                            match image_backend {
                                LocalOpenAiImageBackend::None
                                | LocalOpenAiImageBackend::LazyHome(_) => {
                                    self.image_worker_ready.store(false, Ordering::Release);
                                    None
                                }
                                LocalOpenAiImageBackend::Ready(w) => {
                                    match w.encode(Role::Query, prompt.as_ref()) {
                                        Ok(vector) => Some(vector),
                                        Err(error) if error.is::<Unencodable>() => {
                                            return Ok(Vec::new());
                                        }
                                        Err(error) => {
                                            drop(worker);
                                            self.clear_last_image_query();
                                            return Err(error);
                                        }
                                    }
                                }
                                #[cfg(test)]
                                LocalOpenAiImageBackend::Fixture(encode) => Some(encode()),
                            }
                        }
                    }
                }
                other => match other.encode(prompt.as_ref()) {
                    Ok(vector) => Some(vector),
                    Err(error) if error.is::<Unencodable>() => return Ok(Vec::new()),
                    Err(error) => {
                        drop(worker);
                        self.clear_last_image_query();
                        return Err(error);
                    }
                },
            }
        };

        let Some(encoded) = encoded else {
            self.clear_last_image_query();
            return Ok(Vec::new());
        };

        // 3. Reacquire `image_state` lock to cache query vector and rank stored image vectors.
        let mut guard = self
            .image_state
            .lock()
            .map_err(|_| anyhow::anyhow!("image state lock poisoned"))?;
        let Some(img) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        let query_slice = &img
            .last_image_query
            .insert((prompt.into_owned(), encoded))
            .1;
        let mut hits = crate::image_search::rank_with_query(
            &img.conn,
            &mut img.images,
            query_slice,
            clamped_limit,
        )?;
        hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
        Ok(hits)
    }

    /// Non-blocking keystroke fast-path image search: returns `None` immediately when the image
    /// matrix/worker is cold or when `image_state` / `worker` is currently held by another thread,
    /// and never touches `text_state`.
    pub fn try_search_images_nonblocking(
        &self,
        query: &str,
        limit: usize,
    ) -> Option<Result<Vec<Hit>>> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || !crate::query_allows_semantic(query) {
            return Some(Ok(Vec::new()));
        }
        let clamped_limit = limit.clamp(1, crate::image_search::MAX_IMAGE_RESULTS);
        let prompt = crate::image_search::image_query(query);

        {
            let mut guard = self.image_state.try_lock().ok()?;
            let Some(img) = guard.as_mut() else {
                return Some(Ok(Vec::new()));
            };
            let worker_ready = self.image_worker_ready.load(Ordering::Acquire);
            if worker_ready
                && img.images.is_loaded()
                && let Some((cached_prompt, cached_vec)) = img.last_image_query.as_ref()
                && cached_prompt == prompt.as_ref()
            {
                let cached = cached_vec.clone();
                let res = crate::image_search::rank_with_query(
                    &img.conn,
                    &mut img.images,
                    &cached,
                    clamped_limit,
                )
                .map(|mut hits| {
                    hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
                    hits
                });
                return Some(res);
            }
            if !worker_ready || !img.images.is_loaded() {
                return None;
            }
        }

        let encoded = {
            let mut worker = self.worker.try_lock().ok()?;
            match &mut *worker {
                GemmaQuery::LocalOpenAi { image_backend, .. } => match image_backend {
                    LocalOpenAiImageBackend::None | LocalOpenAiImageBackend::LazyHome(_) => {
                        return None;
                    }
                    LocalOpenAiImageBackend::Ready(w) => {
                        match w.encode(Role::Query, prompt.as_ref()) {
                            Ok(vector) => vector,
                            Err(error) if error.is::<Unencodable>() => return Some(Ok(Vec::new())),
                            Err(error) => {
                                drop(worker);
                                self.clear_last_image_query();
                                return Some(Err(error));
                            }
                        }
                    }
                    #[cfg(test)]
                    LocalOpenAiImageBackend::Fixture(encode) => encode(),
                },
                other => match other.encode(prompt.as_ref()) {
                    Ok(vector) => vector,
                    Err(error) if error.is::<Unencodable>() => return Some(Ok(Vec::new())),
                    Err(error) => {
                        drop(worker);
                        self.clear_last_image_query();
                        return Some(Err(error));
                    }
                },
            }
        };

        let mut guard = self.image_state.try_lock().ok()?;
        let Some(img) = guard.as_mut() else {
            return Some(Ok(Vec::new()));
        };
        if !img.images.is_loaded() {
            return None;
        }
        let query_slice = &img
            .last_image_query
            .insert((prompt.into_owned(), encoded))
            .1;
        let res = crate::image_search::rank_with_query(
            &img.conn,
            &mut img.images,
            query_slice,
            clamped_limit,
        )
        .map(|mut hits| {
            hits.retain(|hit| !crate::external::is_external(Path::new(&hit.path)));
            hits
        });
        Some(res)
    }

    fn clear_last_image_query(&self) {
        if let Ok(mut guard) = self.image_state.lock()
            && let Some(img) = guard.as_mut()
        {
            img.last_image_query = None;
        }
    }

    /// Encode a clipboard text query under `worker` lock only (never touching document
    /// matrix locks).
    pub(crate) fn encode_clipboard_text_query(
        &self,
        query: &str,
    ) -> Result<Option<EncodedClipboardQuery>> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || !crate::query_allows_semantic(query) {
            return Ok(None);
        }
        let mut worker = self
            .worker
            .lock()
            .map_err(|_| anyhow::anyhow!("semantic worker lock poisoned"))?;
        match &mut *worker {
            GemmaQuery::LocalOpenAi {
                worker,
                model_id,
                dims,
                ..
            } => {
                let vector = match worker.encode_query(query) {
                    Ok(vector) => vector,
                    Err(error) if error.is::<Unencodable>() => return Ok(None),
                    Err(error) => return Err(error),
                };
                ensure!(
                    vector.len() == *dims,
                    "local OpenAI query vector dimensions ({}) differ from expected ({dims})",
                    vector.len()
                );
                Ok(Some(EncodedClipboardQuery {
                    model_id: model_id.clone(),
                    dims: *dims,
                    vector,
                    is_builtin_gemma: false,
                }))
            }
            GemmaQuery::Worker(worker) => {
                let vector = match worker.encode(Role::Query, query) {
                    Ok(vector) => vector,
                    Err(error) if error.is::<Unencodable>() => return Ok(None),
                    Err(error) => return Err(error),
                };
                let dims = vector.len();
                Ok(Some(EncodedClipboardQuery {
                    model_id: gemma::ID.to_owned(),
                    dims,
                    vector,
                    is_builtin_gemma: true,
                }))
            }
            #[cfg(test)]
            GemmaQuery::Fixture(encode) => {
                let vector = encode();
                let dims = vector.len();
                Ok(Some(EncodedClipboardQuery {
                    model_id: gemma::ID.to_owned(),
                    dims,
                    vector,
                    is_builtin_gemma: true,
                }))
            }
            #[cfg(test)]
            GemmaQuery::LocalOpenAiFixture {
                model_id,
                dims,
                encode,
                ..
            } => {
                let vector = encode();
                ensure!(
                    vector.len() == *dims,
                    "local OpenAI fixture query dims ({}) differ from expected ({dims})",
                    vector.len()
                );
                Ok(Some(EncodedClipboardQuery {
                    model_id: model_id.clone(),
                    dims: *dims,
                    vector,
                    is_builtin_gemma: false,
                }))
            }
        }
    }

    /// Encode a clipboard image query using the built-in Gemma text tower (never loads `mmproj`),
    /// applying single-Han visual expansion via `image_search::image_query`.
    pub(crate) fn encode_clipboard_image_query(&self, query: &str) -> Result<Option<Vec<f32>>> {
        let query = query.trim();
        if query.is_empty()
            || query.len() > 512
            || !(crate::query_allows_semantic(query)
                || lumen_domain::clipboard_search::contains_cjk(query))
        {
            return Ok(None);
        }
        let prompt = crate::image_search::image_query(query);
        let mut worker = self
            .worker
            .lock()
            .map_err(|_| anyhow::anyhow!("semantic worker lock poisoned"))?;
        match &mut *worker {
            GemmaQuery::LocalOpenAi { image_backend, .. } => {
                if !image_backend.ensure_started()? {
                    self.image_worker_ready.store(false, Ordering::Release);
                    return Ok(None);
                }
                self.image_worker_ready.store(true, Ordering::Release);
                match image_backend {
                    LocalOpenAiImageBackend::None | LocalOpenAiImageBackend::LazyHome(_) => {
                        self.image_worker_ready.store(false, Ordering::Release);
                        Ok(None)
                    }
                    LocalOpenAiImageBackend::Ready(w) => {
                        match w.encode(Role::Query, prompt.as_ref()) {
                            Ok(vector) => Ok(Some(vector)),
                            Err(error) if error.is::<Unencodable>() => Ok(None),
                            Err(error) => Err(error),
                        }
                    }
                    #[cfg(test)]
                    LocalOpenAiImageBackend::Fixture(encode) => Ok(Some(encode())),
                }
            }
            #[cfg(test)]
            GemmaQuery::LocalOpenAiFixture { image_backend, .. } => match image_backend {
                LocalOpenAiImageBackend::Fixture(encode) => Ok(Some(encode())),
                _ => Ok(None),
            },
            other => match other.encode(prompt.as_ref()) {
                Ok(vector) => Ok(Some(vector)),
                Err(error) if error.is::<Unencodable>() => Ok(None),
                Err(error) => Err(error),
            },
        }
    }
}

pub(super) fn clear_model(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "UPDATE semantic_chunk SET vector=NULL WHERE vector IS NOT NULL;
         UPDATE semantic_state SET model=NULL, dimensions=NULL;",
    )?;
    Ok(())
}

pub(super) fn installed(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='semantic_state')",
        [],
        |r| r.get(0),
    )
}

struct State {
    model: Option<String>,
    dimensions: Option<i64>,
    vectors: i64,
}

impl State {
    fn read(conn: &Connection) -> Result<Self> {
        Ok(conn.query_row(
            "SELECT model, dimensions, vectors FROM semantic_state WHERE singleton=1",
            [],
            |r| {
                Ok(Self {
                    model: r.get(0)?,
                    dimensions: r.get(1)?,
                    vectors: r.get(2)?,
                })
            },
        )?)
    }

    fn check_model(&self, desired: &str, expected: Option<&str>) -> Result<()> {
        ensure!(
            self.model.as_deref() == Some(desired) || self.model.as_deref() == expected,
            "semantic index changed while embedding; restart the batch"
        );
        Ok(())
    }

    fn full(&self) -> bool {
        self.dimensions
            .is_some_and(|dims| dims > 0 && self.vectors >= vector_limit(dims))
    }
}

pub(crate) fn vector_limit_for_memory(dimensions: i64, ram_bytes: u64) -> i64 {
    if dimensions <= 0 {
        return 0;
    }
    let budget = match crate::platform::memory_tier_for_bytes(ram_bytes) {
        crate::platform::MemoryTier::Low => {
            (ram_bytes / 128).clamp(LOW_RAM_MIN_TEXT_VECTOR_BYTES, LOW_RAM_MAX_TEXT_VECTOR_BYTES)
        }
        crate::platform::MemoryTier::Balanced => {
            (ram_bytes / 48).clamp(MIN_TEXT_VECTOR_BYTES, BALANCED_MAX_TEXT_VECTOR_BYTES)
        }
        crate::platform::MemoryTier::High => {
            (ram_bytes / 40).clamp(MIN_TEXT_VECTOR_BYTES, MAX_TEXT_VECTOR_BYTES)
        }
    };
    let bytes_per_vec = (quantized_row_bytes(dimensions as usize) as u64).max(16);
    (budget / bytes_per_vec) as i64
}

fn vector_limit(dimensions: i64) -> i64 {
    vector_limit_for_memory(dimensions, crate::platform::effective_memory_bytes())
}

pub(super) fn add_status(conn: &Connection, status: &mut serde_json::Value) -> Result<()> {
    let (documents, chunks, limit) = if installed(conn)? {
        let (dimensions, legacy_vectors) = conn
            .prepare_cached("SELECT dimensions, vectors FROM semantic_state WHERE singleton=1")?
            .query_row([], |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?.filter(|dims| *dims > 0),
                    r.get::<_, i64>(1)?,
                ))
            })
            .optional()?
            .unwrap_or((None, 0));
        if legacy_vectors == 0 {
            (0, 0, dimensions.map(vector_limit))
        } else {
            conn.query_row(
                "SELECT count(DISTINCT c.document_id), count(c.document_id)
                 FROM semantic_chunk c JOIN item i ON c.document_id=i.id
                 WHERE i.availability IN ('local','provider_metadata_only') AND c.vector IS NOT NULL",
                [],
                |r| {
                    let documents = r.get::<_, i64>(0)?;
                    let chunks = r.get::<_, i64>(1)?;
                    Ok((documents, chunks, dimensions.map(vector_limit)))
                },
            )?
        }
    } else {
        (0, 0, None)
    };
    status["embeddings"] = documents.into();
    status["embedded_chunks"] = chunks.into();
    status["embedding_chunk_limit"] = limit.into();
    status["memory_tier"] = crate::platform::memory_tier().as_str().into();
    status["gemma"] = serde_json::to_value(gemma_coverage(conn)?)?;
    Ok(())
}

pub fn embed(database: &Path, model: &Model, max: usize) -> Result<usize> {
    embed_with_backend(database, ModelBackend::Helper(model), max)
}

pub fn embed_with_backend(database: &Path, model: ModelBackend<'_>, max: usize) -> Result<usize> {
    Ok(embed_batch(database, model, max)?.new_embeddings)
}

#[derive(Default, serde::Serialize)]
pub struct EmbedBatch {
    pub new_embeddings: usize,
    pub skipped_chunks: usize,
    pub has_more: bool,
}

impl EmbedBatch {
    pub fn stream(
        database: &Path,
        model: ModelBackend<'_>,
        max: usize,
        stop: &AtomicBool,
        mut emit: impl FnMut(&Self) -> Result<()>,
    ) -> Result<()> {
        let database = absolute(database)?;
        match model {
            ModelBackend::Gemma(model) => {
                ensure!(
                    crate::open_read(&database).and_then(|conn| documents_enabled(&conn))?,
                    "Gemma requires explicit document indexing scope"
                );
                let (mut conn, _lease) = open_write(&database, false)?;
                stream_gemma_with(&mut conn, max, stop, || model.start(), &mut emit)
            }
            ModelBackend::LocalOpenAi(config) => {
                stream_local_openai(&database, config, max, stop, emit)
            }
            other => {
                let (mut conn, _lease) = open_write(&database, false)?;
                let mut encoder = other.connect()?;
                let signature = encoder.signature().to_owned();
                let initial_scope = scope_state(&conn)?.0;
                let mut expected = State::read(&conn)?.model;
                loop {
                    if stop.load(Ordering::Acquire) || scope_state(&conn)?.0 != initial_scope {
                        break;
                    }
                    let batch = embed_encoder_batch(
                        &mut conn,
                        &mut encoder,
                        &signature,
                        &mut expected,
                        max,
                    )?;
                    let done = !batch.has_more
                        || (batch.new_embeddings == 0 && batch.skipped_chunks == 0)
                        || stop.load(Ordering::Acquire)
                        || scope_state(&conn)?.0 != initial_scope;
                    emit(&batch)?;
                    if done {
                        break;
                    }
                }
                Ok(())
            }
        }
    }
}

pub fn embed_batch(database: &Path, model: ModelBackend<'_>, max: usize) -> Result<EmbedBatch> {
    if let ModelBackend::LocalOpenAi(config) = model {
        return embed_local_openai_batch(database, config, max);
    }
    if matches!(model, ModelBackend::Gemma(_)) {
        ensure!(
            crate::open_read(database).and_then(|conn| documents_enabled(&conn))?,
            "Gemma requires explicit document indexing scope"
        );
    }
    let (mut conn, _lease) = open_write(&absolute(database)?, false)?;
    if let ModelBackend::Gemma(model) = model {
        return embed_gemma(&mut conn, model, max);
    }
    let mut encoder = model.connect()?;
    let signature = encoder.signature().to_owned();
    let mut expected = State::read(&conn)?.model;
    embed_encoder_batch(&mut conn, &mut encoder, &signature, &mut expected, max)
}

fn embed_encoder_batch(
    conn: &mut Connection,
    encoder: &mut crate::model::Encoder<'_>,
    signature: &str,
    expected: &mut Option<String>,
    max: usize,
) -> Result<EmbedBatch> {
    let mut report = EmbedBatch::default();
    let mut prepared = 0;
    let mut attempted = 0;
    let mut unencodable = 0;
    let max = max.clamp(1, MAX_BATCH);
    let extra_budget = max.max(32);
    while attempted < max && unencodable < extra_budget {
        let state = State::read(conn)?;
        state.check_model(signature, expected.as_deref())?;
        let reuse = state.model.as_deref() == Some(signature);
        if reuse && state.full() {
            break;
        }
        let Some((id, text)) = next_chunk(conn, reuse, signature)? else {
            if prepared >= extra_budget || !prepare_next_document(conn, false)? {
                break;
            }
            prepared += 1;
            continue;
        };
        // Save each vector and unencodable input independently without
        // holding a SQLite writer lock while the model computes.
        let vector = match encoder.encode(Role::Passage, &text) {
            Ok(vector) => vector,
            Err(error) if error.is::<Unencodable>() => {
                report.skipped_chunks += save_skip(conn, id, signature, expected.as_deref())?;
                unencodable += 1;
                continue;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "compute next semantic chunk ({} saved in this batch)",
                        report.new_embeddings
                    )
                });
            }
        };
        attempted += 1;
        if save_vector(conn, id, &vector, signature, expected.as_deref())? {
            *expected = Some(signature.to_owned());
            report.new_embeddings += 1;
        }
    }
    let state = State::read(conn)?;
    state.check_model(signature, expected.as_deref())?;
    let reuse = state.model.as_deref() == Some(signature);
    if !(reuse && state.full()) {
        report.has_more = next_chunk(conn, reuse, signature)?.is_some()
            || has_pending_unprepared_legacy_document(conn)?;
    }
    Ok(report)
}

fn has_pending_unprepared_legacy_document(conn: &Connection) -> Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT i.path FROM semantic_document p JOIN item i ON i.id=p.document_id
         WHERE p.prepared=0 AND i.availability IN ('local','provider_metadata_only')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if is_semantic_eligible_path(Path::new(row.get_ref(0)?.as_str()?)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn next_chunk(conn: &Connection, reuse: bool, signature: &str) -> Result<Option<(i64, String)>> {
    const SELECT: &str = "SELECT c.id,
               CAST(substr(CAST(d.body AS BLOB), c.start_byte+1, c.end_byte-c.start_byte) AS TEXT),
               i.path
         FROM semantic_chunk c JOIN document d ON d.id=c.document_id JOIN item i ON i.id=d.id
         WHERE i.availability IN ('local','provider_metadata_only')
           AND NOT EXISTS(SELECT 1 FROM semantic_skip s WHERE s.chunk_id=c.id AND s.model=?1)";
    let vector = if reuse { " AND c.vector IS NULL" } else { "" };
    let sql = format!("{SELECT}{vector} ORDER BY c.id");
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query([signature])?;
    while let Some(row) = rows.next()? {
        if is_semantic_eligible_path(Path::new(row.get_ref(2)?.as_str()?)) {
            return Ok(Some((row.get(0)?, row.get(1)?)));
        }
    }
    Ok(None)
}

fn save_skip(
    conn: &mut Connection,
    id: i64,
    signature: &str,
    expected: Option<&str>,
) -> Result<usize> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state = State::read(&tx)?;
    state.check_model(signature, expected)?;
    let new = tx.execute(
        "INSERT INTO semantic_skip (chunk_id, model)
         SELECT c.id,?2 FROM semantic_chunk c JOIN item i ON i.id=c.document_id
         WHERE c.id=?1 AND i.availability IN ('local','provider_metadata_only') AND (c.vector IS NULL OR NOT ?3)
         ON CONFLICT(chunk_id) DO UPDATE SET model=excluded.model
         WHERE model<>excluded.model",
        params![id, signature, state.model.as_deref() == Some(signature)],
    )?;
    tx.commit()?;
    Ok(new)
}

const PREPARE_DOCUMENTS: i64 = 64;
const DOCUMENT_HEAD_GUARD_BYTES: usize = 128;

struct PrecomputedDoc {
    id: i64,
    stamp: Option<String>,
    body_len: i64,
    body_head: Vec<u8>,
    eligible: bool,
    ranges: Vec<Range<usize>>,
}

fn compute_chunk_ranges(body: &str, pages: &[crate::content::PageSpan]) -> Vec<Range<usize>> {
    if pages.is_empty() {
        chunk_ranges(body)
    } else {
        let ranges = pages
            .iter()
            .filter_map(|p| body.get(p.start..p.end).map(|text| (p.start, text)))
            .flat_map(|(start, text)| {
                chunk_ranges(text)
                    .into_iter()
                    .map(move |r| (r.start + start)..(r.end + start))
            })
            .collect();
        sample_ranges(ranges)
    }
}

fn load_pages_if_present(
    conn: &Connection,
    has_pages: bool,
    id: i64,
) -> rusqlite::Result<Vec<crate::content::PageSpan>> {
    if !has_pages {
        return Ok(Vec::new());
    }
    conn.prepare_cached(
        "SELECT page,start_byte,end_byte FROM pdf_page WHERE document_id=?1 ORDER BY page",
    )?
    .query_map([id], |r| {
        Ok(crate::content::PageSpan {
            number: r.get(0)?,
            start: r.get::<_, u32>(1)? as usize,
            end: r.get::<_, u32>(2)? as usize,
        })
    })?
    .collect::<rusqlite::Result<_>>()
}

/// Chunks the newest pending documents; one ordered scan prepares several,
/// computing chunk spans before taking the SQLite `Immediate` write lock.
fn prepare_next_document(conn: &mut Connection, require_stamp: bool) -> Result<bool> {
    let (has_state, has_pages, staged) = {
        let read_tx = conn
            .is_autocommit()
            .then(|| conn.unchecked_transaction())
            .transpose()?;
        let db = read_tx.as_deref().unwrap_or(conn);
        let has_state = crate::content::has_table(db, "document_state")?;
        if require_stamp && !has_state {
            if let Some(tx) = read_tx {
                tx.commit()?;
            }
            return Ok(false);
        }
        let has_pages = crate::content::has_table(db, "pdf_page")?;
        let raw_docs: Vec<(i64, String, Option<String>, String)> = if has_state {
            db.prepare_cached(
                "SELECT p.document_id, d.body, ds.stamp, i.path
                 FROM semantic_document p
                 JOIN item i ON i.id=p.document_id
                 JOIN document d ON d.id=p.document_id
                 LEFT JOIN document_state ds ON ds.id=p.document_id
                 WHERE p.prepared=0 AND i.availability IN ('local','provider_metadata_only')
                   AND (NOT ?1 OR ds.stamp IS NOT NULL)
                 ORDER BY i.mtime DESC,p.document_id LIMIT ?2",
            )?
            .query_map(params![require_stamp, PREPARE_DOCUMENTS], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        } else {
            db.prepare_cached(
                "SELECT p.document_id, d.body, NULL, i.path
                 FROM semantic_document p
                 JOIN item i ON i.id=p.document_id
                 JOIN document d ON d.id=p.document_id
                 WHERE p.prepared=0 AND i.availability IN ('local','provider_metadata_only')
                 ORDER BY i.mtime DESC,p.document_id LIMIT ?1",
            )?
            .query_map([PREPARE_DOCUMENTS], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        if raw_docs.is_empty() {
            if let Some(tx) = read_tx {
                tx.commit()?;
            }
            return Ok(false);
        }
        let mut staged = Vec::with_capacity(raw_docs.len());
        for (id, body, stamp, path) in raw_docs {
            let eligible = is_semantic_eligible_path(Path::new(&path));
            let pages = if eligible {
                load_pages_if_present(db, has_pages, id)?
            } else {
                Vec::new()
            };
            staged.push((id, body, stamp, eligible, pages));
        }
        if let Some(tx) = read_tx {
            tx.commit()?;
        }
        (has_state, has_pages, staged)
    };

    // Perform UTF-8 scanning and paragraph chunking outside any SQLite transaction.
    let precomputed: Vec<PrecomputedDoc> = staged
        .into_iter()
        .map(|(id, body, stamp, eligible, pages)| {
            let body_len = body.len() as i64;
            let body_head = body.as_bytes()[..body.len().min(DOCUMENT_HEAD_GUARD_BYTES)].to_vec();
            let ranges = if eligible {
                compute_chunk_ranges(&body, &pages)
            } else {
                Vec::new()
            };
            PrecomputedDoc {
                id,
                stamp,
                body_len,
                body_head,
                eligible,
                ranges,
            }
        })
        .collect();

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut prepared_any = false;
    for doc in &precomputed {
        prepared_any |=
            prepare_precomputed_document(&tx, doc, has_state, has_pages, require_stamp)?;
    }
    tx.commit()?;
    Ok(prepared_any)
}

fn prepare_precomputed_document(
    tx: &Connection,
    doc: &PrecomputedDoc,
    has_state: bool,
    has_pages: bool,
    require_stamp: bool,
) -> Result<bool> {
    let new = if has_state {
        tx.prepare_cached(
            "UPDATE semantic_document SET prepared=1 WHERE document_id=?1 AND prepared=0
             AND EXISTS(SELECT 1 FROM document d JOIN item i USING(id)
                        LEFT JOIN document_state ds ON ds.id=d.id
                        WHERE d.id=?1 AND ds.stamp IS ?2
                          AND length(CAST(d.body AS BLOB))=?3
                          AND substr(CAST(d.body AS BLOB), 1, 128)=?4
                          AND i.availability IN ('local','provider_metadata_only')
                          AND (NOT ?5 OR ds.stamp IS NOT NULL))",
        )?
        .execute(params![
            doc.id,
            doc.stamp.as_deref(),
            doc.body_len,
            doc.body_head.as_slice(),
            require_stamp
        ])?
    } else {
        tx.prepare_cached(
            "UPDATE semantic_document SET prepared=1 WHERE document_id=?1 AND prepared=0
             AND EXISTS(SELECT 1 FROM document d JOIN item i USING(id)
                        WHERE d.id=?1
                          AND length(CAST(d.body AS BLOB))=?2
                          AND substr(CAST(d.body AS BLOB), 1, 128)=?3
                          AND i.availability IN ('local','provider_metadata_only'))",
        )?
        .execute(params![doc.id, doc.body_len, doc.body_head.as_slice()])?
    };
    if new != 0 {
        insert_document_chunks(tx, doc.id, &doc.ranges)?;
        return Ok(true);
    }

    // Rare concurrent mutation guard: if the document is still pending (`prepared=0`)
    // and eligible but its stamp/body changed while precomputing, re-chunk from fresh DB state.
    let fresh_body: Option<String> = if has_state {
        tx.prepare_cached(
            "SELECT d.body FROM semantic_document p
             JOIN document d ON d.id=p.document_id
             JOIN item i ON i.id=d.id
             WHERE p.document_id=?1 AND p.prepared=0
               AND i.availability IN ('local','provider_metadata_only')
               AND (NOT ?2 OR EXISTS(SELECT 1 FROM document_state ds WHERE ds.id=d.id))",
        )?
        .query_row(params![doc.id, require_stamp], |r| r.get(0))
        .optional()?
    } else if !require_stamp {
        tx.prepare_cached(
            "SELECT d.body FROM semantic_document p
             JOIN document d ON d.id=p.document_id
             JOIN item i ON i.id=d.id
             WHERE p.document_id=?1 AND p.prepared=0
               AND i.availability IN ('local','provider_metadata_only')",
        )?
        .query_row([doc.id], |r| r.get(0))
        .optional()?
    } else {
        None
    };
    let Some(body) = fresh_body else {
        return Ok(false);
    };
    let marked = tx
        .prepare_cached(
            "UPDATE semantic_document SET prepared=1 WHERE document_id=?1 AND prepared=0",
        )?
        .execute([doc.id])?;
    if marked == 0 {
        return Ok(false);
    }
    if !doc.eligible {
        return Ok(true);
    }
    let pages = load_pages_if_present(tx, has_pages, doc.id)?;
    let ranges = compute_chunk_ranges(&body, &pages);
    insert_document_chunks(tx, doc.id, &ranges)?;
    Ok(true)
}

fn insert_document_chunks(tx: &Connection, id: i64, ranges: &[Range<usize>]) -> Result<()> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO semantic_chunk(document_id,start_byte,end_byte) VALUES(?,?,?)",
    )?;
    for range in ranges {
        insert.execute(params![id, range.start as i64, range.end as i64])?;
    }
    Ok(())
}

fn save_vector(
    conn: &mut Connection,
    id: i64,
    vector: &[f32],
    signature: &str,
    expected: Option<&str>,
) -> Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state = State::read(&tx)?;
    state.check_model(signature, expected)?;
    let candidate: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM semantic_chunk c JOIN item i ON i.id=c.document_id
          WHERE c.id=? AND i.availability IN ('local','provider_metadata_only'))",
        )?
        .query_row([id], |r| r.get(0))?;
    if !candidate {
        // A document change deletes its chunks. AUTOINCREMENT prevents a
        // finishing helper from attaching its vector to a replacement chunk.
        return Ok(false);
    }
    let dims = vector.len() as i64;
    if state.model.as_deref() != Some(signature) {
        clear_model(&tx)?;
        tx.execute(
            "UPDATE semantic_state SET model=?,dimensions=?",
            params![signature, dims],
        )?;
    } else {
        ensure!(
            state.dimensions == Some(dims),
            "local model changed embedding dimensions"
        );
        if state.full() {
            return Ok(false);
        }
    }
    let bytes = pack(vector);
    let changed = tx.execute(
        "UPDATE semantic_chunk SET vector=? WHERE id=? AND vector IS NULL",
        params![bytes, id],
    )? != 0;
    if changed {
        tx.execute(
            "DELETE FROM semantic_skip WHERE chunk_id=? AND model=?",
            params![id, signature],
        )?;
    }
    tx.commit()?;
    Ok(changed)
}

pub(super) fn search(
    conn: &Connection,
    query: &str,
    limit: usize,
    model: ModelBackend<'_>,
) -> Result<Vec<Hit>> {
    if let ModelBackend::Gemma(model) = model {
        ensure!(
            // Preflight before starting the model. Only the ranking snapshot
            // authorizes hits; coverage may change during inference.
            read_gemma_searchable(conn)?,
            "no current Gemma paragraph embeddings: run lumen embed --gemma first"
        );
        return search_gemma(
            conn,
            query,
            limit,
            &mut GemmaQuery::Worker(model.start()?),
            &mut QuantizedMatrixCache::default(),
        );
    }
    if let ModelBackend::LocalOpenAi(config) = model {
        let worker = LocalOpenAiWorker::new(config)?;
        let (model_id, dims) = worker.probe()?;
        ensure!(
            read_model_searchable(conn, &model_id, dims)?,
            "no current local OpenAI paragraph embeddings: run lumen embed --openai-url ... --openai-model ... first"
        );
        let vector = match worker.encode_query(query) {
            Ok(vector) => vector,
            Err(error) if error.is::<Unencodable>() => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        ensure!(
            vector.len() == dims,
            "local OpenAI query vector dimensions ({}) differ from expected ({dims})",
            vector.len()
        );
        return read_snapshot(conn, |snapshot| {
            rank_model(
                snapshot,
                &model_id,
                dims,
                &vector,
                limit,
                &mut QuantizedMatrixCache::default(),
            )
        });
    }
    let mut encoder = model.connect()?;
    let signature = encoder.signature().to_owned();
    let validate = |conn: &Connection| -> Result<State> {
        if !installed(conn)? {
            bail!("no paragraph embeddings: run lumen embed first");
        }
        let state = State::read(conn)?;
        match state.model.as_deref() {
            Some(saved) if saved == signature => Ok(state),
            Some(_) => bail!("model or language changed: build embeddings first"),
            None => bail!("no paragraph embeddings: run lumen embed first"),
        }
    };
    validate(conn)?;
    let vector = encoder.encode(Role::Query, query)?;
    // Read scores and original snippets from the same snapshot while watch
    // may replace documents in the background.
    read_snapshot(conn, |snapshot| {
        let Some(scope) = saved_index_scope(snapshot)?.filter(|scope| scope.documents) else {
            return Ok(Vec::new());
        };
        let state = validate(snapshot)?;
        ensure!(
            state.dimensions == Some(vector.len() as i64),
            "stored and query embedding dimensions differ"
        );
        let matrix = load_paragraphs(snapshot, vector.len(), LEGACY, [], |path| {
            paragraph_path_allowed(&scope, path)
        })?;
        rank(
            snapshot,
            &matrix.rows,
            matrix.scores(&vector),
            limit,
            encoder.match_reason(),
            |score| encoder.includes(score),
        )
    })
}

fn search_gemma(
    conn: &Connection,
    query: &str,
    limit: usize,
    worker: &mut GemmaQuery,
    matrix: &mut QuantizedMatrixCache<Paragraph>,
) -> Result<Vec<Hit>> {
    let vector = match worker.encode(query) {
        Ok(vector) => vector,
        Err(error) if error.is::<Unencodable>() => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    read_snapshot(conn, |snapshot| {
        rank_gemma(snapshot, &vector, limit, matrix)
    })
}

const LEGACY: &str = "SELECT c.document_id, c.id, i.path, c.vector, c.end_byte - c.start_byte FROM semantic_chunk c
    JOIN item i ON i.id=c.document_id WHERE i.availability IN ('local','provider_metadata_only') AND c.vector IS NOT NULL";

pub(crate) struct Paragraph {
    pub(crate) document: i64,
    pub(crate) chunk: i64,
    pub(crate) path: Box<str>,
    pub(crate) bytes: usize,
}

impl SidecarRow for Paragraph {
    fn write_sidecar(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.document.to_le_bytes());
        out.extend_from_slice(&self.chunk.to_le_bytes());
        out.extend_from_slice(&(self.bytes as u64).to_le_bytes());
        write_sidecar_str(out, &self.path);
    }

    fn read_sidecar(cur: &mut &[u8]) -> Option<Self> {
        let document = read_i64_le(cur)?;
        let chunk = read_i64_le(cur)?;
        let bytes = usize::try_from(read_u64_le(cur)?).ok()?;
        let path = read_sidecar_str(cur)?;
        Some(Self {
            document,
            chunk,
            path,
            bytes,
        })
    }

    fn read_sidecar_stream<R: Read>(
        r: &mut R,
        scratch: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> Option<Self> {
        let document = read_i64_le_stream(r, remaining)?;
        let chunk = read_i64_le_stream(r, remaining)?;
        let bytes = usize::try_from(read_u64_le_stream(r, remaining)?).ok()?;
        let path = read_sidecar_str_stream(r, scratch, remaining)?;
        Some(Self {
            document,
            chunk,
            path,
            bytes,
        })
    }
}

fn load_paragraphs(
    snapshot: &Connection,
    dims: usize,
    sql: &str,
    parameters: impl rusqlite::Params,
    allows: impl Fn(&Path) -> bool,
) -> Result<Matrix<Paragraph>> {
    let mut matrix = Matrix::new(dims);
    let mut statement = snapshot.prepare_cached(sql)?;
    let mut rows = statement.query(parameters)?;
    while let Some(row) = rows.next()? {
        let path = row.get_ref(2)?.as_str()?;
        if !allows(Path::new(path)) {
            continue;
        }
        let bytes = row.get::<_, i64>(4)?.max(0) as usize;
        let meta = Paragraph {
            document: row.get(0)?,
            chunk: row.get(1)?,
            path: path.into(),
            bytes,
        };
        ensure!(
            matrix.push(meta, row.get_ref(3)?.as_blob()?),
            "invalid stored paragraph vector"
        );
    }
    Ok(matrix)
}

pub(crate) fn load_quantized_paragraphs(
    snapshot: &Connection,
    dims: usize,
    model_id: &str,
    allows: impl Fn(&Path) -> bool,
) -> Result<(QuantizedMatrix<Paragraph>, DeltaWatermark)> {
    let mut matrix = QuantizedMatrix::new(dims);
    let mut watermark = DeltaWatermark::default();
    let sql = format!(
        "SELECT c.document_id,c.id,i.path,v.vector,c.end_byte-c.start_byte \
         {GEMMA_LIVE} AND {GEMMA_VECTOR} AND i.kind='file' ORDER BY v.chunk_id ASC"
    );
    let mut statement = snapshot.prepare_cached(&sql)?;
    let mut rows = statement.query(params![model_id, vector_bytes(dims)])?;
    while let Some(row) = rows.next()? {
        let chunk_id: i64 = row.get(1)?;
        watermark.sql_count_le += 1;
        watermark.sql_sum_le = watermark.sql_sum_le.wrapping_add(chunk_id);
        let path = row.get_ref(2)?.as_str()?;
        if !allows(Path::new(path)) {
            continue;
        }
        let bytes = row.get::<_, i64>(4)?.max(0) as usize;
        let meta = Paragraph {
            document: row.get(0)?,
            chunk: chunk_id,
            path: path.into(),
            bytes,
        };
        ensure!(
            matrix.push_with_id(chunk_id, meta, row.get_ref(3)?.as_blob()?),
            "invalid stored paragraph vector"
        );
    }
    Ok((matrix, watermark))
}

pub(crate) fn try_append_quantized_paragraphs(
    snapshot: &Connection,
    model_id: &str,
    dims: usize,
    scope: &Scope,
    matrix: &mut QuantizedMatrix<Paragraph>,
    watermark: &mut DeltaWatermark,
) -> Result<DeltaOutcome> {
    let max_id = matrix.max_row_id();
    let agg_sql = format!(
        "SELECT count(*) FILTER (WHERE v.chunk_id <= ?3), \
                coalesce(sum(v.chunk_id) FILTER (WHERE v.chunk_id <= ?3), 0), \
                count(*) FILTER (WHERE v.chunk_id > ?3) \
         {GEMMA_LIVE} AND {GEMMA_VECTOR} AND i.kind='file'"
    );
    let (count_le, sum_le, count_gt): (i64, i64, i64) = snapshot
        .prepare_cached(&agg_sql)?
        .query_row(params![model_id, vector_bytes(dims), max_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if count_le != watermark.sql_count_le || sum_le != watermark.sql_sum_le || count_gt <= 0 {
        return Ok(DeltaOutcome::NeedFullReload);
    }

    let delta_sql = format!(
        "SELECT c.document_id,c.id,i.path,v.vector,c.end_byte-c.start_byte \
         {GEMMA_LIVE} AND {GEMMA_VECTOR} AND i.kind='file' AND v.chunk_id > ?3 \
         ORDER BY v.chunk_id ASC"
    );
    let mut stmt = snapshot.prepare_cached(&delta_sql)?;
    let mut rows = stmt.query(params![model_id, vector_bytes(dims), max_id])?;
    let mut batch: Vec<(i64, Paragraph, Vec<u8>)> = Vec::new();
    let mut added_sql_count = 0_i64;
    let mut added_sql_sum = 0_i64;
    while let Some(row) = rows.next()? {
        let chunk_id: i64 = row.get(1)?;
        added_sql_count += 1;
        added_sql_sum = added_sql_sum.wrapping_add(chunk_id);
        let path = row.get_ref(2)?.as_str()?;
        if !paragraph_path_allowed(scope, Path::new(path)) {
            continue;
        }
        let bytes = row.get::<_, i64>(4)?.max(0) as usize;
        let meta = Paragraph {
            document: row.get(0)?,
            chunk: chunk_id,
            path: path.into(),
            bytes,
        };
        let blob = row.get_ref(3)?.as_blob()?.to_vec();
        batch.push((chunk_id, meta, blob));
    }
    let expected = batch.len();
    let appended = matrix.append_rows(batch);
    ensure!(appended == expected, "invalid stored paragraph vector");
    watermark.sql_count_le += added_sql_count;
    watermark.sql_sum_le = watermark.sql_sum_le.wrapping_add(added_sql_sum);
    Ok(DeltaOutcome::Applied(appended))
}

pub(crate) fn scope_fingerprint(model_id: &str, scope_raw: Option<&str>) -> u64 {
    let mut buf = Vec::with_capacity(model_id.len() + 1 + scope_raw.map_or(0, str::len));
    buf.extend_from_slice(model_id.as_bytes());
    buf.push(0);
    if let Some(raw) = scope_raw {
        buf.extend_from_slice(raw.as_bytes());
    }
    fnv1a_64(&buf)
}

pub(crate) fn paragraph_path_allowed(scope: &Scope, path: &Path) -> bool {
    let filter = &scope.content_filter;
    let filter_roots = scope.content_roots.as_deref().unwrap_or(&scope.roots);
    is_semantic_eligible_path(path)
        && !crate::external::is_external(path)
        && scope.roots.iter().any(|root| path.starts_with(root))
        && scope.allows(path)
        && (scope.content_roots.is_none() || in_explicit_content_root(scope, path))
        && !filter.excludes(path, filter_roots)
        && DocumentKind::for_path(path).is_some_and(|kind| match kind {
            DocumentKind::Image => scope.image_ocr,
            DocumentKind::Pdf => {
                (scope.pdf_helper.is_some()
                    || scope.pdf_helper_policy == Some(PdfHelperPolicy::Bundled))
                    && filter.category(path).is_some()
            }
            _ => filter.category(path).is_some(),
        })
}

fn rank_gemma(
    snapshot: &Connection,
    query: &[f32],
    limit: usize,
    cache: &mut QuantizedMatrixCache<Paragraph>,
) -> Result<Vec<Hit>> {
    rank_model(snapshot, gemma::ID, gemma::DIMENSIONS, query, limit, cache)
}

fn rank_model(
    snapshot: &Connection,
    model_id: &str,
    dims: usize,
    query: &[f32],
    limit: usize,
    cache: &mut QuantizedMatrixCache<Paragraph>,
) -> Result<Vec<Hit>> {
    ensure!(
        query.len() == dims,
        "stored and query embedding dimensions differ ({} vs {dims})",
        query.len()
    );
    let (scope_raw, docs_enabled) = scope_state(snapshot)?;
    let scope_hash = scope_fingerprint(model_id, scope_raw.as_deref());
    let sidecar = sidecar_path_for(snapshot, model_id);
    let matrix = cache.get_or_update(
        snapshot,
        "vec_generation",
        model_id,
        dims,
        scope_hash,
        sidecar.as_deref(),
        |snapshot, matrix, watermark| {
            if !docs_enabled || !has_gemma_store(snapshot)? {
                return Ok(DeltaOutcome::NeedFullReload);
            }
            let Some(scope) = saved_index_scope(snapshot)?.filter(|s| s.documents) else {
                return Ok(DeltaOutcome::NeedFullReload);
            };
            try_append_quantized_paragraphs(snapshot, model_id, dims, &scope, matrix, watermark)
        },
        |snapshot| {
            if !docs_enabled || !has_gemma_store(snapshot)? {
                return Ok((QuantizedMatrix::new(dims), DeltaWatermark::default()));
            }
            let Some(scope) = saved_index_scope(snapshot)?.filter(|s| s.documents) else {
                return Ok((QuantizedMatrix::new(dims), DeltaWatermark::default()));
            };
            load_quantized_paragraphs(snapshot, dims, model_id, |path| {
                paragraph_path_allowed(&scope, path)
            })
        },
    )?;

    let (corpus_min_cosine, z_threshold) = if model_id == gemma::ID {
        (GEMMA_CORPUS_MIN_COSINE, GEMMA_Z_THRESHOLD)
    } else {
        (LOCAL_OPENAI_CORPUS_MIN_COSINE, LOCAL_OPENAI_Z_THRESHOLD)
    };

    // Fast two-stage CoarseIvf path for large corpora (>= IVF_MIN_ROWS):
    // Stage 1: O(1) strided sample for unbiased adaptive_floor + coarse IVF + binary/i8 shortlist.
    // Stage 2: Exact f16/f32 dot-product rescore from SQLite PK over shortlisted rows only.
    if matrix.has_ivf() {
        let mut sample_scores =
            matrix.sample_scores(query, 512, |row| row.bytes >= GEMMA_MIN_CHUNK_BYTES);
        if sample_scores.len() < 8 {
            sample_scores = matrix.sample_scores(query, 512, |_| true);
        }
        let min_cosine = if sample_scores.len() >= 8 {
            corpus_min_cosine
        } else {
            GEMMA_MIN_COSINE
        };
        let floor = adaptive_floor(&sample_scores, min_cosine, z_threshold);

        let stage1_k = (limit.saturating_mul(24)).clamp(128, 384).min(matrix.len());
        let stage1 = matrix.shortlist(query, stage1_k);
        let shortlist_cap = (limit.saturating_mul(16)).clamp(64, 256).min(stage1.len());

        let mut short_docs_seen = std::collections::HashSet::new();
        let mut short_doc_ids: Vec<i64> = Vec::new();
        for &(idx, approx) in &stage1 {
            if !approx.is_finite() || f64::from(approx) < floor - 0.04 {
                continue;
            }
            let row = &matrix.rows[idx];
            if row.bytes < GEMMA_MIN_CHUNK_BYTES && short_docs_seen.insert(row.document) {
                short_doc_ids.push(row.document);
            }
        }
        let docs_with_substantive = fetch_docs_with_substantive_chunks(snapshot, &short_doc_ids);
        let mut candidates: Vec<(usize, f32)> = Vec::with_capacity(shortlist_cap);
        for (idx, approx) in stage1 {
            if !approx.is_finite() || f64::from(approx) < floor - 0.04 {
                continue;
            }
            let row = &matrix.rows[idx];
            if row.bytes < GEMMA_MIN_CHUNK_BYTES && docs_with_substantive.contains(&row.document) {
                continue;
            }
            candidates.push((idx, approx));
            if candidates.len() >= shortlist_cap {
                break;
            }
        }

        if !candidates.is_empty() && has_gemma_store(snapshot)? {
            let chunk_ids: Vec<i64> = candidates
                .iter()
                .map(|(idx, _)| matrix.rows[*idx].chunk)
                .collect();
            let exact_scores = fetch_exact_semantic_scores(snapshot, model_id, &chunk_ids, query)?;
            for (idx, score) in &mut candidates {
                if let Some(&exact) = exact_scores.get(&matrix.rows[*idx].chunk) {
                    *score = exact;
                }
            }
        }

        return rank_pairs(
            snapshot,
            candidates
                .into_iter()
                .map(|(idx, score)| (&matrix.rows[idx], score)),
            limit,
            "semantic_candidate",
            |score| f64::from(score) >= floor,
        );
    }

    let mut substantive_docs = std::collections::HashSet::new();
    for row in &matrix.rows {
        if row.bytes >= GEMMA_MIN_CHUNK_BYTES {
            substantive_docs.insert(row.document);
        }
    }

    // Stage 1: Fast quantized Int8 SIMD scoring over the compact in-RAM matrix.
    let mut scores: Vec<f32> = matrix
        .rows
        .iter()
        .zip(matrix.scores(query))
        .map(|(row, score)| {
            if row.bytes < GEMMA_MIN_CHUNK_BYTES && substantive_docs.contains(&row.document) {
                f32::NAN
            } else {
                score
            }
        })
        .collect();

    let finite_count = scores.iter().filter(|s| s.is_finite()).count();
    let min_cosine = if finite_count >= 8 {
        corpus_min_cosine
    } else {
        GEMMA_MIN_COSINE
    };
    let stage1_floor = adaptive_floor(&scores, min_cosine, z_threshold);

    // Stage 2: Exact f16/f32 dot-product rescore for top shortlist candidates from SQLite PK.
    let shortlist_cap = (limit.saturating_mul(16)).clamp(64, 256).min(scores.len());
    let mut shortlist: Vec<(usize, f32)> = scores
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.is_finite() && (scores.len() <= 64 || f64::from(**s) >= stage1_floor - 0.04)
        })
        .map(|(idx, &s)| (idx, s))
        .collect();
    if shortlist.len() > shortlist_cap {
        shortlist.select_nth_unstable_by(shortlist_cap - 1, |a, b| b.1.total_cmp(&a.1));
        shortlist.truncate(shortlist_cap);
    }
    if !shortlist.is_empty() && has_gemma_store(snapshot)? {
        let chunk_ids: Vec<i64> = shortlist
            .iter()
            .map(|(idx, _)| matrix.rows[*idx].chunk)
            .collect();
        let exact_scores = fetch_exact_semantic_scores(snapshot, model_id, &chunk_ids, query)?;
        for (idx, _) in shortlist {
            if let Some(&exact) = exact_scores.get(&matrix.rows[idx].chunk) {
                scores[idx] = exact;
            }
        }
    }

    let floor = adaptive_floor(&scores, min_cosine, z_threshold);
    rank(
        snapshot,
        &matrix.rows,
        scores,
        limit,
        "semantic_candidate",
        |score| f64::from(score) >= floor,
    )
}

/// Default Reciprocal Rank Fusion smoothing constant and weighted RRF key fusion,
/// sourced from `lumen_domain::search_fusion` as the single cross-platform implementation.
pub(crate) use lumen_domain::search_fusion::{DEFAULT_RRF_K, fuse_rrf_keys};

/// Fuse lexical (`Hit`) and dense semantic (`Hit`) result lists via Reciprocal Rank Fusion
/// (`1 / (k + rank)`), deduplicating by `path` and boosting dual-evidence hits.
/// Ready for `Mode::All` hybrid wiring in Wave 2.
#[allow(dead_code)]
pub(crate) fn fuse_hybrid_rrf(
    lexical: Vec<Hit>,
    semantic: Vec<Hit>,
    limit: usize,
    k: f64,
) -> Vec<Hit> {
    if limit == 0 || (lexical.is_empty() && semantic.is_empty()) {
        return Vec::new();
    }
    let k = k.max(1.0);
    let mut by_path: HashMap<String, Hit> =
        HashMap::with_capacity(lexical.len().saturating_add(semantic.len()));
    let mut lex_keys: Vec<String> = Vec::with_capacity(lexical.len());
    let mut sem_keys: Vec<String> = Vec::with_capacity(semantic.len());
    let mut seen_lex = std::collections::HashSet::with_capacity(lexical.len());
    let mut seen_sem = std::collections::HashSet::with_capacity(semantic.len());

    for hit in lexical {
        if seen_lex.insert(hit.path.clone()) {
            lex_keys.push(hit.path.clone());
            by_path.insert(hit.path.clone(), hit);
        }
    }
    for hit in semantic {
        if seen_sem.insert(hit.path.clone()) {
            sem_keys.push(hit.path.clone());
            by_path
                .entry(hit.path.clone())
                .and_modify(|existing| {
                    if existing.snippet.is_none() {
                        existing.snippet = hit.snippet.clone();
                    }
                    if existing.pdf_page.is_none() {
                        existing.pdf_page = hit.pdf_page;
                    }
                })
                .or_insert(hit);
        }
    }

    let fused = fuse_rrf_keys(&lex_keys, &sem_keys, k, 1.0, 1.0);
    let mut out = Vec::with_capacity(limit.min(fused.len()));
    for (path, score) in fused.into_iter().take(limit) {
        if let Some(mut hit) = by_path.remove(&path) {
            hit.score = Some(score);
            out.push(hit);
        }
    }
    out
}

fn rank(
    snapshot: &Connection,
    rows: &[Paragraph],
    scores: impl IntoIterator<Item = f32>,
    limit: usize,
    reason: &str,
    includes: impl Fn(f32) -> bool,
) -> Result<Vec<Hit>> {
    rank_pairs(snapshot, rows.iter().zip(scores), limit, reason, includes)
}

fn rank_pairs<'a>(
    snapshot: &Connection,
    pairs: impl IntoIterator<Item = (&'a Paragraph, f32)>,
    limit: usize,
    reason: &str,
    includes: impl Fn(f32) -> bool,
) -> Result<Vec<Hit>> {
    let mut best = HashMap::<i64, (f32, &Paragraph)>::new();
    for (row, score) in pairs {
        if score.is_finite()
            && includes(score)
            && best.get(&row.document).is_none_or(|(prior, meta)| {
                score > *prior || score == *prior && row.chunk < meta.chunk
            })
        {
            best.insert(row.document, (score, row));
        }
    }
    let mut ranked: Vec<_> = best.into_values().collect();
    ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    if limit == 0 || ranked.is_empty() {
        return Ok(Vec::new());
    }
    let mut hits = Vec::with_capacity(limit.min(ranked.len()));
    {
        let (stamp, state_join) = document_stamp_sql(snapshot)?;
        let page = if crate::content::has_table(snapshot, "pdf_page")? {
            "(SELECT page FROM pdf_page p WHERE p.document_id=c.document_id AND p.start_byte<=c.start_byte AND c.end_byte<=p.end_byte LIMIT 1)"
        } else {
            "NULL"
        };
        let sql = format!(
            "SELECT i.path,i.display,i.kind,i.availability,
               CAST(substr(CAST(d.body AS BLOB), c.start_byte+1, c.end_byte-c.start_byte) AS TEXT),
               {stamp} AS document_stamp,{page},c.id,i.id
             FROM semantic_chunk c JOIN document d ON d.id=c.document_id JOIN item i ON i.id=d.id
             {state_join} WHERE c.id IN (SELECT value FROM json_each(?1))
               AND i.availability IN ('local','provider_metadata_only')"
        );
        let mut hit = snapshot.prepare_cached(&sql)?;
        let mut offset = 0;
        while hits.len() < limit && offset < ranked.len() {
            let remaining = limit - hits.len();
            let batch_len = remaining.min(100).min(ranked.len() - offset);
            let batch = &ranked[offset..offset + batch_len];
            offset += batch_len;

            let chunk_ids: Vec<i64> = batch.iter().map(|(_, meta)| meta.chunk).collect();
            let ids_json = serde_json::to_string(&chunk_ids)?;
            let mut by_chunk: HashMap<i64, (i64, Hit)> = HashMap::with_capacity(batch.len());
            let mut rows = hit.query(params![ids_json])?;
            while let Some(r) = rows.next()? {
                let mut record = row_hit(r, reason)?;
                record.snippet = r.get(4)?;
                record.document_stamp = read_document_stamp(r)?;
                if record.document_stamp.is_some() {
                    record.pdf_page = r.get(6)?;
                }
                let chunk_id: i64 = r.get(7)?;
                let doc_id: i64 = r.get(8)?;
                by_chunk.insert(chunk_id, (doc_id, record));
            }

            for &(score, meta) in batch {
                if hits.len() == limit {
                    break;
                }
                if let Some((doc_id, mut record)) = by_chunk.remove(&meta.chunk)
                    && doc_id == meta.document
                    && record.path.as_str() == &*meta.path
                {
                    record.score = Some(score.into());
                    hits.push(record);
                }
            }
        }
    }
    Ok(hits)
}

fn fetch_docs_with_substantive_chunks(
    snapshot: &Connection,
    doc_ids: &[i64],
) -> std::collections::HashSet<i64> {
    let mut substantive = std::collections::HashSet::new();
    if doc_ids.is_empty() {
        return substantive;
    }
    let Ok(ids_json) = serde_json::to_string(doc_ids) else {
        return substantive;
    };
    let Ok(mut stmt) = snapshot.prepare_cached(
        "SELECT DISTINCT document_id FROM semantic_chunk WHERE document_id IN (SELECT value FROM json_each(?1)) AND end_byte-start_byte>=?2",
    ) else {
        return substantive;
    };
    if let Ok(mut rows) = stmt.query(params![ids_json, GEMMA_MIN_CHUNK_BYTES as i64]) {
        while let Ok(Some(row)) = rows.next() {
            if let Ok(doc_id) = row.get::<_, i64>(0) {
                substantive.insert(doc_id);
            }
        }
    }
    substantive
}

fn fetch_exact_semantic_scores(
    snapshot: &Connection,
    model_id: &str,
    chunk_ids: &[i64],
    query: &[f32],
) -> Result<HashMap<i64, f32>> {
    if chunk_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids_json = serde_json::to_string(chunk_ids)?;
    let mut exact_stmt = snapshot.prepare_cached(
        "SELECT chunk_id, vector FROM semantic_vector WHERE model=?1 AND chunk_id IN (SELECT value FROM json_each(?2))",
    )?;
    let mut exact_scores = HashMap::with_capacity(chunk_ids.len());
    let mut rows = exact_stmt.query(params![model_id, ids_json])?;
    while let Some(row) = rows.next()? {
        let chunk_id: i64 = row.get(0)?;
        if let Ok(rusqlite::types::ValueRef::Blob(blob)) = row.get_ref(1)
            && let Some(exact) = dot_blob_f32(blob, query)
        {
            exact_scores.insert(chunk_id, exact);
        }
    }
    Ok(exact_scores)
}

fn is_heading_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(|&b| b == b' ' || b == b'\t')
}

pub(crate) fn chunk_ranges(body: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut offset = 0;
    let mut paragraph_start = 0;
    for line in body.split_inclusive('\n') {
        if line.trim().is_empty() {
            split_paragraph(&body[paragraph_start..offset], paragraph_start, &mut ranges);
            paragraph_start = offset + line.len();
        } else if is_heading_line(line) && paragraph_start < offset {
            split_paragraph(&body[paragraph_start..offset], paragraph_start, &mut ranges);
            paragraph_start = offset;
        }
        offset += line.len();
    }
    split_paragraph(&body[paragraph_start..], paragraph_start, &mut ranges);
    sample_ranges(ranges)
}

fn sample_ranges(ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    if ranges.len() <= MAX_DOCUMENT_CHUNKS {
        return ranges;
    }
    // For very long documents, distribute the budget through the entire
    // document, including the last chunk.
    (0..MAX_DOCUMENT_CHUNKS)
        .map(|slot| ranges[slot * (ranges.len() - 1) / (MAX_DOCUMENT_CHUNKS - 1)].clone())
        .collect()
}

fn split_paragraph(text: &str, base_offset: usize, ranges: &mut Vec<Range<usize>>) {
    let mut pos = 0usize;
    let mut last_emitted_start: Option<usize> = ranges.last().map(|r| r.start);
    while pos < text.len() {
        let rem = &text[pos..];
        let mut boundary = rem.len();
        let mut sentence = None;
        let mut word = None;
        for (count, (byte, ch)) in rem.char_indices().enumerate() {
            if count == CHUNK_CHARS {
                boundary = sentence.or(word).unwrap_or(byte);
                break;
            }
            if count + 1 >= EARLIEST_BREAK {
                let after = byte + ch.len_utf8();
                if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？' | '；') {
                    sentence = Some(after);
                } else if ch.is_whitespace() {
                    word = Some(after);
                }
            }
        }
        let chunk = &rem[..boundary];
        let end = chunk.trim_end().len();
        let start = chunk.len() - chunk.trim_start().len();
        if start < end {
            let abs_start = base_offset + pos + start;
            let abs_end = base_offset + pos + end;
            if last_emitted_start.is_none_or(|prev| abs_start > prev) {
                ranges.push(abs_start..abs_end);
                last_emitted_start = Some(abs_start);
            }
        }
        let next_end = pos + boundary;
        if next_end >= text.len() {
            break;
        }
        // Step back by OVERLAP_CHARS characters from `next_end` while guaranteeing
        // strictly increasing UTF-8 `start_byte` offsets per document (INV-47).
        let mut next_pos = text[pos..next_end]
            .char_indices()
            .rev()
            .nth(OVERLAP_CHARS.saturating_sub(1))
            .map_or(next_end, |(rel, _)| pos + rel);
        if next_pos > pos && next_pos < next_end {
            let mut window_limit = (next_pos + 24).min(next_end);
            while window_limit < next_end && !text.is_char_boundary(window_limit) {
                window_limit += 1;
            }
            if let Some(ws_rel) = text[next_pos..window_limit].find(char::is_whitespace) {
                let after_ws = next_pos
                    + ws_rel
                    + text[next_pos + ws_rel..]
                        .chars()
                        .next()
                        .map_or(0, char::len_utf8);
                if after_ws > pos && after_ws < next_end {
                    next_pos = after_ws;
                }
            }
        }
        let min_advance = pos + rem.chars().next().map_or(1, char::len_utf8);
        if next_pos <= pos {
            next_pos = min_advance.min(next_end);
        }
        if let Some(prev) = last_emitted_start {
            while next_pos < next_end {
                let lead = text[next_pos..].len() - text[next_pos..].trim_start().len();
                if base_offset + next_pos + lead > prev {
                    break;
                }
                next_pos += text[next_pos..].chars().next().map_or(1, char::len_utf8);
            }
        }
        if next_pos >= text.len() {
            break;
        }
        pos = next_pos;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn image_hits_blend_by_score_without_reordering_documents() {
        let hit = |path: &str, matched_by: &str, score: f64| Hit {
            path: path.into(),
            name: path.into(),
            kind: "file".into(),
            availability: "local".into(),
            matched_by: matched_by.into(),
            snippet: None,
            document_stamp: None,
            pdf_page: None,
            score: Some(score),
            mtime: None,
            size_bytes: None,
        };
        let mut hits = vec![
            hit("/d/a.md", "semantic", 0.9),
            hit("/d/b.md", "semantic", 0.8),
            hit("/d/c.md", "semantic", 0.7),
        ];
        blend_image_hits(&mut hits, vec![hit("/p/x.png", "image_embedding", 0.85)], 4);
        let order: Vec<_> = hits.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(order, ["/d/a.md", "/p/x.png", "/d/b.md", "/d/c.md"]);
        blend_image_hits(&mut hits, vec![hit("/p/y.png", "image_embedding", 0.1)], 4);
        assert_eq!(hits.len(), 4);
        assert!(hits.iter().all(|hit| hit.path != "/p/y.png"));
    }

    #[test]
    fn blend_image_hits_preserves_cross_modal_images_when_higher_scoring_text_fills_limit() {
        let hit = |path: &str, matched_by: &str, score: f64| Hit {
            path: path.into(),
            name: path.into(),
            kind: "file".into(),
            availability: "local".into(),
            matched_by: matched_by.into(),
            snippet: None,
            document_stamp: None,
            pdf_page: None,
            score: Some(score),
            mtime: None,
            size_bytes: None,
        };
        let mut hits = vec![
            hit("/d/1.md", "semantic", 0.85),
            hit("/d/2.md", "semantic", 0.85),
            hit("/d/3.md", "semantic", 0.85),
            hit("/d/4.md", "semantic", 0.85),
        ];
        blend_image_hits(
            &mut hits,
            vec![hit("/p/photo.png", "image_embedding", 0.70)],
            4,
        );
        let order: Vec<_> = hits.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(order, ["/d/1.md", "/d/2.md", "/d/3.md", "/p/photo.png"]);

        let mut higher = vec![
            hit("/d/1.md", "semantic", 0.85),
            hit("/d/2.md", "semantic", 0.85),
            hit("/d/3.md", "semantic", 0.85),
            hit("/d/4.md", "semantic", 0.85),
        ];
        blend_image_hits(
            &mut higher,
            vec![hit("/p/top.png", "image_embedding", 0.95)],
            4,
        );
        let order: Vec<_> = higher.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(order, ["/p/top.png", "/d/1.md", "/d/2.md", "/d/3.md"]);
    }

    #[test]
    fn gemma_session_search_images_ranks_only_images_and_respects_projector_gate() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-search-images-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let folder = root.join("media");
        fs::create_dir_all(&folder).unwrap();
        let photo = folder.join("sunset.png");
        fs::write(&photo, "image fixture").unwrap();
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![folder.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        crate::image_scope(&database, Some(&folder)).unwrap();
        let writer = Connection::open(&database).unwrap();
        let query_vector = || {
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            v[0] = 1.0;
            v
        };
        let stamp = crate::diagnose::local_stamp(&photo, false).unwrap();
        writer
            .execute(
                "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                params![
                    crate::IMAGE_MODEL_ID,
                    stamp,
                    pack(&query_vector()),
                    photo.to_str().unwrap()
                ],
            )
            .unwrap();
        drop(writer);

        let without_projector = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            false,
        )
        .unwrap();
        assert!(
            without_projector
                .search_images("sunset beach", 10)
                .unwrap()
                .is_empty()
        );

        let with_projector = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            true,
        )
        .unwrap();
        let hits = with_projector.search_images("sunset beach", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, photo.to_str().unwrap());
        assert_eq!(hits[0].matched_by, "image_embedding");
        assert!(with_projector.search_images("   ", 10).unwrap().is_empty());

        drop(without_projector);
        drop(with_projector);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_eligibility_uses_current_model_visible_stamp_and_vector_shape() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE item(id INTEGER PRIMARY KEY,availability TEXT);
            CREATE TABLE document(id INTEGER PRIMARY KEY,body TEXT);
            CREATE TABLE document_state(id INTEGER PRIMARY KEY,stamp TEXT);
            CREATE TABLE embedding(id INTEGER PRIMARY KEY,vector BLOB);
            CREATE TABLE info(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO info VALUES('scope','{\"roots\":[],\"allow\":[],\"deny\":[],\"documents\":true,\"pdf_helper\":null}');
            INSERT INTO item VALUES(1,'local'),(2,'unverified'),(3,'local'),(4,'local');
            INSERT INTO document VALUES(1,'stale model'),(2,'unverified'),(3,'unstamped'),(4,'visible');
            INSERT INTO document_state VALUES(1,'1:2:3:4:5:6:7'),(2,'1:2:3:4:5:6:7'),(4,'1:2:3:4:5:6:7');").unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(VERSIONED_SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte)
            VALUES(1,1,0,1),(2,2,0,1),(3,3,0,1),(4,4,0,1);
            INSERT INTO semantic_vector VALUES('old-gemma',1,zeroblob(3072));",
        )
        .unwrap();
        conn.execute("INSERT INTO semantic_vector VALUES(?1,2,zeroblob(3072)),(?1,3,zeroblob(3072)),(?1,4,'wrong type')", [gemma::ID]).unwrap();
        assert!(!gemma_searchable(&conn).unwrap());
        assert!(!gemma_coverage(&conn).unwrap().searchable());
        conn.execute("DELETE FROM semantic_vector WHERE chunk_id=4", [])
            .unwrap();
        let mut vector = vec![0_u8; GEMMA_VECTOR_BYTES as usize];
        vector[..4].copy_from_slice(&1.0_f32.to_le_bytes());
        conn.execute(
            "INSERT INTO semantic_vector VALUES(?1,4,?2)",
            params![gemma::ID, vector],
        )
        .unwrap();
        let coverage = gemma_coverage(&conn).unwrap();
        assert_eq!(coverage.embedded_chunks, 1);
        assert!(coverage.searchable() && coverage.pending);
        assert!(gemma_searchable(&conn).unwrap());
        conn.execute("DELETE FROM document WHERE id=4", []).unwrap();
        assert!(!gemma_searchable(&conn).unwrap());
    }

    use super::*;
    use crate::diagnose::snapshot_tests::{start_benign_writes, stop_benign_writes};
    use std::fs;

    fn query_vector() -> Vec<f32> {
        let mut query = vec![0.0; gemma::DIMENSIONS];
        query[0] = 1.0;
        query
    }

    #[test]
    fn gemma_searches_mixed_rows_caches_the_snapshot_and_gates_a_noisy_corpus() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-matrix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..8 {
            fs::write(
                docs.join(format!("doc-{i}.txt")),
                format!("Body number {i}"),
            )
            .unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &crate::Scope {
                roots: vec![docs],
                documents: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut writer = Connection::open(&database).unwrap();
        while prepare_next_document(&mut writer, true).unwrap() {}
        let store = |writer: &Connection, i: usize| {
            let mut vector = vec![0.0_f32; gemma::DIMENSIONS];
            vector[0] = if i == 0 { 0.9375 } else { 0.6875 };
            vector[1] = (1.0 - vector[0].powi(2)).sqrt();
            let bytes = if i.is_multiple_of(2) {
                pack(&vector)
            } else {
                vector
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect()
            };
            assert_eq!(writer.execute(
                "INSERT INTO semantic_vector SELECT ?1,c.id,?2 FROM semantic_chunk c JOIN item i ON i.id=c.document_id WHERE i.display=?3",
                params![gemma::ID, bytes, format!("doc-{i}.txt")],
            ).unwrap(), 1);
        };
        store(&writer, 0);
        store(&writer, 1);
        assert_eq!(gemma_coverage(&writer).unwrap().embedded_chunks, 2);
        let session = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            false,
        )
        .unwrap();
        let lookup = |session: &GemmaSearchSession| {
            session
                .search("document fixture", 20)
                .unwrap()
                .into_iter()
                .map(|hit| (hit.name, hit.snippet.unwrap(), hit.score.unwrap()))
                .collect::<Vec<_>>()
        };
        let first = lookup(&session);
        assert_eq!(
            first,
            [
                ("doc-0.txt".into(), "Body number 0".into(), 0.9375),
                ("doc-1.txt".into(), "Body number 1".into(), 0.6875)
            ]
        );
        {
            let mut text = session.text_state.lock().unwrap();
            text.conn.execute_batch("BEGIN").unwrap();
            let TextSearchState { conn, matrix } = &mut *text;
            read_snapshot(conn, |snapshot| {
                matrix.get_for_bucket(snapshot, "vec_generation", |_| {
                    panic!("unchanged catalog reloaded the matrix")
                })?;
                Ok(())
            })
            .unwrap();
        }
        std::thread::scope(|thread| {
            thread
                .spawn(|| {
                    let writer = Connection::open(&database).unwrap();
                    let tx = writer.unchecked_transaction().unwrap();
                    for i in 2..8 {
                        store(&tx, i);
                    }
                    tx.commit().unwrap();
                })
                .join()
                .unwrap()
        });
        // The held WAL read transaction remains coherent during a writer commit.
        assert_eq!(lookup(&session), first);
        session
            .text_state
            .lock()
            .unwrap()
            .conn
            .execute_batch("COMMIT")
            .unwrap();
        assert_eq!(lookup(&session), first[..1]);

        let vec_before =
            crate::bucket_generation(&session.text_state.lock().unwrap().conn, "vec_generation")
                .unwrap();
        start_benign_writes(&session.text_state.lock().unwrap().conn, &database);
        for _ in 0..8 {
            assert_eq!(lookup(&session), first[..1]);
        }
        assert!(stop_benign_writes(&session.text_state.lock().unwrap().conn) >= 8);
        assert_eq!(
            crate::bucket_generation(&session.text_state.lock().unwrap().conn, "vec_generation")
                .unwrap(),
            vec_before
        );
        {
            let mut text = session.text_state.lock().unwrap();
            let TextSearchState { conn, matrix } = &mut *text;
            read_snapshot(conn, |snapshot| {
                matrix.get_for_bucket(snapshot, "vec_generation", |_| {
                    panic!("unrelated item write reloaded semantic matrix")
                })?;
                Ok(())
            })
            .unwrap();
        }

        for (update, expected, revoked) in [
            (
                "UPDATE info SET value=json_set(value,'$.deny',json_array((SELECT path FROM item WHERE display='doc-0.txt'))) WHERE key='scope'",
                7,
                "doc-0.txt",
            ),
            (
                "UPDATE item SET availability='unverified' WHERE display='doc-1.txt'",
                6,
                "doc-1.txt",
            ),
            (
                "UPDATE info SET value=json_set(value,'$.documents',json('false')) WHERE key='scope'",
                0,
                "doc-2.txt",
            ),
        ] {
            let database = database.clone();
            *session.worker.lock().unwrap() = GemmaQuery::Fixture(Box::new(move || {
                // The writer commits after search starts but before ranking
                // pins its snapshot. This must invalidate the warm matrix.
                Connection::open(&database)
                    .unwrap()
                    .execute_batch(update)
                    .unwrap();
                query_vector()
            }));
            let hits = lookup(&session);
            assert_eq!(hits.len(), expected);
            assert!(hits.iter().all(|(name, _, _)| name != revoked));
        }
        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn legacy_search_uses_saved_scope_without_ending_the_callers_transaction() {
        use std::os::unix::fs::PermissionsExt;

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-legacy-snapshot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let denied = docs.join("deny.txt");
        fs::write(&denied, "Denied paragraph").unwrap();
        fs::write(docs.join("keep.txt"), "Allowed paragraph").unwrap();
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let executable = root.join("encoder");
        fs::write(
            &executable,
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '[1,0,0,0,0,0,0,0]'\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let model = Model {
            executable,
            language: "en".into(),
        };
        let backend = ModelBackend::Helper(&model);
        assert_eq!(embed_with_backend(&database, backend, 20).unwrap(), 2);
        let reader = crate::open_read(&database).unwrap();
        let writer = Connection::open(&database).unwrap();
        let lookup = |conn: &Connection| {
            crate::search_with_backend(
                conn,
                "document fixture",
                crate::Mode::Semantic,
                20,
                Some(backend),
            )
            .unwrap()
            .into_iter()
            .map(|hit| hit.name)
            .collect::<Vec<_>>()
        };
        start_benign_writes(&reader, &database);
        for _ in 0..8 {
            assert_eq!(lookup(&reader), ["deny.txt", "keep.txt"]);
        }
        assert!(stop_benign_writes(&reader) >= 8);

        let tx = reader.unchecked_transaction().unwrap();
        assert_eq!(lookup(&tx), ["deny.txt", "keep.txt"]);
        writer
            .execute(
                "UPDATE info SET value=json_set(value,'$.deny',json_array(?1)) WHERE key='scope'",
                [denied.to_str().unwrap()],
            )
            .unwrap();
        let retained: i64 = writer.query_row("SELECT count(*) FROM semantic_chunk c JOIN item i ON i.id=c.document_id WHERE i.path=?1 AND c.vector IS NOT NULL", [denied.to_str().unwrap()], |row| row.get(0)).unwrap();
        assert_eq!(retained, 1);
        // An already pinned caller-owned transaction keeps its old view.
        assert_eq!(lookup(&tx), ["deny.txt", "keep.txt"]);
        assert!(!reader.is_autocommit());
        tx.commit().unwrap();
        assert_eq!(lookup(&reader), ["keep.txt"]);
        drop(reader);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn long_documents_sample_their_tail_at_unicode_boundaries() {
        let text = (0..1200)
            .map(|i| format!("第{i}段落。"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let ranges = chunk_ranges(&text);
        assert_eq!(ranges.len(), MAX_DOCUMENT_CHUNKS);
        assert_eq!(&text[ranges[0].clone()], "第0段落。");
        assert_eq!(&text[ranges[ranges.len() - 1].clone()], "第1199段落。");
        assert!(ranges.iter().all(|range| text.get(range.clone()).is_some()));

        let single_paragraph = "句".repeat(CHUNK_CHARS * 3 + 1);
        let spans = chunk_ranges(&single_paragraph);
        assert!(spans.len() >= 4);
        assert_eq!(spans.first().unwrap().start, 0);
        assert_eq!(spans.last().unwrap().end, single_paragraph.len());
        for pair in spans.windows(2) {
            assert!(
                pair[1].start > pair[0].start && pair[1].start < pair[0].end,
                "overlapping chunks must advance start strictly while overlapping prior window: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
            assert!(single_paragraph.get(pair[0].clone()).is_some());
            assert!(single_paragraph.get(pair[1].clone()).is_some());
        }
        const GIB: u64 = 1024 * 1024 * 1024;
        let b512 = quantized_row_bytes(512) as u64;
        let b768 = quantized_row_bytes(768) as u64;
        let b4096 = quantized_row_bytes(4096) as u64;
        assert_eq!(vector_limit_for_memory(0, 16 * GIB), 0);
        assert_eq!(vector_limit_for_memory(-768, 16 * GIB), 0);
        assert_eq!(
            vector_limit_for_memory(512, 2 * GIB),
            (LOW_RAM_MIN_TEXT_VECTOR_BYTES / b512) as i64
        );
        assert_eq!(
            vector_limit_for_memory(512, 8 * GIB),
            (LOW_RAM_MAX_TEXT_VECTOR_BYTES / b512) as i64
        );
        assert_eq!(
            vector_limit_for_memory(768, 8 * GIB),
            (LOW_RAM_MAX_TEXT_VECTOR_BYTES / b768) as i64
        );
        assert_eq!(
            vector_limit_for_memory(768, 16 * GIB),
            ((16 * GIB / 48) / b768) as i64
        );
        assert_eq!(
            vector_limit_for_memory(4096, 16 * GIB),
            ((16 * GIB / 48) / b4096) as i64
        );
        assert_eq!(
            vector_limit_for_memory(768, 32 * GIB),
            (BALANCED_MAX_TEXT_VECTOR_BYTES / b768) as i64
        );
        assert_eq!(
            vector_limit_for_memory(768, 64 * GIB),
            (MAX_TEXT_VECTOR_BYTES / b768) as i64
        );
        assert_eq!(
            vector_limit_for_memory(4096, 128 * GIB),
            (MAX_TEXT_VECTOR_BYTES / b4096) as i64
        );
        assert_eq!(
            vector_limit_for_memory(768, 64 * GIB),
            vector_limit_for_memory(768, 128 * GIB)
        );
        assert!(vector_limit(768) >= (LOW_RAM_MIN_TEXT_VECTOR_BYTES / b768) as i64);
    }

    #[test]
    fn gemma_stream_connects_once_commits_batches_atomically_and_yields_on_stop_or_scope_change() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-stream-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..5 {
            fs::write(docs.join(format!("doc-{i}.txt")), format!("Paragraph {i}")).unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        type EncodeCallback = Box<dyn FnMut(usize, &str) -> Result<Vec<f32>>>;
        struct MockEncoder {
            calls: usize,
            on_encode: EncodeCallback,
        }
        impl PassageEncoder for MockEncoder {
            fn encode_passage(&mut self, text: &str) -> Result<Vec<f32>> {
                self.calls += 1;
                (self.on_encode)(self.calls, text)
            }
        }

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        let mut connect_count = 0usize;
        let stop = AtomicBool::new(false);
        let mut batches = Vec::new();
        stream_gemma_with(
            &mut conn,
            2,
            &stop,
            || {
                connect_count += 1;
                Ok(MockEncoder {
                    calls: 0,
                    on_encode: Box::new(|call, _| {
                        if call == 2 {
                            return Err(Unencodable.into());
                        }
                        Ok(query_vector())
                    }),
                })
            },
            |batch| {
                batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(connect_count, 1);
        assert_eq!(batches, [(1, 1, true), (2, 0, true), (1, 0, false)]);
        let coverage = gemma_coverage(&conn).unwrap();
        assert_eq!(coverage.embedded_chunks, 4);
        assert_eq!(coverage.skipped_chunks, 1);
        assert!(!coverage.pending);

        // Clean no-op emission without connecting when nothing is pending.
        let mut idle_connects = 0usize;
        let mut idle_batches = Vec::new();
        stream_gemma_with(
            &mut conn,
            32,
            &stop,
            || {
                idle_connects += 1;
                Ok(MockEncoder {
                    calls: 0,
                    on_encode: Box::new(|_, _| Ok(query_vector())),
                })
            },
            |batch| {
                idle_batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(idle_connects, 0);
        assert_eq!(idle_batches, [(0, 0, false)]);

        // Re-seed 3 new documents to verify mid-batch signal termination and scope-change yielding.
        for i in 5..8 {
            fs::write(docs.join(format!("doc-{i}.txt")), format!("Extra {i}")).unwrap();
        }
        drop(conn);
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let (mut conn, _lease) = open_write(&database, false).unwrap();
        let stop_flag = std::sync::Arc::new(AtomicBool::new(false));
        let stop_trigger = stop_flag.clone();
        let mut stopped_batches = Vec::new();
        stream_gemma_with(
            &mut conn,
            2,
            &stop_flag,
            || {
                Ok(MockEncoder {
                    calls: 0,
                    on_encode: Box::new(move |call, _| {
                        if call == 1 {
                            stop_trigger.store(true, Ordering::Release);
                        }
                        Ok(query_vector())
                    }),
                })
            },
            |batch| {
                stopped_batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(stopped_batches, [(1, 0, true)]);
        assert_eq!(gemma_coverage(&conn).unwrap().embedded_chunks, 5);

        // Mutate scope mid-run and confirm the stream yields cleanly without committing stale work.
        let db_for_scope = database.clone();
        let mut scope_batches = Vec::new();
        let stop = AtomicBool::new(false);
        stream_gemma_with(
            &mut conn,
            2,
            &stop,
            || {
                Ok(MockEncoder {
                    calls: 0,
                    on_encode: Box::new(move |_, _| {
                        Connection::open(&db_for_scope)
                            .unwrap()
                            .execute(
                                "UPDATE info SET value=json_set(value,'$.deny',json_array('/tmp/x')) WHERE key='scope'",
                                [],
                            )
                            .unwrap();
                        Ok(query_vector())
                    }),
                })
            },
            |batch| {
                scope_batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();
        assert!(scope_batches.is_empty());
        assert_eq!(gemma_coverage(&conn).unwrap().embedded_chunks, 5);

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_batch_encodes_newest_documents_first_in_one_call() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-newest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let day = std::time::Duration::from_secs(86_400);
        // Creation order differs from age order so ids cannot fake recency.
        for (name, age) in [("middle", 2), ("newest", 1), ("oldest", 3)] {
            let path = docs.join(format!("{name}.txt"));
            fs::write(&path, format!("Paragraph {name}")).unwrap();
            let time = std::time::SystemTime::now() - day * age;
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
                .unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        struct BatchEncoder {
            calls: Vec<Vec<String>>,
        }
        impl PassageEncoder for BatchEncoder {
            fn encode_passage(&mut self, _: &str) -> Result<Vec<f32>> {
                unreachable!("batched encoders receive whole groups")
            }
            fn batch_size(&self) -> usize {
                16
            }
            fn encode_passages(&mut self, texts: &[&str]) -> Result<Vec<Option<Vec<f32>>>> {
                self.calls
                    .push(texts.iter().map(|text| text.to_string()).collect());
                Ok(texts
                    .iter()
                    .map(|text| (!text.contains("middle")).then(query_vector))
                    .collect())
            }
        }

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        let mut encoder = BatchEncoder { calls: Vec::new() };
        let (batch, yielded) = embed_gemma_batch(&mut conn, &mut encoder, 8, None, None).unwrap();
        assert!(!yielded);
        assert_eq!(
            encoder.calls,
            [["Paragraph newest", "Paragraph middle", "Paragraph oldest"]]
        );
        assert_eq!((batch.new_embeddings, batch.skipped_chunks), (2, 1));
        let coverage = gemma_coverage(&conn).unwrap();
        assert_eq!((coverage.embedded_chunks, coverage.skipped_chunks), (2, 1));
        assert!(!coverage.pending);

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_corpus_floor_rejects_low_cosine_noise_and_skips_micro_chunks() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-noise-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..8 {
            let text = if i == 0 {
                "附件：\n\n这是一份完整的临床试验受试者筛选标准与伦理说明正文段落。"
            } else {
                "这是一份用于验证无关语义查询下限阈值的标准中文测试文档。"
            };
            fs::write(docs.join(format!("doc-{i}.txt")), text).unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let mut writer = Connection::open(&database).unwrap();
        while prepare_next_document(&mut writer, true).unwrap() {}

        let make_vec = |cosine: f32| {
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            v[0] = cosine;
            v[1] = (1.0 - cosine * cosine).sqrt();
            pack(&v)
        };
        // doc-0 has micro-stub ("附件：", 9B) and substantive paragraph; all other chunks <= 0.74.
        writer
            .execute(
                "INSERT INTO semantic_vector
                 SELECT ?1, c.id, CASE
                     WHEN i.display='doc-0.txt' AND (c.end_byte-c.start_byte) < 24 THEN ?2
                     WHEN i.display='doc-0.txt' THEN ?3
                     ELSE ?4
                 END
                 FROM semantic_chunk c JOIN item i ON i.id=c.document_id",
                params![gemma::ID, make_vec(0.95), make_vec(0.86), make_vec(0.70)],
            )
            .unwrap();

        let session = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            false,
        )
        .unwrap();
        let hits = session.search("临床受试者筛选", 12).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "doc-0.txt");
        assert!(
            hits[0]
                .snippet
                .as_deref()
                .is_some_and(|s| s.contains("临床试验受试者筛选标准")),
            "expected substantive paragraph instead of micro-stub, got {:?}",
            hits[0].snippet
        );

        // Now lower doc-0 substantive chunk to noise levels (<= 0.76); even the 0.76 outlier must be rejected.
        writer
            .execute(
                "UPDATE semantic_vector SET vector=?2
                 WHERE chunk_id IN (SELECT c.id FROM semantic_chunk c JOIN item i ON i.id=c.document_id WHERE i.display='doc-0.txt' AND c.end_byte-c.start_byte>=24)",
                params![gemma::ID, make_vec(0.76)],
            )
            .unwrap();
        writer
            .execute(
                "UPDATE semantic_vector SET vector=?1
                 WHERE chunk_id IN (SELECT c.id FROM semantic_chunk c JOIN item i ON i.id=c.document_id WHERE i.display='doc-0.txt' AND c.end_byte-c.start_byte<24)",
                params![make_vec(0.76)],
            )
            .unwrap();
        let noise_hits = session.search("哈基米", 12).unwrap();
        assert!(
            noise_hits.is_empty(),
            "noise hits should be rejected, got {noise_hits:?}"
        );

        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_pending_chunk_maintains_exact_parity_across_lifecycle() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-queue-parity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..4 {
            fs::write(
                docs.join(format!("doc-{i}.txt")),
                format!("Paragraph {i} with enough content for semantic chunking."),
            )
            .unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        assert!(has_gemma_pending_queue(&conn).unwrap());

        let assert_parity = |conn: &Connection| {
            let queued: Vec<i64> = conn
                .prepare("SELECT chunk_id FROM gemma_pending_chunk ORDER BY chunk_id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let expected: Vec<i64> = conn
                .prepare(
                    "SELECT c.id FROM semantic_chunk c
                     WHERE NOT EXISTS(
                         SELECT 1 FROM semantic_vector v WHERE v.model=?1 AND v.chunk_id=c.id
                     )
                     ORDER BY c.id",
                )
                .unwrap()
                .query_map([gemma::ID], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                queued, expected,
                "gemma_pending_chunk diverged from ground truth"
            );
            queued
        };

        // Preparing documents populates gemma_pending_chunk via trigger.
        while prepare_next_document(&mut conn, true).unwrap() {}
        let initial = assert_parity(&conn);
        assert_eq!(initial.len(), 4);
        assert!(gemma_pending(&conn).unwrap());

        // Vectors for another model must not clear Gemma's pending queue.
        conn.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES('other-model',?1,zeroblob(3072))",
            [initial[0]],
        )
        .unwrap();
        assert_eq!(assert_parity(&conn), initial);

        // Embedding a partial batch (1 valid + 1 skipped/NULL) removes both from the queue.
        struct PartialEncoder {
            seen: usize,
        }
        impl PassageEncoder for PartialEncoder {
            fn encode_passage(&mut self, _: &str) -> Result<Vec<f32>> {
                self.seen += 1;
                if self.seen == 2 {
                    return Err(Unencodable.into());
                }
                Ok(query_vector())
            }
        }
        let mut encoder = PartialEncoder { seen: 0 };
        let (batch, yielded) = embed_gemma_batch(&mut conn, &mut encoder, 2, None, None).unwrap();
        assert!(!yielded);
        assert_eq!((batch.new_embeddings, batch.skipped_chunks), (1, 1));
        assert_eq!(assert_parity(&conn).len(), 2);

        // Drain the rest of the queue.
        let (batch2, yielded2) = embed_gemma_batch(&mut conn, &mut encoder, 8, None, None).unwrap();
        assert!(!yielded2);
        assert_eq!(batch2.new_embeddings, 2);
        assert!(assert_parity(&conn).is_empty());
        assert!(!gemma_pending(&conn).unwrap());

        // Deleting a vector for gemma::ID re-queues that exact chunk.
        conn.execute(
            "DELETE FROM semantic_vector WHERE model=?1 AND chunk_id=?2",
            params![gemma::ID, initial[0]],
        )
        .unwrap();
        assert_eq!(assert_parity(&conn), vec![initial[0]]);
        assert!(gemma_pending(&conn).unwrap());

        // Deleting an embedded chunk directly must NOT re-insert an orphan via vector-delete cascade.
        conn.execute("DELETE FROM semantic_chunk WHERE id=?1", [initial[1]])
            .unwrap();
        assert_eq!(assert_parity(&conn), vec![initial[0]]);

        // Deleting a document with an embedded chunk cascades cleanly with zero orphans.
        let doc_of_third: i64 = conn
            .query_row(
                "SELECT document_id FROM semantic_chunk WHERE id=?1",
                [initial[2]],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute("DELETE FROM document WHERE id=?1", [doc_of_third])
            .unwrap();
        assert_eq!(assert_parity(&conn), vec![initial[0]]);

        // Deleting the pending chunk clears the queue completely.
        conn.execute("DELETE FROM semantic_chunk WHERE id=?1", [initial[0]])
            .unwrap();
        assert!(assert_parity(&conn).is_empty());
        assert!(!gemma_pending(&conn).unwrap());

        // Stale model marker + stale queue rows are cleanly rebuilt by ensure_gemma_queue.
        conn.execute(
            "UPDATE info SET value='stale-model' WHERE key='gemma_pending_model'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gemma_pending_chunk(chunk_id) VALUES(999999)",
            [],
        )
        .unwrap();
        assert!(!has_gemma_pending_queue(&conn).unwrap());
        ensure_gemma_queue(&conn).unwrap();
        assert!(has_gemma_pending_queue(&conn).unwrap());
        assert!(assert_parity(&conn).is_empty());

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_queue_fast_query_plan_uses_pending_table_without_scanning_all_chunks() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-queue-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..3 {
            fs::write(docs.join(format!("plan-{i}.txt")), format!("Body text {i}")).unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        assert!(has_gemma_pending_queue(&conn).unwrap());
        while prepare_next_document(&mut conn, true).unwrap() {}

        let explain = |sql: &str, use_params: bool| -> Vec<String> {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let extract = |r: &rusqlite::Row<'_>| r.get::<_, String>(3);
            if use_params {
                stmt.query_map(params![0_i64, 16_i64], extract)
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap()
            } else {
                stmt.query_map([], extract)
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap()
            }
        };

        let fetch_plan = explain(&gemma_queue_fetch_sql(true), true);
        let fetch_joined = fetch_plan.join("\n");
        let pending_idx = fetch_plan
            .iter()
            .position(|line| line.contains("gemma_pending_chunk"))
            .unwrap_or_else(|| {
                panic!("expected fetch plan to drive from gemma_pending_chunk:\n{fetch_joined}")
            });
        let chunk_idx = fetch_plan
            .iter()
            .position(|line| line.contains("SEARCH c USING INTEGER PRIMARY KEY (rowid=?)"))
            .unwrap_or_else(|| {
                panic!("expected point lookup on semantic_chunk c:\n{fetch_joined}")
            });
        assert!(
            pending_idx < chunk_idx,
            "gemma_pending_chunk must drive before semantic_chunk:\n{fetch_joined}"
        );
        assert!(
            !fetch_joined.contains("SCAN c")
                && !fetch_joined.contains("SCAN semantic_chunk")
                && !fetch_joined.contains("SEARCH c USING INTEGER PRIMARY KEY (rowid>?)"),
            "fetch plan must not scan all of semantic_chunk:\n{fetch_joined}"
        );

        let pending_plan = explain(
            &format!("SELECT EXISTS(SELECT 1 {GEMMA_QUEUE_FAST})"),
            false,
        );
        let pending_joined = pending_plan.join("\n");
        let exists_pending_idx = pending_plan
            .iter()
            .position(|line| line.contains("gemma_pending_chunk"))
            .unwrap_or_else(|| {
                panic!("expected pending plan to drive from gemma_pending_chunk:\n{pending_joined}")
            });
        let exists_chunk_idx = pending_plan
            .iter()
            .position(|line| line.contains("SEARCH c USING INTEGER PRIMARY KEY (rowid=?)"))
            .unwrap_or_else(|| {
                panic!("expected point lookup on semantic_chunk c:\n{pending_joined}")
            });
        assert!(
            exists_pending_idx < exists_chunk_idx,
            "gemma_pending_chunk must drive before semantic_chunk:\n{pending_joined}"
        );
        assert!(
            !pending_joined.contains("SCAN c") && !pending_joined.contains("SCAN semantic_chunk"),
            "pending plan must not scan all of semantic_chunk:\n{pending_joined}"
        );

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_queue_falls_back_cleanly_when_pending_table_absent() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-queue-fallback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..2 {
            fs::write(
                docs.join(format!("fb-{i}.txt")),
                format!("Fallback content {i}"),
            )
            .unwrap();
        }
        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        while prepare_next_document(&mut conn, true).unwrap() {}
        // Simulate a legacy DB lacking gemma_pending_chunk.
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS gemma_pending_chunk_inserted;
             DROP TRIGGER IF EXISTS gemma_pending_chunk_deleted;
             DROP TRIGGER IF EXISTS gemma_pending_vector_inserted;
             DROP TRIGGER IF EXISTS gemma_pending_vector_deleted;
             DROP TABLE gemma_pending_chunk;
             DELETE FROM info WHERE key='gemma_pending_model';",
        )
        .unwrap();
        assert!(!has_gemma_pending_queue(&conn).unwrap());

        // Read-only connection sees pending=true without needing write access.
        let ro = crate::open_read(&database).unwrap();
        assert!(gemma_pending(&ro).unwrap());
        assert!(gemma_coverage(&ro).unwrap().pending);
        drop(ro);

        // Legacy fallback in embed_gemma_batch still drains and embeds all chunks cleanly.
        struct SimpleEncoder;
        impl PassageEncoder for SimpleEncoder {
            fn encode_passage(&mut self, _: &str) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
        }
        let mut encoder = SimpleEncoder;
        let (batch, yielded) = embed_gemma_batch(&mut conn, &mut encoder, 8, None, None).unwrap();
        assert!(!yielded);
        assert_eq!(batch.new_embeddings, 2);
        assert!(!batch.has_more);
        assert!(!gemma_pending(&conn).unwrap());

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_openai_coexists_with_gemma_switches_pending_queue_and_decouples_images() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            sync::{
                Arc,
                atomic::{AtomicBool, AtomicUsize},
            },
            thread,
        };

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-openai-coexist-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        let media = root.join("media");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&media).unwrap();
        let solar = docs.join("solar.txt");
        let finance = docs.join("finance.txt");
        fs::write(
            &solar,
            "Solar panel azimuth and photovoltaic battery guidance.",
        )
        .unwrap();
        fs::write(
            &finance,
            "Quarterly balance sheet and operating margin report.",
        )
        .unwrap();
        let photo = media.join("mountain.png");
        fs::write(&photo, "fake png fixture").unwrap();

        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone(), media.clone()],
                documents: true,
                content_roots: Some(vec![docs.clone()]),
                ..Scope::default()
            },
        )
        .unwrap();
        crate::image_scope(&database, Some(&media)).unwrap();
        crate::index_content(&database, 10).unwrap();

        // Seed built-in Gemma text vectors (768-d) AND Gemma image vector (768-d).
        {
            let (mut conn, _lease) = open_write(&database, false).unwrap();
            while prepare_next_document(&mut conn, true).unwrap() {}
            let mut gemma_vec = vec![0.0_f32; gemma::DIMENSIONS];
            gemma_vec[0] = 1.0;
            conn.execute(
                "INSERT INTO semantic_vector(model,chunk_id,vector)
                 SELECT ?1, c.id, ?2 FROM semantic_chunk c",
                params![gemma::ID, pack(&gemma_vec)],
            )
            .unwrap();
            let stamp = crate::diagnose::local_stamp(&photo, false).unwrap();
            conn.execute(
                "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                params![
                    crate::IMAGE_MODEL_ID,
                    stamp,
                    pack(&gemma_vec),
                    photo.to_str().unwrap()
                ],
            )
            .unwrap();
            let gcov = gemma_coverage(&conn).unwrap();
            assert_eq!(gcov.embedded_chunks, 2);
            assert!(!gcov.pending);
        }

        // Start a real local loopback OpenAI-compatible mock server serving 16-d vectors.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_flag = stop_server.clone();
        let openai_calls = Arc::new(AtomicUsize::new(0));
        let openai_calls_srv = openai_calls.clone();
        let server = thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut reader = BufReader::new(&mut stream);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                            continue;
                        }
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
                        openai_calls_srv.fetch_add(1, Ordering::AcqRel);
                        let req: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let inputs = req["input"].as_array().unwrap();
                        let data: Vec<_> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, value)| {
                                let text = value.as_str().unwrap_or("");
                                let mut v = vec![0.0_f32; 16];
                                if text.contains("Solar") || text.contains("solar") {
                                    v[0] = 1.0;
                                } else {
                                    v[1] = 1.0;
                                }
                                serde_json::json!({"index": i, "embedding": v})
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({"data": data})).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        stream.write_all(response.as_bytes()).unwrap();
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let config = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "bge-m3".into(),
            allow_lan_http: false,
        };
        let model_id = "openai-local:bge-m3@16";

        // Before embedding with Local OpenAI, diagnose reports PendingGemma while Gemma is Indexed.
        assert_eq!(
            crate::diagnose(&database, &solar).semantic,
            crate::DiagnoseReason::Indexed
        );
        assert_eq!(
            crate::diagnose_local_openai(&database, &solar, &config)
                .unwrap()
                .semantic,
            crate::DiagnoseReason::PendingGemma
        );

        // Stream embed with Local OpenAI: atomically switches gemma_pending_model without deleting Gemma vectors.
        let stop_embed = AtomicBool::new(false);
        let mut streamed = Vec::new();
        stream_local_openai(&database, &config, 1, &stop_embed, |batch| {
            streamed.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
            Ok(())
        })
        .unwrap();
        assert_eq!(streamed, [(1, 0, true), (1, 0, false)]);

        // Re-opening via open_write (like watch/content) must preserve the active openai-local pending queue.
        {
            let (conn, _lease) = open_write(&database, false).unwrap();
            assert!(has_model_pending_queue(&conn, model_id).unwrap());
            let ocov = local_openai_coverage(&conn, model_id, 16).unwrap();
            assert_eq!(ocov.embedded_chunks, 2);
            assert!(!ocov.pending);
            // Coexistence: Gemma's 768-d vectors remain 100% intact!
            let gcov = gemma_coverage(&conn).unwrap();
            assert_eq!(gcov.embedded_chunks, 2);
            assert!(!gcov.pending);
            let status_json = crate::status_with_local_openai(&conn, &config).unwrap();
            assert_eq!(status_json["local_openai"]["model_id"], model_id);
            assert_eq!(status_json["local_openai"]["dimensions"], 16);
            assert_eq!(status_json["gemma"]["embedded_chunks"], 2);
            assert_eq!(status_json["gemma"]["pending"], false);
        }

        // Diagnose now reports Indexed for Local OpenAI as well.
        assert_eq!(
            crate::diagnose_local_openai(&database, &solar, &config)
                .unwrap()
                .semantic,
            crate::DiagnoseReason::Indexed
        );

        // Verify text-vs-image decoupling in GemmaSearchSession:
        // - search() uses 16-d LocalOpenAiWorker against semantic_vector ONLY (never image_embedding)
        // - search_images() uses independent 768-d Gemma image backend against image_embedding ONLY
        let gemma_img_calls = Arc::new(AtomicUsize::new(0));
        let gemma_img_calls_cb = gemma_img_calls.clone();
        let session = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::LocalOpenAi {
                worker: LocalOpenAiWorker::new(&config).unwrap(),
                model_id: model_id.into(),
                dims: 16,
                image_backend: LocalOpenAiImageBackend::Fixture(Box::new(move || {
                    gemma_img_calls_cb.fetch_add(1, Ordering::AcqRel);
                    let mut v = vec![0.0_f32; gemma::DIMENSIONS];
                    v[0] = 1.0;
                    v
                })),
            },
            true,
        )
        .unwrap();

        let text_hits = session.search("solar panel guidance", 10).unwrap();
        assert_eq!(text_hits.len(), 1);
        assert_eq!(text_hits[0].name, "solar.txt");
        assert_eq!(text_hits[0].matched_by, "semantic_candidate");
        // Image backend was NEVER invoked during text search, and no image hit leaked in!
        assert_eq!(gemma_img_calls.load(Ordering::Acquire), 0);

        let calls_before_img = openai_calls.load(Ordering::Acquire);
        let img_hits = session.search_images("mountain landscape", 10).unwrap();
        assert_eq!(img_hits.len(), 1);
        assert_eq!(img_hits[0].path, photo.to_str().unwrap());
        assert_eq!(img_hits[0].matched_by, "image_embedding");
        // Local OpenAI server was NEVER called for image search; Gemma image backend ran once!
        assert_eq!(openai_calls.load(Ordering::Acquire), calls_before_img);
        assert_eq!(gemma_img_calls.load(Ordering::Acquire), 1);

        // Switching pending queue back to Gemma atomically restores gemma_pending_model.
        {
            let (conn, _lease) = open_write(&database, false).unwrap();
            ensure_gemma_queue(&conn).unwrap();
            assert!(has_gemma_pending_queue(&conn).unwrap());
            assert_eq!(
                local_openai_coverage(&conn, model_id, 16)
                    .unwrap()
                    .embedded_chunks,
                2
            );
            assert_eq!(gemma_coverage(&conn).unwrap().embedded_chunks, 2);
        }

        drop(session);
        stop_server.store(true, Ordering::Release);
        server.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_openai_dimension_upgrade_and_offline_status_fallback() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            sync::{Arc, atomic::AtomicUsize},
            thread,
        };

        let root = std::env::temp_dir().join(format!(
            "lumen-local-openai-dims-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let alpha = docs.join("alpha.txt");
        let beta = docs.join("beta.txt");
        fs::write(
            &alpha,
            "Solar photovoltaic array tilt calibration for seasonal maximum output.",
        )
        .unwrap();
        fs::write(
            &beta,
            "Sourdough fermentation schedule with hydration ratios and cold proofing.",
        )
        .unwrap();
        let database = root.join("lumen.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            ..Scope::default()
        };
        crate::scan(&database, &scope).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_flag = stop_server.clone();
        let active_dims = Arc::new(AtomicUsize::new(16));
        let server_dims = active_dims.clone();
        let server = thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut reader = BufReader::new(&mut stream);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                            continue;
                        }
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
                        let req: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let inputs = req["input"].as_array().unwrap();
                        let dims = server_dims.load(Ordering::Acquire);
                        let data: Vec<_> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, value)| {
                                let text = value.as_str().unwrap_or("");
                                let mut v = vec![0.0_f32; dims];
                                if text.contains("Solar") || text.contains("solar") {
                                    v[0] = 1.0;
                                } else {
                                    v[1] = 1.0;
                                }
                                serde_json::json!({"index": i, "embedding": v})
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({"data": data})).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        stream.write_all(response.as_bytes()).unwrap();
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let config = LocalOpenAiConfig {
            url: format!("http://127.0.0.1:{port}/v1"),
            model: "embed-upgrade".into(),
            allow_lan_http: false,
        };

        // 1. Embed at 16d and verify status/search.
        let batch_16 = embed_local_openai_batch(&database, &config, 10).unwrap();
        assert_eq!(batch_16.new_embeddings, 2);
        {
            let conn = crate::open_read(&database).unwrap();
            let status_16 = crate::status_with_local_openai(&conn, &config).unwrap();
            assert_eq!(
                status_16["local_openai"]["model_id"],
                "openai-local:embed-upgrade@16"
            );
            assert_eq!(status_16["local_openai"]["dimensions"], 16);
            assert_eq!(status_16["local_openai"]["coverage"]["embedded_chunks"], 2);
            assert_eq!(status_16["local_openai"]["coverage"]["pending"], false);
        }

        // 2. Upgrade the SAME model name from 16d -> 24d: live probe MUST win over stored @16.
        active_dims.store(24, Ordering::Release);
        {
            let conn = crate::open_read(&database).unwrap();
            let status_24_before = crate::status_with_local_openai(&conn, &config).unwrap();
            assert_eq!(
                status_24_before["local_openai"]["model_id"],
                "openai-local:embed-upgrade@24"
            );
            assert_eq!(status_24_before["local_openai"]["dimensions"], 24);
            assert_eq!(
                status_24_before["local_openai"]["coverage"]["embedded_chunks"],
                0
            );
            assert_eq!(
                status_24_before["local_openai"]["coverage"]["pending"],
                true
            );
        }
        assert_eq!(
            crate::diagnose_local_openai(&database, &alpha, &config)
                .unwrap()
                .semantic,
            crate::DiagnoseReason::PendingGemma
        );

        let batch_24 = embed_local_openai_batch(&database, &config, 10).unwrap();
        assert_eq!(batch_24.new_embeddings, 2);
        {
            let conn = crate::open_read(&database).unwrap();
            let status_24_after = crate::status_with_local_openai(&conn, &config).unwrap();
            assert_eq!(
                status_24_after["local_openai"]["model_id"],
                "openai-local:embed-upgrade@24"
            );
            assert_eq!(status_24_after["local_openai"]["dimensions"], 24);
            assert_eq!(
                status_24_after["local_openai"]["coverage"]["embedded_chunks"],
                2
            );
            assert_eq!(
                status_24_after["local_openai"]["coverage"]["pending"],
                false
            );
        }
        let session_24 = GemmaSearchSession::open_local_openai(&database, &config, None).unwrap();
        assert_eq!(
            session_24.search("solar panel tilt", 5).unwrap()[0].name,
            "alpha.txt"
        );
        drop(session_24);

        // 3. Switch back 24d -> 16d (and via localhost URL): reuses existing @16 vectors cleanly!
        active_dims.store(16, Ordering::Release);
        let localhost_config = LocalOpenAiConfig {
            url: format!("http://localhost:{port}/v1"),
            model: "embed-upgrade".into(),
            allow_lan_http: false,
        };
        {
            let conn = crate::open_read(&database).unwrap();
            let status_back_16 = crate::status_with_local_openai(&conn, &localhost_config).unwrap();
            assert_eq!(
                status_back_16["local_openai"]["model_id"],
                "openai-local:embed-upgrade@16"
            );
            assert_eq!(status_back_16["local_openai"]["dimensions"], 16);
            assert_eq!(
                status_back_16["local_openai"]["coverage"]["embedded_chunks"],
                2
            );
            assert_eq!(status_back_16["local_openai"]["coverage"]["pending"], false);
        }
        let reuse_batch = embed_local_openai_batch(&database, &localhost_config, 10).unwrap();
        assert_eq!(reuse_batch.new_embeddings, 0);
        let session_16 =
            GemmaSearchSession::open_local_openai(&database, &localhost_config, None).unwrap();
        assert_eq!(
            session_16.search("solar panel tilt", 5).unwrap()[0].name,
            "alpha.txt"
        );
        drop(session_16);

        // 4. Stop server: status_with_local_openai MUST fall back cleanly to read-only stored coverage
        //    even when loopback HTTP is offline, Unix socket is missing, or URL is misconfigured.
        stop_server.store(true, Ordering::Release);
        server.join().unwrap();
        {
            let conn = crate::open_read(&database).unwrap();
            let offline_http = crate::status_with_local_openai(&conn, &config).unwrap();
            assert_eq!(
                offline_http["local_openai"]["model_id"],
                "openai-local:embed-upgrade@16"
            );
            assert_eq!(offline_http["local_openai"]["dimensions"], 16);
            assert_eq!(
                offline_http["local_openai"]["coverage"]["embedded_chunks"],
                2
            );

            let sock_url = if cfg!(unix) {
                format!("unix://{}", root.join("stopped.sock").display())
            } else {
                "unix:///nonexistent/stopped.sock".to_owned()
            };
            let offline_unix = crate::status_with_local_openai(
                &conn,
                &LocalOpenAiConfig {
                    url: sock_url,
                    model: "embed-upgrade".into(),
                    allow_lan_http: false,
                },
            )
            .unwrap();
            assert_eq!(
                offline_unix["local_openai"]["model_id"],
                "openai-local:embed-upgrade@16"
            );
            assert_eq!(offline_unix["local_openai"]["dimensions"], 16);

            let invalid_cfg = LocalOpenAiConfig {
                url: "https://api.openai.com/v1".into(),
                model: "never-indexed".into(),
                allow_lan_http: false,
            };
            let degraded = crate::status_with_local_openai(&conn, &invalid_cfg).unwrap();
            assert_eq!(degraded["documents"], 2);
            assert!(degraded["local_openai"]["model_id"].is_null());
            assert!(degraded["local_openai"]["dimensions"].is_null());
            assert_eq!(degraded["local_openai"]["coverage"]["embedded_chunks"], 0);
            assert_eq!(degraded["local_openai"]["coverage"]["pending"], true);
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gemma_search_uses_one_wal_snapshot_across_paragraphs_and_images() {
        use rusqlite::ffi;

        struct TraceSwap {
            writer: Connection,
            next_root: String,
            fired: bool,
        }
        unsafe extern "C" fn swap_scope_during_read(
            _: std::ffi::c_uint,
            ctx: *mut std::ffi::c_void,
            stmt: *mut std::ffi::c_void,
            _: *mut std::ffi::c_void,
        ) -> std::ffi::c_int {
            let db = unsafe { ffi::sqlite3_db_handle(stmt.cast()) };
            if unsafe { ffi::sqlite3_txn_state(db, c"main".as_ptr()) } == ffi::SQLITE_TXN_READ {
                let state = unsafe { &mut *ctx.cast::<TraceSwap>() };
                if !state.fired {
                    state.fired = true;
                    state
                        .writer
                        .execute(
                            "UPDATE info SET value=json_set(value,'$.content_roots',json_array(?1)) WHERE key='scope'",
                            [&state.next_root],
                        )
                        .unwrap();
                }
            }
            0
        }
        struct TraceGuard(*mut ffi::sqlite3);
        impl Drop for TraceGuard {
            fn drop(&mut self) {
                unsafe {
                    ffi::sqlite3_trace_v2(self.0, 0, None, std::ptr::null_mut());
                }
            }
        }

        let raw_temp =
            fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        #[cfg(windows)]
        let clean_temp = raw_temp
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .map_or_else(|| raw_temp.clone(), PathBuf::from);
        #[cfg(not(windows))]
        let clean_temp = raw_temp;
        let root = clean_temp.join(format!("lumen-gemma-single-wal-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        let media = root.join("media");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&media).unwrap();
        let doc = docs.join("doc.txt");
        let photo = media.join("photo.png");
        fs::write(&doc, "Paragraph fixture inside docs root.").unwrap();
        fs::write(&photo, "image fixture inside media root").unwrap();

        let database = root.join("index.sqlite");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone(), media.clone()],
                documents: true,
                content_roots: Some(vec![docs.clone()]),
                ..Scope::default()
            },
        )
        .unwrap();
        crate::index_content(&database, 10).unwrap();
        let writer = Connection::open(&database).unwrap();
        let mut prep_conn = Connection::open(&database).unwrap();
        while prepare_next_document(&mut prep_conn, true).unwrap() {}
        drop(prep_conn);
        let inserted_chunks = writer
            .execute(
                "INSERT INTO semantic_vector SELECT ?1,c.id,?2 FROM semantic_chunk c JOIN item i ON i.id=c.document_id WHERE i.display='doc.txt'",
                params![gemma::ID, pack(&query_vector())],
            )
            .unwrap();
        assert_eq!(inserted_chunks, 1);
        let stamp = crate::diagnose::local_stamp(&photo, false).unwrap();
        let inserted_images = writer
            .execute(
                "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                params![
                    crate::IMAGE_MODEL_ID,
                    stamp,
                    pack(&query_vector()),
                    photo.to_str().unwrap()
                ],
            )
            .unwrap();
        assert_eq!(inserted_images, 1);

        let session = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            true,
        )
        .unwrap();

        let text_names = |session: &GemmaSearchSession| -> Vec<String> {
            session
                .search("cross modal fixture", 10)
                .unwrap()
                .into_iter()
                .filter(|hit| hit.matched_by != "image_embedding")
                .map(|hit| hit.name)
                .collect()
        };
        let image_names = |session: &GemmaSearchSession| -> Vec<String> {
            session
                .search_images("cross modal fixture", 10)
                .unwrap()
                .into_iter()
                .map(|hit| hit.name)
                .collect()
        };

        // Warm caches at T0 (content_roots = [docs] -> doc.txt visible, photo.png hidden).
        assert_eq!(text_names(&session), ["doc.txt"]);
        assert!(image_names(&session).is_empty());

        // Verify per-channel WAL snapshot consistency across both `text_state.conn` and
        // `image_state.conn`: a writer commit mid-read must never corrupt a channel's snapshot,
        // and the next search on each channel observes the committed scope transition.
        for cold in [false, true] {
            writer
                .execute(
                    "UPDATE info SET value=json_set(value,'$.content_roots',json_array(?1)) WHERE key='scope'",
                    [docs.to_str().unwrap()],
                )
                .unwrap();
            if cold {
                session.release_cached_matrices();
            } else {
                assert_eq!(text_names(&session), ["doc.txt"]);
                assert!(image_names(&session).is_empty());
            }

            let mut swap = TraceSwap {
                writer: Connection::open(&database).unwrap(),
                next_root: media.to_str().unwrap().to_owned(),
                fired: false,
            };
            let text_handle = unsafe { session.text_state.lock().unwrap().conn.handle() };
            let guard = TraceGuard(text_handle);
            unsafe {
                ffi::sqlite3_trace_v2(
                    text_handle,
                    ffi::SQLITE_TRACE_PROFILE,
                    Some(swap_scope_during_read),
                    (&raw mut swap).cast(),
                );
            }
            let mid_text = text_names(&session);
            drop(guard);
            assert!(
                swap.fired,
                "expected writer commit during text read transaction"
            );
            assert_eq!(
                mid_text,
                ["doc.txt"],
                "text_state.conn must observe coherent T0 WAL snapshot (cold={cold})"
            );
            assert!(text_names(&session).is_empty());
            assert_eq!(image_names(&session), ["photo.png"]);

            // Now trace `image_state.conn` directly during T1 ([media]) -> T0 ([docs]) transition.
            let mut img_swap = TraceSwap {
                writer: Connection::open(&database).unwrap(),
                next_root: docs.to_str().unwrap().to_owned(),
                fired: false,
            };
            let img_handle = unsafe {
                session
                    .image_state
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .conn
                    .handle()
            };
            let img_guard = TraceGuard(img_handle);
            unsafe {
                ffi::sqlite3_trace_v2(
                    img_handle,
                    ffi::SQLITE_TRACE_PROFILE,
                    Some(swap_scope_during_read),
                    (&raw mut img_swap).cast(),
                );
            }
            let mid_images = image_names(&session);
            drop(img_guard);
            assert!(
                img_swap.fired,
                "expected writer commit during image read transaction"
            );
            assert_eq!(
                mid_images,
                ["photo.png"],
                "image_state.conn must observe coherent T1 WAL snapshot (cold={cold})"
            );
            assert!(image_names(&session).is_empty());
            assert_eq!(text_names(&session), ["doc.txt"]);
        }

        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn paragraph_path_allowed_enforces_content_filter_rules() {
        let raw_temp =
            fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        #[cfg(windows)]
        let clean_temp = raw_temp
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .map_or_else(|| raw_temp.clone(), PathBuf::from);
        #[cfg(not(windows))]
        let clean_temp = raw_temp;
        let root = clean_temp.join(format!("lumen-paragraph-filter-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(docs.join("secret")).unwrap();
        fs::create_dir_all(docs.join("dist")).unwrap();
        fs::create_dir_all(docs.join("src")).unwrap();
        let note = docs.join("note.txt");
        let draft = docs.join("draft.md");
        let secret = docs.join("secret").join("hidden.txt");
        let bundle = docs.join("dist").join("bundle.txt");
        let code = docs.join("src").join("lib.rs");
        let json_cfg = docs.join("config.json");
        let log = docs.join("run.log");
        let csv = docs.join("table.csv");
        let tsv = docs.join("table.tsv");
        for path in [
            &note, &draft, &secret, &bundle, &code, &json_cfg, &log, &csv, &tsv,
        ] {
            fs::write(path, "Searchable paragraph content.").unwrap();
        }

        let default_scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            ..Scope::default()
        };
        assert!(paragraph_path_allowed(&default_scope, &note));
        assert!(paragraph_path_allowed(&default_scope, &draft));
        assert!(!paragraph_path_allowed(&default_scope, &bundle));
        assert!(!paragraph_path_allowed(&default_scope, &code));
        assert!(!paragraph_path_allowed(&default_scope, &json_cfg));
        // Structured/log text files remain lexical-only (FTS5) and are excluded from semantic vectors.
        assert!(!paragraph_path_allowed(&default_scope, &log));
        assert!(!paragraph_path_allowed(&default_scope, &csv));
        assert!(!paragraph_path_allowed(&default_scope, &tsv));

        // Even with enable_code: true, code and JSON remain lexical-only (never semantic-embedded).
        let code_scope = Scope {
            content_filter: crate::ContentFilter {
                enable_code: true,
                ..Default::default()
            },
            ..default_scope.clone()
        };
        assert!(!paragraph_path_allowed(&code_scope, &code));
        assert!(!paragraph_path_allowed(&code_scope, &json_cfg));
        assert!(!paragraph_path_allowed(&code_scope, &log));
        assert!(paragraph_path_allowed(&code_scope, &note));

        let ocr_scope = Scope {
            image_ocr: true,
            content_filter: crate::ContentFilter {
                enable_images: false,
                ..Default::default()
            },
            ..default_scope.clone()
        };
        assert!(paragraph_path_allowed(&ocr_scope, &docs.join("scan.png")));
        assert!(!paragraph_path_allowed(
            &ocr_scope,
            &docs.join("dist").join("scan.png")
        ));

        let pdf_scope = Scope {
            pdf_helper_policy: Some(PdfHelperPolicy::Bundled),
            ..default_scope.clone()
        };
        assert!(paragraph_path_allowed(&pdf_scope, &docs.join("paper.pdf")));
        let no_pdf_scope = Scope {
            content_filter: crate::ContentFilter {
                enable_pdf: false,
                ..Default::default()
            },
            ..pdf_scope
        };
        assert!(!paragraph_path_allowed(
            &no_pdf_scope,
            &docs.join("paper.pdf")
        ));

        // End-to-end semantic search respects semantic eligibility and content_filter updates immediately.
        let database = root.join("index.sqlite");
        crate::scan(&database, &code_scope).unwrap();
        let writer = Connection::open(&database).unwrap();
        let mut prep_conn = Connection::open(&database).unwrap();
        while prepare_next_document(&mut prep_conn, true).unwrap() {}
        drop(prep_conn);
        // Code, JSON, log, csv, tsv must be in `document` (FTS5 lexical) but have ZERO semantic chunks.
        let non_semantic_chunks: i64 = writer
            .query_row(
                "SELECT count(*) FROM semantic_chunk c JOIN item i ON i.id=c.document_id
                 WHERE i.display IN ('lib.rs','config.json','run.log','table.csv','table.tsv')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(non_semantic_chunks, 0);
        writer
            .execute(
                "INSERT INTO semantic_vector SELECT ?1,c.id,?2 FROM semantic_chunk c",
                params![gemma::ID, pack(&query_vector())],
            )
            .unwrap();

        let session = GemmaSearchSession::new_for_test(
            &database,
            GemmaQuery::Fixture(Box::new(query_vector)),
            false,
        )
        .unwrap();
        let hits = |session: &GemmaSearchSession| -> Vec<String> {
            let mut names: Vec<String> = session
                .search("paragraph", 10)
                .unwrap()
                .into_iter()
                .map(|hit| hit.name)
                .collect();
            names.sort();
            names
        };
        assert_eq!(hits(&session), ["draft.md", "hidden.txt", "note.txt"]);

        writer
            .execute(
                "UPDATE info SET value=json_set(value,'$.content_filter',json('{\"deny_folders\":[\"secret\"],\"deny_extensions\":[\"md\"]}')) WHERE key='scope'",
                [],
            )
            .unwrap();
        assert_eq!(hits(&session), ["note.txt"]);

        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stream_model_drains_zero_chunk_docs_and_terminates_on_true_stall() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-semantic-drain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 1..=2 {
            let path = docs.join(format!("real-{i}.txt"));
            fs::write(&path, format!("Substantive report number {i}")).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
                .unwrap();
        }
        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                content_roots: Some(vec![docs.clone()]),
                ..Scope::default()
            },
        )
        .unwrap();
        let content_batch = crate::index_content(&database, 10).unwrap();
        assert_eq!(content_batch.indexed, 2);

        // Seed 2056 newer whitespace-only documents (> 32 * 64 = 2048 docs prepared in one batch)
        // so the first stream batch prepares 2048 zero-chunk docs with has_more=true.
        {
            let conn = Connection::open(&database).unwrap();
            conn.execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<=2056)
                 INSERT INTO item(path,display,kind,availability,mtime,name,full,initials,searchable_path)
                 SELECT '/tmp/empty-'||i||'.txt','empty-'||i||'.txt','file','local',2000000000+i,'empty','empty','e','empty' FROM n;
                 INSERT INTO document(id,body,normalized)
                 SELECT id,'   \n\t   ','' FROM item WHERE path LIKE '/tmp/empty-%';
                 INSERT INTO document_state(id,stamp)
                 SELECT id,'stub-stamp' FROM item WHERE path LIKE '/tmp/empty-%';",
            )
            .unwrap();
        }

        struct SimpleEncoder;
        impl PassageEncoder for SimpleEncoder {
            fn encode_passage(&mut self, _: &str) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
        }

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        let stop = AtomicBool::new(false);
        let mut batches = Vec::new();
        stream_gemma_with(
            &mut conn,
            1,
            &stop,
            || Ok(SimpleEncoder),
            |batch| {
                batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(batches, [(0, 0, true), (1, 0, true), (1, 0, false)]);
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!(cov.embedded_chunks, 2);
        assert!(!cov.pending);

        // True stall (pending semantic_document row missing document body) must terminate cleanly.
        conn.execute_batch(
            "INSERT INTO item(path,display,kind,availability,mtime,name,full,initials,searchable_path)
             VALUES ('/tmp/orphan.txt','orphan.txt','file','local',2100000000,'orphan','orphan','o','orphan');
             INSERT INTO document_state(id,stamp)
             SELECT id,'stub' FROM item WHERE path='/tmp/orphan.txt';
             INSERT INTO semantic_document(document_id,prepared)
             SELECT id,0 FROM item WHERE path='/tmp/orphan.txt';",
        )
        .unwrap();
        let mut stall_batches = Vec::new();
        stream_gemma_with(
            &mut conn,
            1,
            &stop,
            || Ok(SimpleEncoder),
            |batch| {
                stall_batches.push((batch.new_embeddings, batch.skipped_chunks, batch.has_more));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(stall_batches, [(0, 0, true)]);

        drop(conn);
        drop(_lease);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prepare_next_document_batches_64_precomputes_chunks_and_guards_body_updates() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-semantic-prep64-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let first = docs.join("doc-00.txt");
        fs::write(&first, "First substantive paragraph.").unwrap();
        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut conn, _lease) = open_write(&database, false).unwrap();
        // Seed 69 additional documents (70 total) to verify PREPARE_DOCUMENTS = 64 batching.
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<69)
             INSERT INTO item(path,display,kind,availability,mtime,name,full,initials,searchable_path)
             SELECT '/tmp/prep-'||i||'.txt','prep-'||i||'.txt','file','local',1900000000+i,'prep','prep','p','prep' FROM n;
             INSERT INTO document(id,body,normalized)
             SELECT id,'Document paragraph '||id,'document paragraph' FROM item WHERE path LIKE '/tmp/prep-%';
             INSERT INTO document_state(id,stamp)
             SELECT id,'stamp-'||id FROM item WHERE path LIKE '/tmp/prep-%';",
        )
        .unwrap();

        assert!(prepare_next_document(&mut conn, true).unwrap());
        let prepared_1: i64 = conn
            .query_row(
                "SELECT count(*) FROM semantic_document WHERE prepared=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(prepared_1, 64);

        assert!(prepare_next_document(&mut conn, true).unwrap());
        let prepared_2: i64 = conn
            .query_row(
                "SELECT count(*) FROM semantic_document WHERE prepared=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(prepared_2, 70);
        assert!(!prepare_next_document(&mut conn, true).unwrap());

        // Verify direct concurrent-guard path on a large (> 128B) document with stamp + length + head check.
        let large_body = format!(
            "Header sentence for large body. {}\n\nTail sentence here.",
            "word ".repeat(30_000)
        );
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,mtime,name,full,initials,searchable_path)
             VALUES('/tmp/large.txt','large.txt','file','local',2200000000,'large','large','l','large')",
            [],
        )
        .unwrap();
        let large_id: i64 = conn
            .query_row("SELECT id FROM item WHERE path='/tmp/large.txt'", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute(
            "INSERT INTO document(id,body,normalized) VALUES(?1,?2,'')",
            params![large_id, &large_body],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO document_state(id,stamp) VALUES(?1,'large-v1')",
            [large_id],
        )
        .unwrap();
        let pages = load_pages_if_present(&conn, true, large_id).unwrap();
        let doc = PrecomputedDoc {
            id: large_id,
            stamp: Some("large-v1".into()),
            body_len: large_body.len() as i64,
            body_head: large_body.as_bytes()[..DOCUMENT_HEAD_GUARD_BYTES].to_vec(),
            eligible: true,
            ranges: compute_chunk_ranges(&large_body, &pages),
        };
        // Simulate a concurrent stamp/body update between read and write transactions.
        let updated_body = "Replaced short paragraph after concurrent update.";
        conn.execute(
            "UPDATE document SET body=?2 WHERE id=?1",
            params![large_id, updated_body],
        )
        .unwrap();
        conn.execute(
            "UPDATE document_state SET stamp='large-v2' WHERE id=?1",
            [large_id],
        )
        .unwrap();
        {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            assert!(prepare_precomputed_document(&tx, &doc, true, false, true).unwrap());
            tx.commit().unwrap();
        }
        let chunk_text: String = conn
            .query_row(
                "SELECT CAST(substr(CAST(d.body AS BLOB), c.start_byte+1, c.end_byte-c.start_byte) AS TEXT)
                 FROM semantic_chunk c JOIN document d ON d.id=c.document_id
                 WHERE c.document_id=?1",
                [large_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(chunk_text, updated_body);

        drop(conn);
        drop(_lease);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rank_model_activates_coarse_ivf_shortlist_and_preserves_exact_top10_recall() {
        const DIMS: usize = 32;
        const ROWS: usize = 4_500; // >= IVF_MIN_ROWS (4096) activates CoarseIvf
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-sem-ivf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let db = root.join("index.sqlite");
        let (mut writer, _lease) = open_write(&db, false).unwrap();
        writer
            .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY;")
            .unwrap();
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();

        let model_id = "ivf-test-model@32";
        let mut query = vec![0.0_f32; DIMS];
        query[0] = 1.0;

        // Deterministic unit-vector generator.
        let mut seed = 0x5eed_cafe_0001_u64;
        let mut next_f32 = || -> f32 {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let u = ((z ^ (z >> 31)) >> 40) as f32 / ((1_u32 << 24) as f32);
            u * 2.0 - 1.0
        };

        // Plant 10 strongly aligned documents at scattered positions in the 4,500-row corpus.
        let planted: Vec<(usize, f32)> = (0..10)
            .map(|rank| (rank * 431 + 19, 0.98 - (rank as f32) * 0.015))
            .collect();
        let planted_map: HashMap<usize, f32> = planted.iter().copied().collect();

        let tx = writer.transaction().unwrap();
        {
            let mut stmt_item = tx
                .prepare(
                    "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                     VALUES(?1,?2,?3,'file','local',?3,'','',?4,?1)",
                )
                .unwrap();
            let mut stmt_doc = tx
                .prepare("INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)")
                .unwrap();
            let mut stmt_state = tx
                .prepare("INSERT INTO document_state(id,stamp) VALUES(?1,'0:0:60:1:0:text-v1')")
                .unwrap();
            let mut stmt_chunk = tx
                .prepare("INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(?1,?1,0,?2)")
                .unwrap();
            let mut stmt_vec = tx
                .prepare("INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)")
                .unwrap();
            for idx in 0..ROWS {
                let id = (idx + 1) as i64;
                let name = format!("doc_{idx:04}.txt");
                let path = docs.join(&name);
                let path_s = path.to_str().unwrap();
                let body = format!("Substantive document body text for semantic item {idx:04}.");
                stmt_item
                    .execute(params![id, path_s, name, path_s.to_lowercase()])
                    .unwrap();
                stmt_doc
                    .execute(params![id, body, body.to_lowercase()])
                    .unwrap();
                stmt_state.execute([id]).unwrap();
                stmt_chunk.execute(params![id, body.len() as i64]).unwrap();
                let mut v: Vec<f32> = (0..DIMS).map(|_| next_f32()).collect();
                if let Some(&alpha) = planted_map.get(&idx) {
                    v[0] = 0.0;
                    let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                    let beta = (1.0 - alpha * alpha).sqrt();
                    for x in &mut v {
                        *x = (*x / n) * beta;
                    }
                    v[0] = alpha;
                } else {
                    // Keep background vectors near-orthogonal to query[0] so planted targets are uniquely Top-10.
                    v[0] *= 0.12;
                    let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                    for x in &mut v {
                        *x /= n;
                    }
                }
                stmt_vec.execute(params![model_id, id, pack(&v)]).unwrap();
            }
        }
        tx.commit().unwrap();
        drop((writer, _lease));

        let reader = crate::open_read(&db).unwrap();
        let mut cache = QuantizedMatrixCache::<Paragraph>::default();
        let hits = read_snapshot(&reader, |snapshot| {
            rank_model(snapshot, model_id, DIMS, &query, 10, &mut cache)
        })
        .unwrap();

        assert_eq!(hits.len(), 10);
        let expected_names: Vec<String> = planted
            .iter()
            .map(|(idx, _)| format!("doc_{idx:04}.txt"))
            .collect();
        let got_names: Vec<String> = hits.into_iter().map(|h| h.name).collect();
        assert_eq!(
            got_names, expected_names,
            "CoarseIvf two-stage rank_model must recover exact Top-10 ordering"
        );
        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn semantic_vector_count_triggers_stay_exact_across_lifecycle_and_legacy_upgrade() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-sem-count-life-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..3 {
            fs::write(
                docs.join(format!("doc-{i}.txt")),
                format!("Substantive paragraph {i}."),
            )
            .unwrap();
        }
        let db = root.join("index.sqlite");
        crate::scan(
            &db,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut conn, _lease) = open_write(&db, false).unwrap();
        assert!(has_live_vector_count_schema(&conn).unwrap());
        while prepare_next_document(&mut conn, true).unwrap() {}

        let chunk_ids: Vec<(i64, i64)> = conn
            .prepare("SELECT id, document_id FROM semantic_chunk ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(chunk_ids.len(), 3);

        // Insert 2 valid vectors + 1 skipped (NULL).
        conn.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
            params![gemma::ID, chunk_ids[0].0, pack(&query_vector())],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
            params![gemma::ID, chunk_ids[1].0, pack(&query_vector())],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,NULL)",
            params![gemma::ID, chunk_ids[2].0],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (2, 1));

        // Flip doc 0 to unverified -> embedded drops to 1; flip back -> 2.
        conn.execute(
            "UPDATE item SET availability='unverified' WHERE id=?1",
            [chunk_ids[0].1],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (1, 1));
        conn.execute(
            "UPDATE item SET availability='local' WHERE id=?1",
            [chunk_ids[0].1],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (2, 1));

        // UPDATE vector NULL -> blob and blob -> NULL keep vectors & skipped exact.
        conn.execute(
            "UPDATE semantic_vector SET vector=?3 WHERE model=?1 AND chunk_id=?2",
            params![gemma::ID, chunk_ids[2].0, pack(&query_vector())],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (3, 0));
        conn.execute(
            "UPDATE semantic_vector SET vector=NULL WHERE model=?1 AND chunk_id=?2",
            params![gemma::ID, chunk_ids[2].0],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (2, 1));

        // Removing document_state subtracts live counts; re-inserting restores them.
        let saved_stamp: String = conn
            .query_row(
                "SELECT stamp FROM document_state WHERE id=?1",
                [chunk_ids[1].1],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute("DELETE FROM document_state WHERE id=?1", [chunk_ids[1].1])
            .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (1, 1));
        conn.execute(
            "INSERT INTO document_state(id,stamp) VALUES(?1,?2)",
            params![chunk_ids[1].1, saved_stamp],
        )
        .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (2, 1));

        // Simulate legacy 2-column semantic_vector_count without `skipped` column.
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS semantic_versioned_chunk_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_updated;
             DROP TRIGGER IF EXISTS semantic_versioned_item_availability_left;
             DROP TRIGGER IF EXISTS semantic_versioned_item_availability_entered;
             DROP TRIGGER IF EXISTS semantic_versioned_item_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_doc_state_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_doc_state_deleted;
             DROP TABLE semantic_vector_count;
             CREATE TABLE semantic_vector_count(model TEXT PRIMARY KEY, vectors INTEGER NOT NULL CHECK(vectors>=0)) WITHOUT ROWID;
             INSERT INTO semantic_vector_count VALUES((SELECT model FROM semantic_vector LIMIT 1), 2);",
        )
        .unwrap();
        assert!(!has_live_vector_count_schema(&conn).unwrap());
        // Read-only connection on legacy DB still computes exact (2, 1).
        let ro = crate::open_read(&db).unwrap();
        let legacy_cov = gemma_coverage(&ro).unwrap();
        assert_eq!(
            (legacy_cov.embedded_chunks, legacy_cov.skipped_chunks),
            (2, 1)
        );
        drop(ro);
        drop((conn, _lease));

        // Next open_write upgrades legacy table with `skipped` column, 11 triggers, and exact backfill.
        let (conn, _lease) = open_write(&db, false).unwrap();
        assert!(has_live_vector_count_schema(&conn).unwrap());
        let row: (i64, i64) = conn
            .query_row(
                "SELECT vectors, skipped FROM semantic_vector_count WHERE model=?1",
                [gemma::ID],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (2, 1));

        // Deleting a document with a skipped chunk decrements skipped back to 0.
        conn.execute("DELETE FROM document WHERE id=?1", [chunk_ids[2].1])
            .unwrap();
        let cov = gemma_coverage(&conn).unwrap();
        assert_eq!((cov.embedded_chunks, cov.skipped_chunks), (2, 0));

        drop((conn, _lease));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn batched_rank_model_and_rank_pairs_match_baseline_with_stale_pdf_and_missing_vectors() {
        const DIMS: usize = 32;
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-sem-parity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let db = root.join("index.sqlite");
        let (mut writer, _lease) = open_write(&db, false).unwrap();
        writer
            .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY;")
            .unwrap();
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            pdf_helper_policy: Some(PdfHelperPolicy::Bundled),
            ..Scope::default()
        };
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();
        writer
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS pdf_page(
                    document_id INTEGER NOT NULL,
                    page INTEGER NOT NULL,
                    start_byte INTEGER NOT NULL,
                    end_byte INTEGER NOT NULL
                );",
            )
            .unwrap();

        let model_id = "parity-model@32";
        let mut query = vec![0.0_f32; DIMS];
        query[0] = 1.0;

        let make_vec = |alpha: f32, dim_idx: usize| -> Vec<f32> {
            let mut v = vec![0.0_f32; DIMS];
            v[0] = alpha;
            v[1 + (dim_idx % (DIMS - 1))] = (1.0 - alpha * alpha).max(0.0).sqrt();
            v
        };

        let tx = writer.transaction().unwrap();
        // Doc 1: PDF with two pages and multi-byte UTF-8 snippet on page 2.
        let pdf_path = docs.join("report.pdf");
        let pdf_body =
            "Page one intro text.\nPage two résumé quarterly metrics and forecast details.";
        let p2_start = pdf_body.find("Page two").unwrap();
        tx.execute(
            "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES(1,?1,'report.pdf','file','local','report.pdf','','',?2,10)",
            params![pdf_path.to_str().unwrap(), pdf_path.to_str().unwrap().to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document(id,body,normalized) VALUES(1,?1,?2)",
            params![pdf_body, pdf_body.to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document_state(id,stamp) VALUES(1,'1:2:100:10:0:pdf-v1')",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pdf_page(document_id,page,start_byte,end_byte) VALUES(1,1,0,?1)",
            [p2_start as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pdf_page(document_id,page,start_byte,end_byte) VALUES(1,2,?1,?2)",
            params![p2_start as i64, pdf_body.len() as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(101,1,?1,?2)",
            params![p2_start as i64, pdf_body.len() as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,101,?2)",
            params![model_id, pack(&make_vec(0.95, 1))],
        )
        .unwrap();

        // Doc 2: Has BOTH a short chunk (higher score) and a substantive chunk -> short chunk must be skipped.
        let doc2_path = docs.join("mixed.txt");
        let doc2_body =
            "Title\n\nSubstantive paragraph body with plenty of detail for semantic ranking.";
        tx.execute(
            "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES(2,?1,'mixed.txt','file','local','mixed.txt','','',?2,11)",
            params![doc2_path.to_str().unwrap(), doc2_path.to_str().unwrap().to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document(id,body,normalized) VALUES(2,?1,?2)",
            params![doc2_body, doc2_body.to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document_state(id,stamp) VALUES(2,'1:3:100:11:0:text-v1')",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(102,2,0,5)",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,102,?2)",
            params![model_id, pack(&make_vec(0.99, 2))],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(103,2,7,?1)",
            [doc2_body.len() as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,103,?2)",
            params![model_id, pack(&make_vec(0.91, 3))],
        )
        .unwrap();

        // Doc 3: Only has a short chunk -> must be kept.
        let doc3_path = docs.join("short_only.txt");
        let doc3_body = "Brief note";
        tx.execute(
            "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES(3,?1,'short_only.txt','file','local','short_only.txt','','',?2,12)",
            params![doc3_path.to_str().unwrap(), doc3_path.to_str().unwrap().to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document(id,body,normalized) VALUES(3,?1,?2)",
            params![doc3_body, doc3_body.to_lowercase()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO document_state(id,stamp) VALUES(3,'1:4:10:12:0:text-v1')",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(104,3,0,?1)",
            [doc3_body.len() as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,104,?2)",
            params![model_id, pack(&make_vec(0.90, 4))],
        )
        .unwrap();

        // Docs 4 & 5: Exact tie on score -> must tie-break by path ascending (a_tie.txt before b_tie.txt).
        for &(id, chunk_id, fname) in
            &[(4_i64, 105_i64, "b_tie.txt"), (5_i64, 106_i64, "a_tie.txt")]
        {
            let p = docs.join(fname);
            let body = format!("Substantive tie-breaker document content for {fname}.");
            tx.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'file','local',?3,'','',?4,13)",
                params![id, p.to_str().unwrap(), fname, p.to_str().unwrap().to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)",
                params![id, body, body.to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document_state(id,stamp) VALUES(?1,'1:5:50:13:0:text-v1')",
                [id],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(?1,?2,0,?3)",
                params![chunk_id, id, body.len() as i64],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
                params![model_id, chunk_id, pack(&make_vec(0.88, 5))],
            )
            .unwrap();
        }

        // Docs 6..=15: Additional substantive docs (including stale/unavailable rows for rank_pairs follow-up).
        for idx in 6_i64..=15 {
            let fname = format!("extra_{idx:02}.txt");
            let p = docs.join(&fname);
            let body = format!("Substantive extra document body number {idx:02} for hydration.");
            let avail = if idx == 6 { "unverified" } else { "local" };
            tx.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'file',?4,?3,'','',?5,?1)",
                params![idx, p.to_str().unwrap(), fname, avail, p.to_str().unwrap().to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)",
                params![idx, body, body.to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document_state(id,stamp) VALUES(?1,'1:6:60:14:0:text-v1')",
                [idx],
            )
            .unwrap();
            let chunk_id = 200 + idx;
            tx.execute(
                "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(?1,?2,0,?3)",
                params![chunk_id, idx, body.len() as i64],
            )
            .unwrap();
            let alpha = 0.85 - (idx as f32) * 0.01;
            tx.execute(
                "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
                params![model_id, chunk_id, pack(&make_vec(alpha, idx as usize))],
            )
            .unwrap();
        }
        // Background low-cosine docs so adaptive_floor stays at corpus_min_cosine.
        for idx in 16_i64..=80 {
            let fname = format!("bg_{idx:02}.txt");
            let p = docs.join(&fname);
            let body = format!("Background substantive document body number {idx:02} unrelated.");
            tx.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'file','local',?3,'','',?4,?1)",
                params![idx, p.to_str().unwrap(), fname, p.to_str().unwrap().to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)",
                params![idx, body, body.to_lowercase()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document_state(id,stamp) VALUES(?1,'1:7:60:15:0:text-v1')",
                [idx],
            )
            .unwrap();
            let chunk_id = 200 + idx;
            tx.execute(
                "INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(?1,?2,0,?3)",
                params![chunk_id, idx, body.len() as i64],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
                params![model_id, chunk_id, pack(&make_vec(0.05, idx as usize))],
            )
            .unwrap();
        }
        tx.commit().unwrap();

        let reader = crate::open_read(&db).unwrap();
        let mut cache = QuantizedMatrixCache::<Paragraph>::default();
        let hits = read_snapshot(&reader, |snapshot| {
            rank_model(snapshot, model_id, DIMS, &query, 10, &mut cache)
        })
        .unwrap();

        // Verify PDF page + UTF-8 snippet, short-chunk skip, short-only keep, and tie-break order.
        assert_eq!(hits[0].name, "report.pdf");
        assert_eq!(hits[0].pdf_page, Some(2));
        assert_eq!(
            hits[0].snippet.as_deref(),
            Some("Page two résumé quarterly metrics and forecast details.")
        );
        assert_eq!(hits[1].name, "mixed.txt");
        assert_eq!(
            hits[1].snippet.as_deref(),
            Some("Substantive paragraph body with plenty of detail for semantic ranking.")
        );
        assert_eq!(hits[2].name, "short_only.txt");
        assert_eq!(hits[3].name, "a_tie.txt");
        assert_eq!(hits[4].name, "b_tie.txt");
        assert_eq!(hits[3].score, hits[4].score);

        // Verify missing / malformed vector falls back to Stage 1 approximate score.
        let approx_vec = make_vec(0.95, 1);
        let malformed_chunk = 101_i64;
        writer
            .execute(
                "UPDATE semantic_vector SET vector=?1 WHERE model=?2 AND chunk_id=?3",
                params![vec![1u8, 2, 3], model_id, malformed_chunk],
            )
            .unwrap();
        let scores_map = read_snapshot(&reader, |snapshot| {
            fetch_exact_semantic_scores(snapshot, model_id, &[101, 103, 999_999], &query)
        })
        .unwrap();
        assert!(
            !scores_map.contains_key(&malformed_chunk),
            "malformed blob must be omitted so Stage 1 score is preserved"
        );
        assert!(
            !scores_map.contains_key(&999_999),
            "missing chunk must be omitted so Stage 1 score is preserved"
        );
        assert!(scores_map.contains_key(&103));
        // Restore valid vector for chunk 101.
        writer
            .execute(
                "UPDATE semantic_vector SET vector=?1 WHERE model=?2 AND chunk_id=?3",
                params![pack(&approx_vec), model_id, malformed_chunk],
            )
            .unwrap();

        // Verify rank_pairs follow-up hydration batching when top candidates are stale or unavailable:
        // Build Paragraph list where rank 0 has stale path, rank 1 is unverified (doc 6), and ranks 2..5 are valid.
        let paragraphs = [
            Paragraph {
                document: 1,
                chunk: 101,
                path: docs.join("moved_report.pdf").to_string_lossy().into(),
                bytes: 50,
            },
            Paragraph {
                document: 6,
                chunk: 206,
                path: docs.join("extra_06.txt").to_string_lossy().into(),
                bytes: 50,
            },
            Paragraph {
                document: 2,
                chunk: 103,
                path: doc2_path.to_string_lossy().into(),
                bytes: 50,
            },
            Paragraph {
                document: 3,
                chunk: 104,
                path: doc3_path.to_string_lossy().into(),
                bytes: 10,
            },
            Paragraph {
                document: 5,
                chunk: 106,
                path: docs.join("a_tie.txt").to_string_lossy().into(),
                bytes: 50,
            },
        ];
        // Request limit=2: first batch of 2 yields 0 valid hits (stale path + wrong doc/unverified),
        // so rank_pairs must fetch a follow-up batch and return [mixed.txt, short_only.txt] in exact rank order.
        let hydrated = read_snapshot(&reader, |snapshot| {
            rank_pairs(
                snapshot,
                [
                    (&paragraphs[0], 0.99),
                    (&paragraphs[1], 0.98),
                    (&paragraphs[2], 0.95),
                    (&paragraphs[3], 0.92),
                    (&paragraphs[4], 0.90),
                ],
                2,
                "semantic_candidate",
                |_| true,
            )
        })
        .unwrap();
        let hydrated_names: Vec<&str> = hydrated.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(hydrated_names, vec!["mixed.txt", "short_only.txt"]);
        assert_eq!(hydrated[0].score, Some(f64::from(0.95_f32)));
        assert_eq!(hydrated[1].score, Some(f64::from(0.92_f32)));

        drop(reader);
        drop((writer, _lease));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stage2_rescoring_and_hydration_execute_o1_sqlite_queries_across_limits() {
        use rusqlite::ffi;
        use std::ffi::{CStr, c_char, c_int, c_void};

        #[derive(Default)]
        struct StmtCounts {
            total: usize,
            sub_check: usize,
            vec_fetch: usize,
            hydrate: usize,
        }

        unsafe extern "C" fn count_stmts(
            _mask: u32,
            ctx: *mut c_void,
            _stmt: *mut c_void,
            sql: *mut c_void,
        ) -> c_int {
            if !ctx.is_null() && !sql.is_null() {
                let counts = unsafe { &mut *ctx.cast::<StmtCounts>() };
                let s = unsafe { CStr::from_ptr(sql.cast::<c_char>()) }.to_string_lossy();
                counts.total += 1;
                if s.contains("FROM semantic_chunk WHERE") {
                    counts.sub_check += 1;
                } else if s.contains("FROM semantic_vector") {
                    counts.vec_fetch += 1;
                } else if s.contains("FROM semantic_chunk c JOIN document d") {
                    counts.hydrate += 1;
                }
            }
            0
        }
        struct TraceGuard(*mut ffi::sqlite3);
        impl Drop for TraceGuard {
            fn drop(&mut self) {
                unsafe {
                    ffi::sqlite3_trace_v2(self.0, 0, None, std::ptr::null_mut());
                }
            }
        }

        for &(label, rows, expect_ivf) in
            &[("ivf", 4_200usize, true), ("non_ivf", 1_000usize, false)]
        {
            const DIMS: usize = 32;
            let root = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("lumen-sem-o1-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let docs = root.join("docs");
            fs::create_dir_all(&docs).unwrap();
            let db = root.join("index.sqlite");
            let (mut writer, _lease) = open_write(&db, false).unwrap();
            let scope = Scope {
                roots: vec![docs.clone()],
                documents: true,
                content_roots: Some(vec![docs.clone()]),
                ..Scope::default()
            };
            writer
                .execute(
                    "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                    [serde_json::to_string(&scope).unwrap()],
                )
                .unwrap();

            let model_id = "o1-test-model@32";
            let mut query = vec![0.0_f32; DIMS];
            query[0] = 1.0;

            let mut seed = 0x5eed_cafe_2001_u64;
            let mut next_f32 = || -> f32 {
                seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = seed;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                let u = ((z ^ (z >> 31)) >> 40) as f32 / ((1_u32 << 24) as f32);
                u * 2.0 - 1.0
            };

            let tx = writer.transaction().unwrap();
            {
                let mut stmt_item = tx
                    .prepare(
                        "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                         VALUES(?1,?2,?3,'file','local',?3,'','',?4,?1)",
                    )
                    .unwrap();
                let mut stmt_doc = tx
                    .prepare("INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)")
                    .unwrap();
                let mut stmt_state = tx
                    .prepare("INSERT INTO document_state(id,stamp) VALUES(?1,'0:0:80:1:0:text-v1')")
                    .unwrap();
                let mut stmt_chunk = tx
                    .prepare("INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(?1,?2,?3,?4)")
                    .unwrap();
                let mut stmt_vec = tx
                    .prepare("INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)")
                    .unwrap();
                let mut next_chunk_id = 1_i64;
                for idx in 0..rows {
                    let doc_id = (idx + 1) as i64;
                    let name = format!("doc_{idx:04}.txt");
                    let path = docs.join(&name);
                    let path_s = path.to_str().unwrap();
                    let is_aligned = idx < 130;
                    let body = format!(
                        "Short header\n\nSubstantive document body text for semantic item {idx:04} with enough bytes."
                    );
                    stmt_item
                        .execute(params![doc_id, path_s, name, path_s.to_lowercase()])
                        .unwrap();
                    stmt_doc
                        .execute(params![doc_id, body, body.to_lowercase()])
                        .unwrap();
                    stmt_state.execute([doc_id]).unwrap();

                    let mut make_vec = |alpha: f32| {
                        let mut v: Vec<f32> = (0..DIMS).map(|_| next_f32()).collect();
                        v[0] = 0.0;
                        let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                        let beta = (1.0 - alpha * alpha).sqrt();
                        for x in &mut v {
                            *x = (*x / n) * beta;
                        }
                        v[0] = alpha;
                        pack(&v)
                    };

                    let sub_id = next_chunk_id;
                    next_chunk_id += 1;
                    stmt_chunk
                        .execute(params![sub_id, doc_id, 14_i64, body.len() as i64])
                        .unwrap();
                    let alpha = if is_aligned {
                        0.96 - (idx as f32) * 0.001
                    } else {
                        0.05
                    };
                    stmt_vec
                        .execute(params![model_id, sub_id, make_vec(alpha)])
                        .unwrap();

                    if is_aligned && idx % 2 == 0 {
                        let short_id = next_chunk_id;
                        next_chunk_id += 1;
                        stmt_chunk
                            .execute(params![short_id, doc_id, 0_i64, 12_i64])
                            .unwrap();
                        stmt_vec
                            .execute(params![model_id, short_id, make_vec(0.97)])
                            .unwrap();
                    }
                }
            }
            tx.commit().unwrap();
            drop((writer, _lease));

            let reader = crate::open_read(&db).unwrap();
            let mut cache = QuantizedMatrixCache::<Paragraph>::default();
            // Warm cache
            let warm = read_snapshot(&reader, |snapshot| {
                rank_model(snapshot, model_id, DIMS, &query, 16, &mut cache)
            })
            .unwrap();
            assert_eq!(warm.len(), 16);

            let measure = |limit: usize,
                           cache: &mut QuantizedMatrixCache<Paragraph>|
             -> (usize, StmtCounts) {
                let mut counts = StmtCounts::default();
                let handle = unsafe { reader.handle() };
                let guard = TraceGuard(handle);
                unsafe {
                    ffi::sqlite3_trace_v2(
                        handle,
                        ffi::SQLITE_TRACE_STMT,
                        Some(count_stmts),
                        (&raw mut counts).cast(),
                    );
                }
                let hits = read_snapshot(&reader, |snapshot| {
                    rank_model(snapshot, model_id, DIMS, &query, limit, cache)
                })
                .unwrap();
                drop(guard);
                (hits.len(), counts)
            };

            let (len_16, c16) = measure(16, &mut cache);
            let (len_100, c100) = measure(100, &mut cache);
            assert_eq!(len_16, 16, "{label}: expected 16 hits");
            assert_eq!(len_100, 100, "{label}: expected 100 hits");

            if expect_ivf {
                assert_eq!(c16.sub_check, 1, "{label} limit=16 sub_check");
                assert_eq!(c100.sub_check, 1, "{label} limit=100 sub_check");
            } else {
                assert_eq!(c16.sub_check, 0, "{label} limit=16 sub_check");
                assert_eq!(c100.sub_check, 0, "{label} limit=100 sub_check");
            }
            assert_eq!(c16.vec_fetch, 1, "{label} limit=16 vec_fetch");
            assert_eq!(c100.vec_fetch, 1, "{label} limit=100 vec_fetch");
            assert_eq!(c16.hydrate, 1, "{label} limit=16 hydrate");
            assert_eq!(c100.hydrate, 1, "{label} limit=100 hydrate");
            assert_eq!(
                c16.total, c100.total,
                "{label}: SQLite statement count must stay O(1) as limit grows 16 -> 100"
            );

            drop(reader);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn warm_images_preloads_image_matrix_without_loading_text_paragraphs_or_query() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-sem-warm-images-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let corpus = root.join("corpus");
        fs::create_dir_all(&corpus).unwrap();
        let doc = corpus.join("notes.txt");
        let img = corpus.join("deer.png");
        fs::write(&doc, "deer grazing in autumn forest").unwrap();
        fs::write(&img, "precomputed image fixture").unwrap();

        let db = root.join("index.db");
        crate::scan(
            &db,
            &crate::Scope {
                roots: vec![corpus.clone()],
                documents: true,
                content_roots: Some(vec![corpus.clone()]),
                ..crate::Scope::default()
            },
        )
        .unwrap();
        crate::index_content(&db, 16).unwrap();
        crate::image_scope(&db, Some(&corpus)).unwrap();

        let writer = Connection::open(&db).unwrap();
        let mut qvec = vec![0.0_f32; gemma::DIMENSIONS];
        qvec[0] = 1.0;
        let packed = crate::vector::pack(&qvec);
        let img_stamp = crate::diagnose::local_stamp(&img, false).unwrap();
        writer
            .execute(
                "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                params![
                    crate::IMAGE_MODEL_ID,
                    img_stamp,
                    packed,
                    img.to_str().unwrap()
                ],
            )
            .unwrap();
        drop(writer);

        let session = GemmaSearchSession::new_for_test(
            &db,
            GemmaQuery::Fixture(Box::new(|| {
                panic!("warm_images must not run query embedding inference")
            })),
            true,
        )
        .unwrap();
        assert!(!session.is_images_warm());
        assert_eq!(session.cached_matrix_bytes(), 0);

        session.warm_images().unwrap();
        assert!(session.is_images_warm());
        assert!(
            !session.text_state.lock().unwrap().matrix.is_loaded(),
            "warm_images must not eagerly load text paragraph matrix"
        );
        assert!(session.cached_matrix_bytes() > 0);
        assert_eq!(
            session
                .image_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .images
                .full_load_count(),
            1
        );

        // Subsequent search_images reuses the warm image cache with zero full reloads.
        *session.worker.lock().unwrap() = GemmaQuery::Fixture(Box::new(move || qvec.clone()));
        session
            .image_state
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .last_image_query = None;
        let hits = session.search_images("鹿", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "deer.png");
        assert_eq!(
            session
                .image_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .images
                .full_load_count(),
            1
        );

        drop(session);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn gemma_search_images_dynamic_limit_progressive_cache_and_blend_isolation() {
        use std::sync::{Arc, atomic::AtomicUsize};

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-img-dyn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let corpus = root.join("corpus");
        fs::create_dir_all(&corpus).unwrap();

        let mut img_specs: Vec<(PathBuf, Vec<f32>)> = Vec::with_capacity(725);
        for i in 0..260 {
            let p = corpus.join(format!("deer-{i:03}.png"));
            fs::write(&p, b"img").unwrap();
            let c = 0.99_f32 - (i as f32) * 0.0005;
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            v[0] = c;
            v[2] = (1.0 - c * c).sqrt();
            img_specs.push((p, v));
        }
        for j in 0..65 {
            let p = corpus.join(format!("sunset-{j:03}.png"));
            fs::write(&p, b"img").unwrap();
            let c = 0.98_f32 - (j as f32) * 0.001;
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            v[1] = c;
            v[2] = (1.0 - c * c).sqrt();
            img_specs.push((p, v));
        }
        for k in 0..400 {
            let p = corpus.join(format!("noise-{k:03}.png"));
            fs::write(&p, b"img").unwrap();
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            v[3] = 1.0;
            img_specs.push((p, v));
        }
        for d in 0..24 {
            let doc = corpus.join(format!("report-{d:02}.txt"));
            fs::write(&doc, format!("wildlife deer survey section {d}")).unwrap();
        }

        let db = root.join("index.db");
        crate::scan(
            &db,
            &crate::Scope {
                roots: vec![corpus.clone()],
                documents: true,
                content_roots: Some(vec![corpus.clone()]),
                ..crate::Scope::default()
            },
        )
        .unwrap();
        crate::index_content(&db, 64).unwrap();
        crate::image_scope(&db, Some(&corpus)).unwrap();

        let mut writer = Connection::open(&db).unwrap();
        {
            let tx = writer.transaction().unwrap();
            let mut doc_vec = vec![0.0_f32; gemma::DIMENSIONS];
            doc_vec[0] = 0.97;
            doc_vec[2] = (1.0 - 0.97_f32.powi(2)).sqrt();
            tx.execute_batch(SCHEMA).unwrap();
            tx.execute_batch(VERSIONED_SCHEMA).unwrap();
            tx.execute(
                "INSERT INTO semantic_chunk(document_id,start_byte,end_byte)
                 SELECT id,0,length(body) FROM document",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO semantic_vector SELECT ?1,id,?2 FROM semantic_chunk",
                params![gemma::ID, pack(&doc_vec)],
            )
            .unwrap();
            let mut stmt = tx
                .prepare("INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4")
                .unwrap();
            for (path, vec) in &img_specs {
                let stamp = crate::diagnose::local_stamp(path, false).unwrap();
                stmt.execute(params![
                    crate::IMAGE_MODEL_ID,
                    stamp,
                    pack(vec),
                    path.to_str().unwrap()
                ])
                .unwrap();
            }
            drop(stmt);
            tx.commit().unwrap();
        }
        drop(writer);

        let encode_calls = Arc::new(AtomicUsize::new(0));
        let encode_calls_cb = encode_calls.clone();
        let session = GemmaSearchSession::open_image_fixture_for_test(&db, move || {
            let call = encode_calls_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let mut v = vec![0.0_f32; gemma::DIMENSIONS];
            // Call 1: explicit search_images("deer", 48..500)
            // Call 2: explicit search_images("sunset", 240)
            // Call 3: evict_idle re-encode ("sunset")
            // Call 4: release_cached_matrices re-encode ("sunset")
            // Call 5: mixed search("deer", 20)
            if call == 1 || call == 5 {
                v[0] = 1.0;
            } else {
                v[1] = 1.0;
            }
            v
        })
        .unwrap();

        // 1. Progressive expansion 48 -> 96 -> 160 -> 240 -> 500 encodes ONLY ONCE!
        let h48 = session.search_images("deer", 48).unwrap();
        assert_eq!(h48.len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);

        let h96 = session.search_images("deer", 96).unwrap();
        assert_eq!(h96.len(), 96);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            h48.iter().map(|h| &h.path).collect::<Vec<_>>(),
            h96[..48].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let h160 = session.search_images("deer", 160).unwrap();
        assert_eq!(h160.len(), 160);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            h96.iter().map(|h| &h.path).collect::<Vec<_>>(),
            h160[..96].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let h240 = session.search_images("deer", 240).unwrap();
        assert_eq!(h240.len(), crate::MAX_IMAGE_RESULTS);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            h160.iter().map(|h| &h.path).collect::<Vec<_>>(),
            h240[..160].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let h500 = session.search_images("deer", 500).unwrap();
        assert_eq!(h500.len(), crate::MAX_IMAGE_RESULTS);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);

        // 2. Relevance-driven floor returns 65 (> 20, < 240) and drops all 660 low-similarity images.
        let sunset = session.search_images("sunset", 240).unwrap();
        assert_eq!(sunset.len(), 65);
        assert_eq!(encode_calls.load(Ordering::Acquire), 2);
        assert!(sunset.iter().all(|h| h.name.starts_with("sunset-")));

        // 3. evict_idle (when evicted) and release_cached_matrices clear last_image_query.
        assert!(!session.evict_idle(Duration::from_secs(3600)));
        assert_eq!(session.search_images("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 2);

        assert!(session.evict_idle(Duration::ZERO));
        assert_eq!(session.search_images("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 3);

        assert!(session.release_cached_matrices());
        assert_eq!(session.search_images("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 4);

        // 4. Ordinary mixed semantic search keeps blend_image_hits share cap unchanged (<= limit / 4).
        let mixed = session.search("deer", 20).unwrap();
        assert_eq!(mixed.len(), 20);
        let blended_images = mixed
            .iter()
            .filter(|h| h.matched_by == "image_embedding")
            .count();
        assert!(
            blended_images <= 20 / IMAGE_BLEND_DIVISOR,
            "mixed search must not flood text results with images: got {blended_images}"
        );

        drop(session);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn gemma_search_images_and_warm_never_block_behind_in_flight_text_reload() {
        use rusqlite::ffi;
        use std::sync::mpsc;

        struct TextReloadBarrier {
            paused_once: bool,
            entered_tx: mpsc::SyncSender<()>,
            release_rx: mpsc::Receiver<()>,
        }

        unsafe extern "C" fn pause_text_reload_in_txn(
            _: std::ffi::c_uint,
            ctx: *mut std::ffi::c_void,
            stmt: *mut std::ffi::c_void,
            _: *mut std::ffi::c_void,
        ) -> std::ffi::c_int {
            let db = unsafe { ffi::sqlite3_db_handle(stmt.cast()) };
            if unsafe { ffi::sqlite3_txn_state(db, c"main".as_ptr()) } == ffi::SQLITE_TXN_READ {
                let state = unsafe { &mut *ctx.cast::<TextReloadBarrier>() };
                if !state.paused_once {
                    state.paused_once = true;
                    let _ = state.entered_tx.send(());
                    let _ = state.release_rx.recv();
                }
            }
            0
        }

        struct TraceGuard(*mut ffi::sqlite3);
        impl Drop for TraceGuard {
            fn drop(&mut self) {
                unsafe {
                    ffi::sqlite3_trace_v2(self.0, 0, None, std::ptr::null_mut());
                }
            }
        }

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-gemma-no-hol-block-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let corpus = root.join("corpus");
        fs::create_dir_all(&corpus).unwrap();

        let doc = corpus.join("cycling-notes.txt");
        fs::write(
            &doc,
            "Mountain trail cycling expedition log and route notes.",
        )
        .unwrap();
        for i in 0..8 {
            let photo = corpus.join(format!("bike-{i:02}.png"));
            fs::write(&photo, b"resident-image").unwrap();
        }

        let db = root.join("index.db");
        crate::scan(
            &db,
            &crate::Scope {
                roots: vec![corpus.clone()],
                documents: true,
                content_roots: Some(vec![corpus.clone()]),
                ..crate::Scope::default()
            },
        )
        .unwrap();
        crate::index_content(&db, 16).unwrap();
        crate::image_scope(&db, Some(&corpus)).unwrap();

        let mut writer = Connection::open(&db).unwrap();
        {
            let tx = writer.transaction().unwrap();
            let qv = query_vector();
            tx.execute_batch(SCHEMA).unwrap();
            tx.execute_batch(VERSIONED_SCHEMA).unwrap();
            tx.execute(
                "INSERT INTO semantic_chunk(document_id,start_byte,end_byte)
                 SELECT id,0,length(body) FROM document",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO semantic_vector SELECT ?1,id,?2 FROM semantic_chunk",
                params![gemma::ID, pack(&qv)],
            )
            .unwrap();
            for i in 0..8 {
                let photo = corpus.join(format!("bike-{i:02}.png"));
                let stamp = crate::diagnose::local_stamp(&photo, false).unwrap();
                tx.execute(
                    "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                    params![
                        crate::IMAGE_MODEL_ID,
                        stamp,
                        pack(&qv),
                        photo.to_str().unwrap()
                    ],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        drop(writer);

        let session = GemmaSearchSession::open_image_fixture_for_test(&db, query_vector).unwrap();

        let (entered_tx, entered_rx) = mpsc::sync_channel::<()>(1);
        let (release_tx, release_rx) = mpsc::sync_channel::<()>(1);
        let mut barrier = TextReloadBarrier {
            paused_once: false,
            entered_tx,
            release_rx,
        };
        let text_handle = unsafe { session.text_state.lock().unwrap().conn.handle() };
        let trace_guard = TraceGuard(text_handle);
        unsafe {
            ffi::sqlite3_trace_v2(
                text_handle,
                ffi::SQLITE_TRACE_PROFILE,
                Some(pause_text_reload_in_txn),
                (&raw mut barrier).cast(),
            );
        }

        std::thread::scope(|scope| {
            // Thread 1 starts a cold `session.search(...)` and blocks mid-SQLite-reload inside `text_state`.
            let text_thread = scope.spawn(|| session.search("cycling route", 10).unwrap());

            // Wait deterministically until Thread 1 is genuinely holding `text_state` inside its SQLite read txn.
            entered_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("text search entered text_state SQLite reload");

            // While `text_state` is held by Thread 1:
            // 1. Keystroke non-blocking text search returns `None` immediately (0 stall).
            assert!(
                session
                    .try_search_nonblocking("cycling route", 10)
                    .is_none()
            );

            // 2. `warm_images`, `search_images`, progressive pagination, non-blocking image search,
            //    and `evict_idle` ALL complete immediately on the SAME `&GemmaSearchSession`!
            session.warm_images().unwrap();
            assert!(session.is_images_warm());

            let img_hits = session.search_images("骑车", 5).unwrap();
            assert_eq!(img_hits.len(), 5);
            assert!(
                img_hits
                    .iter()
                    .all(|h| h.matched_by == "image_embedding" && h.name.starts_with("bike-"))
            );

            let expanded = session.search_images("骑车", 48).unwrap();
            assert_eq!(expanded.len(), 8);

            let fast_lane = session
                .try_search_images_nonblocking("骑车", 8)
                .expect("warm image fast lane must not block behind text_state")
                .unwrap();
            assert_eq!(fast_lane.len(), 8);

            assert!(!session.evict_idle(Duration::from_secs(3600)));

            // Now release Thread 1's simulated 709 MB text reload and verify mixed search completes cleanly.
            release_tx.send(()).unwrap();
            let mixed_hits = text_thread.join().unwrap();
            assert!(
                mixed_hits.iter().any(|h| h.name == "cycling-notes.txt"),
                "expected paragraph hit after releasing text reload"
            );
            assert!(
                mixed_hits.iter().any(|h| h.matched_by == "image_embedding"),
                "expected blended image hit after releasing text reload"
            );
        });

        drop(trace_guard);
        drop(session);
        let _ = fs::remove_dir_all(&root);
    }
}
