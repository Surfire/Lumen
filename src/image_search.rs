use crate::{
    ContentCategory, GemmaModel, Hit, Scope, absolute,
    content::has_table,
    diagnose::{local_stamp, read_snapshot},
    gemma::DIMENSIONS,
    image_decode::{MAX_FILE_BYTES, supported_path, thumbnail},
    open_read, open_write, platform, saved_index_scope,
    semantic::GemmaQuery,
    vector::{
        DeltaOutcome, DeltaWatermark, QuantizedMatrix, QuantizedMatrixCache, SidecarRow,
        adaptive_floor, dot_blob_f32, fnv1a_64, pack, quantized_row_bytes, read_i64_le_stream,
        read_sidecar_str, read_sidecar_str_stream, sidecar_path_for, write_sidecar_str,
    },
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub const MODEL_ID: &str = "gemma2/image/imageio512-v1/q8_0/b11457/retrieval/768/l2/0531309472a6bc6f4b146c3736eee7795ec9db1903c25490d3c937490cef6dd8";
pub const MAX_IMAGE_RESULTS: usize = 240;
const MIN_IMAGE_VECTOR_BYTES: u64 = 32 * 1024 * 1024;
const BALANCED_MAX_IMAGE_VECTOR_BYTES: u64 = 256 * 1024 * 1024;
const MAX_IMAGE_VECTOR_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BATCH: usize = 16;
const DECODE_CONCURRENCY: usize = 4;
// A minimum cosine for this exact model, not an estimate of correctness.
const MIN_COSINE: f32 = 0.65;
const Z_THRESHOLD: f64 = 1.0;
const LEGACY_VECTOR_BYTES: i64 = (DIMENSIONS * 4) as i64;
const IMAGE_ITEM_WHERE: &str = "i.kind='file' AND i.availability IN ('local','provider_metadata_only') AND (substr(lower(i.path),-4) IN ('.png','.jpg') OR substr(lower(i.path),-5) IN ('.jpeg','.heic','.heif','.webp'))";
#[cfg(test)]
pub(crate) const CREATE_IMAGE_MTIME_INDEX: &str = "CREATE INDEX IF NOT EXISTS item_image_mtime ON item(mtime DESC, id DESC, path, kind, availability) WHERE kind='file' AND availability IN ('local','provider_metadata_only') AND (substr(lower(path),-4) IN ('.png','.jpg') OR substr(lower(path),-5) IN ('.jpeg','.heic','.heif','.webp'));";
const IMAGE_LIVE: &str = "FROM image_embedding e CROSS JOIN item i USING(id)
    WHERE e.model=?1 AND i.path>=?2 AND i.path<?3 AND i.kind='file'
    AND i.availability IN ('local','provider_metadata_only')
    AND typeof(e.vector)='blob' AND length(e.vector) IN (?4/2,?4)";
const IMAGE_COUNT_SQL: &str = "SELECT i.path FROM image_embedding e CROSS JOIN item i USING(id)
    WHERE e.model=?1 AND i.kind='file'
    AND i.availability IN ('local','provider_metadata_only')
    AND typeof(e.vector)='blob' AND length(e.vector) IN (?2/2,?2)";
pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS image_embedding(
        id INTEGER PRIMARY KEY, model TEXT NOT NULL, stamp TEXT NOT NULL, vector BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS image_skip(
        id INTEGER PRIMARY KEY, model TEXT NOT NULL, stamp TEXT NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS image_entry_deleted AFTER DELETE ON item
    BEGIN DELETE FROM image_embedding WHERE id=old.id; END;
    CREATE TRIGGER IF NOT EXISTS image_entry_moved AFTER UPDATE OF path, kind, availability ON item
    WHEN NEW.path != OLD.path OR NEW.kind != OLD.kind OR NEW.availability != OLD.availability
    BEGIN DELETE FROM image_embedding WHERE id=old.id; END;
    CREATE TRIGGER IF NOT EXISTS image_skip_deleted AFTER DELETE ON item
    BEGIN DELETE FROM image_skip WHERE id=old.id; END;
    CREATE TRIGGER IF NOT EXISTS image_skip_moved AFTER UPDATE OF path, kind, availability, mtime ON item
    WHEN NEW.path != OLD.path OR NEW.kind != OLD.kind OR NEW.availability != OLD.availability OR NEW.mtime != OLD.mtime
    BEGIN DELETE FROM image_skip WHERE id=old.id; END;
    CREATE INDEX IF NOT EXISTS item_image_mtime ON item(mtime DESC, id DESC, path, kind, availability) WHERE kind='file' AND availability IN ('local','provider_metadata_only') AND (substr(lower(path),-4) IN ('.png','.jpg') OR substr(lower(path),-5) IN ('.jpeg','.heic','.heif','.webp'));
";

pub(crate) fn image_limit_for_memory(ram_bytes: u64) -> i64 {
    let budget = match crate::platform::memory_tier_for_bytes(ram_bytes) {
        crate::platform::MemoryTier::Low => MIN_IMAGE_VECTOR_BYTES,
        crate::platform::MemoryTier::Balanced => {
            (ram_bytes / 100).clamp(MIN_IMAGE_VECTOR_BYTES, BALANCED_MAX_IMAGE_VECTOR_BYTES)
        }
        crate::platform::MemoryTier::High => {
            (ram_bytes / 100).clamp(MIN_IMAGE_VECTOR_BYTES, MAX_IMAGE_VECTOR_BYTES)
        }
    };
    (budget / (quantized_row_bytes(DIMENSIONS) as u64)) as i64
}

pub fn image_limit() -> i64 {
    image_limit_for_memory(crate::platform::effective_memory_bytes())
}

fn has_mtime_index(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='item_image_mtime')",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn ensure_schema(conn: &Connection) -> Result<()> {
    if !has_table(conn, "image_embedding")?
        || !has_table(conn, "image_skip")?
        || !has_mtime_index(conn)?
    {
        conn.execute_batch(SCHEMA)?;
    }
    Ok(())
}

/// Image rules derived from the one saved content scope: `content_roots`
/// gated by `content_filter.enable_images`. There is no separate image list.
#[derive(Debug, PartialEq, Eq)]
struct Rules {
    /// Non-nested UTF-8 content roots, ordered by their path range.
    roots: Vec<PathBuf>,
    names: Scope,
}

impl Rules {
    fn read(conn: &Connection) -> Result<Option<Self>> {
        if !has_table(conn, "image_embedding")? {
            return Ok(None);
        }
        Ok(saved_index_scope(conn)?.and_then(Self::from_scope))
    }

    fn from_scope(names: Scope) -> Option<Self> {
        if !names.documents || !names.content_filter.enable_images {
            return None;
        }
        let candidates: Vec<&PathBuf> = names
            .content_roots
            .iter()
            .flatten()
            .filter(|root| root.as_path() != Path::new("/") && root.to_str().is_some())
            .collect();
        let mut roots: Vec<PathBuf> = candidates
            .iter()
            .filter(|root| {
                !candidates
                    .iter()
                    .any(|other| other != *root && root.starts_with(other))
            })
            .map(|root| (*root).clone())
            .collect();
        let sep = std::path::MAIN_SEPARATOR;
        roots.sort_by_key(|root| format!("{}{sep}", root.to_string_lossy().trim_end_matches(sep)));
        roots.dedup();
        (!roots.is_empty()).then_some(Self { roots, names })
    }

    fn allows(&self, path: &Path) -> bool {
        supported_path(path)
            && self
                .roots
                .iter()
                .any(|root| path.starts_with(root) && path != root)
            && named_in(&self.names, path)
            && !self.names.content_filter.excludes(path, &self.roots)
            && self.names.content_filter.category(path) == Some(ContentCategory::Image)
    }

    /// Disjoint `[root<sep>, root<next>)` ranges in ascending path order.
    fn bounds(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let sep = std::path::MAIN_SEPARATOR;
        let next = char::from(sep as u8 + 1);
        self.roots.iter().filter_map(move |root| {
            let root = root.to_str()?.trim_end_matches(sep);
            Some((format!("{root}{sep}"), format!("{root}{next}")))
        })
    }

    fn strings(&self) -> Vec<String> {
        self.roots
            .iter()
            .filter_map(|root| root.to_str().map(str::to_owned))
            .collect()
    }
}

/// Add `root` to the explicit content roots unless already covered. A legacy
/// scope that indexed documents everywhere (`content_roots` unset) first keeps
/// that coverage as explicit roots, so adding a folder never narrows it.
fn add_content_root(scope: &mut Scope, root: PathBuf) {
    if scope.content_roots.is_none() && scope.documents {
        let mut seeded: Vec<PathBuf> = scope
            .roots
            .iter()
            .filter(|path| path.as_path() != Path::new("/"))
            .cloned()
            .collect();
        if scope.roots.is_empty() || scope.roots.iter().any(|path| path == Path::new("/")) {
            seeded.extend(
                scope
                    .allow
                    .iter()
                    .filter(|path| path.as_path() != Path::new("/"))
                    .cloned(),
            );
        }
        scope.content_roots = Some(seeded);
    }
    let roots = scope.content_roots.get_or_insert_with(Vec::new);
    if !roots.iter().any(|existing| root.starts_with(existing)) {
        roots.push(root);
    }
    scope.documents = true;
    scope.content_filter.enable_images = true;
}

fn named_in(scope: &Scope, path: &Path) -> bool {
    !crate::external::is_external(path)
        && scope.roots.iter().any(|root| path.starts_with(root))
        && scope.allows(path)
}

/// One-time migration of the retired `image_scope` table: its folder joins
/// `content_roots` and the legacy row is cleared, leaving one source of truth.
pub(crate) fn migrate_legacy_scope(conn: &mut Connection) -> Result<()> {
    const LEGACY: &str = "SELECT root FROM image_scope WHERE id=1 AND root IS NOT NULL";
    if !has_table(conn, "image_scope")?
        || conn
            .query_row(LEGACY, [], |r| r.get::<_, String>(0))
            .optional()?
            .is_none()
    {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(root) = tx
        .query_row(LEGACY, [], |r| r.get::<_, String>(0))
        .optional()?
    else {
        return Ok(());
    };
    if let Some(mut scope) = saved_index_scope(&tx)? {
        add_content_root(&mut scope, PathBuf::from(root));
        tx.execute(
            "UPDATE info SET value=?1 WHERE key='scope'",
            [serde_json::to_string(&scope)?],
        )?;
        // Force the next scope pass to seed content jobs for the merged folder.
        tx.execute("DELETE FROM info WHERE key='cloud_content_policy_v1'", [])?;
    }
    tx.execute("UPDATE image_scope SET root=NULL,epoch=epoch+1", [])?;
    tx.commit()?;
    Ok(())
}

/// File metadata already obtained by the name scanner. Bulk directory reads
/// report seconds and (for local files) length, while direct events have a full stamp.
pub(super) enum Observation {
    Exact(String),
    Bulk { mtime: i64, size_bytes: i64 },
}

impl Observation {
    fn matches(&self, stored: &str) -> bool {
        match self {
            Self::Exact(stamp) => crate::index::stamp_matches(stored, stamp),
            Self::Bulk { mtime, size_bytes } => {
                let mut parts = stored.split(':').skip(2);
                let size = parts.next().and_then(|v| v.parse::<i64>().ok());
                let seconds = parts.next().and_then(|v| v.parse::<i64>().ok());
                seconds == Some(*mtime) && (*size_bytes < 0 || size == Some(*size_bytes))
            }
        }
    }
}

/// Remove outdated vectors in the same transaction as the observed file.
/// Otherwise they count as complete forever even though search rejects the stamp.
pub(super) fn observe(conn: &Connection, id: i64, observation: &Observation) -> Result<bool> {
    let stale = conn
        .prepare_cached("SELECT stamp FROM image_embedding WHERE id=?1")?
        .query_row([id], |row| {
            Ok(!observation.matches(row.get_ref(0)?.as_str()?))
        })
        .optional()?
        .unwrap_or(false);
    if stale {
        conn.prepare_cached("DELETE FROM image_embedding WHERE id=?1")?
            .execute([id])?;
    }
    Ok(stale)
}

/// Drop image vectors the given scope no longer covers (inside the caller's
/// scope transaction).
pub(crate) fn prune(conn: &Connection, scope: &Scope) -> Result<()> {
    if !has_table(conn, "image_embedding")? {
        return Ok(());
    }
    let rules = Rules::from_scope(scope.clone());
    let doomed: Vec<i64> = {
        let mut stmt =
            conn.prepare("SELECT e.id,i.path FROM image_embedding e LEFT JOIN item i USING(id)")?;
        let mut rows = stmt.query([])?;
        let mut doomed = Vec::new();
        while let Some(row) = rows.next()? {
            let path: Option<String> = row.get(1)?;
            if !path.is_some_and(|path| rules.as_ref().is_some_and(|r| r.allows(Path::new(&path))))
            {
                doomed.push(row.get(0)?);
            }
        }
        doomed
    };
    let mut delete = conn.prepare_cached("DELETE FROM image_embedding WHERE id=?1")?;
    for id in doomed {
        delete.execute([id])?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct ImageScopeStatus {
    root: Option<String>,
    roots: Vec<String>,
    vectors: i64,
}

/// Inspect the image-enabled content folders and stored vector count without changing the database.
pub fn image_status(database: &Path) -> Result<ImageScopeStatus> {
    let conn = open_read(database)?;
    let snapshot = conn.unchecked_transaction()?;
    let Some(rules) = Rules::read(&snapshot)? else {
        return Ok(ImageScopeStatus {
            root: None,
            roots: Vec::new(),
            vectors: 0,
        });
    };
    let vectors = count_images(&snapshot, &rules)?;
    let roots = rules.strings();
    Ok(ImageScopeStatus {
        root: roots.first().cloned(),
        roots,
        vectors,
    })
}

/// Compatibility adapter for `image-scope`: add a folder to `content_roots`
/// with images enabled, or turn image vectors off. No file bytes are read.
pub fn image_scope(database: &Path, root: Option<&Path>) -> Result<ImageScopeStatus> {
    let database = absolute(database)?;
    let requested = root
        .map(|path| -> Result<PathBuf> {
            #[cfg(target_os = "macos")]
            let _io = platform::NoMaterialization::enter()?;
            let names =
                saved_index_scope(&open_read(&database)?)?.context("no filename index scope")?;
            let path = platform::filesystem_spelling(&absolute(path)?);
            ensure!(
                path != Path::new("/")
                    && named_in(&names, &path)
                    && local_stamp(&path, true).is_some(),
                "choose a readable local image folder within the saved filename scope"
            );
            ensure!(
                path.to_str().is_some(),
                "image folder path is not valid UTF-8"
            );
            Ok(path)
        })
        .transpose()?;
    crate::content::update_scope(&database, |scope| {
        match &requested {
            Some(path) => add_content_root(scope, path.clone()),
            None => scope.content_filter.enable_images = false,
        }
        Ok(())
    })?;
    let mut status = image_status(&database)?;
    if let Some(path) = requested {
        status.root = path.to_str().map(str::to_owned);
    }
    Ok(status)
}

fn count_images(conn: &Connection, rules: &Rules) -> Result<i64> {
    let mut stmt = conn.prepare_cached(IMAGE_COUNT_SQL)?;
    let mut rows = stmt.query(params![MODEL_ID, LEGACY_VECTOR_BYTES])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += i64::from(rules.allows(Path::new(row.get_ref(0)?.as_str()?)));
    }
    Ok(count)
}

#[derive(Serialize)]
pub struct ImageCoverage {
    pub enabled: bool,
    pub vectors: i64,
    pub pending: bool,
    pub limited: bool,
    pub vector_limit: i64,
}

fn read_has_vectors(conn: &Connection) -> Result<bool> {
    let Some(rules) = Rules::read(conn)? else {
        return Ok(false);
    };
    let mut stmt = conn.prepare_cached(IMAGE_COUNT_SQL)?;
    let mut rows = stmt.query(params![MODEL_ID, LEGACY_VECTOR_BYTES])?;
    while let Some(row) = rows.next()? {
        if rules.allows(Path::new(row.get_ref(0)?.as_str()?)) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn has_vectors(conn: &Connection) -> Result<bool> {
    if conn.is_autocommit() {
        read_snapshot(conn, read_has_vectors)
    } else {
        read_has_vectors(conn)
    }
}

/// Fast O(1) check whether at least one in-scope image vector is stored in `database`.
pub fn has_image_vectors(database: &Path) -> Result<bool> {
    let conn = open_read(database)?;
    has_vectors(&conn)
}

fn bounds_clause(bounds: &[(String, String)], values: &mut Vec<rusqlite::types::Value>) -> String {
    let mut clauses = Vec::with_capacity(bounds.len());
    for (lower, upper) in bounds {
        let lo = values.len() + 1;
        let hi = lo + 1;
        clauses.push(format!("(i.path>=?{lo} AND i.path<?{hi})"));
        values.push(lower.clone().into());
        values.push(upper.clone().into());
    }
    clauses.join(" OR ")
}

fn build_pending_query(
    bounds: &[(String, String)],
    use_mtime_index: bool,
    has_embeddings: bool,
    has_skip: bool,
) -> (String, Vec<rusqlite::types::Value>) {
    let indexed_by = if use_mtime_index {
        " INDEXED BY item_image_mtime"
    } else {
        ""
    };
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    let mut extra_filters = String::new();
    if has_embeddings || has_skip {
        values.push(MODEL_ID.to_owned().into());
    }
    if has_embeddings {
        values.push(LEGACY_VECTOR_BYTES.into());
        extra_filters.push_str(
            " AND NOT EXISTS(SELECT 1 FROM image_embedding e WHERE e.id=i.id AND e.model=?1 AND typeof(e.vector)='blob' AND length(e.vector) IN (?2/2,?2))",
        );
    }
    if has_skip {
        extra_filters
            .push_str(" AND NOT EXISTS(SELECT 1 FROM image_skip s WHERE s.id=i.id AND s.model=?1)");
    }
    let bounds_sql = bounds_clause(bounds, &mut values);
    let sql = format!(
        "SELECT i.path FROM item i{indexed_by} WHERE {IMAGE_ITEM_WHERE} AND ({bounds_sql}){extra_filters}"
    );
    (sql, values)
}

fn has_pending_images(conn: &Connection, rules: &Rules, has_embeddings: bool) -> Result<bool> {
    let bounds: Vec<(String, String)> = rules.bounds().collect();
    if bounds.is_empty() {
        return Ok(false);
    }
    let has_skip = has_table(conn, "image_skip")?;
    let (sql, values) =
        build_pending_query(&bounds, has_mtime_index(conn)?, has_embeddings, has_skip);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(values))?;
    while let Some(row) = rows.next()? {
        if rules.allows(Path::new(row.get_ref(0)?.as_str()?)) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn coverage(conn: &Connection) -> Result<ImageCoverage> {
    coverage_with_limit(conn, image_limit())
}

fn coverage_with_limit(conn: &Connection, vector_limit: i64) -> Result<ImageCoverage> {
    let Some(rules) = saved_index_scope(conn)?.and_then(Rules::from_scope) else {
        return Ok(ImageCoverage {
            enabled: false,
            vectors: 0,
            pending: false,
            limited: false,
            vector_limit,
        });
    };
    let has_embeddings = has_table(conn, "image_embedding")?;
    let (vectors, total_stored) = if has_embeddings {
        let vectors = count_images(conn, &rules)?;
        let total: i64 =
            conn.query_row("SELECT count(*) FROM image_embedding", [], |r| r.get(0))?;
        (vectors, total)
    } else {
        (0, 0)
    };
    let pending = has_pending_images(conn, &rules, has_embeddings)?;
    let limited = pending && total_stored >= vector_limit;
    Ok(ImageCoverage {
        enabled: true,
        vectors,
        pending,
        limited,
        vector_limit,
    })
}

fn format_cursor(mtime: i64, id: i64) -> String {
    format!("mtime:{mtime}:{id}")
}

fn parse_cursor(after: Option<&str>) -> Result<Option<(i64, i64)>> {
    let Some(after) = after.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(rest) = after.strip_prefix("mtime:") else {
        bail!("invalid image cursor");
    };
    let Some((mtime, id)) = rest.split_once(':') else {
        bail!("invalid image cursor");
    };
    let mtime: i64 = mtime
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid image cursor"))?;
    let id: i64 = id
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid image cursor"))?;
    Ok(Some((mtime, id)))
}

fn build_batch_query(
    bounds: &[(String, String)],
    use_mtime_index: bool,
    has_skip: bool,
    cursor: Option<(i64, i64)>,
    limit: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    let indexed_by = if use_mtime_index {
        " INDEXED BY item_image_mtime"
    } else {
        ""
    };
    let mut values: Vec<rusqlite::types::Value> =
        vec![MODEL_ID.to_owned().into(), LEGACY_VECTOR_BYTES.into()];
    let bounds_sql = bounds_clause(bounds, &mut values);
    let skip_sql = if has_skip {
        " AND NOT EXISTS(SELECT 1 FROM image_skip s WHERE s.id=i.id AND s.model=?1)"
    } else {
        ""
    };
    let cursor_sql = if let Some((cursor_mtime, cursor_id)) = cursor {
        let m = values.len() + 1;
        let id = m + 1;
        values.push(cursor_mtime.into());
        values.push(cursor_id.into());
        format!(" AND i.mtime<=?{m} AND (i.mtime<?{m} OR (i.mtime=?{m} AND i.id<?{id}))")
    } else {
        String::new()
    };
    let limit_idx = values.len() + 1;
    values.push((limit as i64).into());
    let sql = format!(
        "SELECT i.id,i.path,i.mtime,CASE WHEN e.model=?1 AND typeof(e.vector)='blob'
            AND length(e.vector) IN (?2/2,?2) THEN e.stamp END,e.id IS NOT NULL
         FROM item i{indexed_by} LEFT JOIN image_embedding e ON i.id=e.id
         WHERE {IMAGE_ITEM_WHERE}
           AND ({bounds_sql}){skip_sql}{cursor_sql}
         ORDER BY i.mtime DESC, i.id DESC LIMIT ?{limit_idx}"
    );
    (sql, values)
}

#[derive(Serialize)]
pub struct ImageBatch {
    pub model_id: &'static str,
    pub processed: usize,
    pub indexed: usize,
    pub reused: usize,
    pub skipped: usize,
    pub limited: bool,
    pub next_after: Option<String>,
}

trait ImageEncoder {
    fn encode_image_bytes(&mut self, bytes: &[u8]) -> Result<Vec<f32>>;

    fn encode_image_batch(
        &mut self,
        images: &[&[u8]],
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<Option<Vec<f32>>>> {
        let mut vectors = Vec::with_capacity(images.len());
        for bytes in images {
            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                vectors.resize_with(images.len(), || None);
                break;
            }
            vectors.push(Some(self.encode_image_bytes(bytes)?));
        }
        Ok(vectors)
    }
}

impl ImageEncoder for crate::gemma::GemmaWorker {
    fn encode_image_bytes(&mut self, bytes: &[u8]) -> Result<Vec<f32>> {
        self.encode_image(bytes)
    }

    fn encode_image_batch(
        &mut self,
        images: &[&[u8]],
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<Option<Vec<f32>>>> {
        self.encode_images(images, stop)
    }
}

pub fn image_batch(
    database: &Path,
    model: &GemmaModel,
    projector: &Path,
    after: Option<&str>,
    max: usize,
) -> Result<ImageBatch> {
    ensure!(
        (1..=MAX_BATCH).contains(&max),
        "image batch size must be 1 through {MAX_BATCH}"
    );
    let database = absolute(database)?;
    let reader = open_read(&database)?;
    let mut writer = None;
    let mut worker = None;
    let mut connect = Some(|| model.start_images(projector));
    let (batch, _) = image_batch_step(
        &database,
        &reader,
        &mut writer,
        &mut connect,
        &mut worker,
        after,
        max,
        None,
        None,
        false,
    )?;
    Ok(batch
        .expect("non-streaming batch always returns a result")
        .0)
}

#[allow(clippy::too_many_arguments)]
fn image_batch_step<E: ImageEncoder>(
    database: &Path,
    reader: &Connection,
    writer: &mut Option<Connection>,
    connect: &mut Option<impl FnOnce() -> Result<E>>,
    worker: &mut Option<E>,
    after: Option<&str>,
    max: usize,
    expected_rules: Option<&Rules>,
    stop: Option<&AtomicBool>,
    yield_on_scope_change: bool,
) -> Result<(Option<(ImageBatch, Rules)>, bool)> {
    let snapshot = reader.unchecked_transaction()?;
    let current_rules = Rules::read(&snapshot)?;
    if let Some(expected) = expected_rules
        && current_rules.as_ref() != Some(expected)
    {
        return Ok((None, true));
    }
    let rules = current_rules.context("choose a folder with image-scope first")?;
    let cursor = parse_cursor(after)?;
    let limit = image_limit();
    let available = limit
        - snapshot.query_row("SELECT count(*) FROM image_embedding", [], |r| {
            r.get::<_, i64>(0)
        })?;
    let bounds: Vec<(String, String)> = rules.bounds().collect();
    let rows = if bounds.is_empty() {
        Vec::new()
    } else {
        let (sql, values) = build_batch_query(
            &bounds,
            has_mtime_index(&snapshot)?,
            has_table(&snapshot, "image_skip")?,
            cursor,
            max + 1,
        );
        let mut stmt = snapshot.prepare(&sql)?;
        stmt.query_map(rusqlite::params_from_iter(values), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    drop(snapshot);
    let total_rows = rows.len();

    enum DecodeState {
        Pending,
        Failed { cache_skip: bool },
        Thumbnail(Vec<u8>),
    }

    enum RowOutcome {
        Reused,
        Skipped {
            skip_stamp: Option<String>,
            limited: bool,
        },
        Ready {
            path: String,
            stamp: String,
            decode: DecodeState,
            packed: Option<Vec<u8>>,
        },
    }

    struct PreflightRow {
        id: i64,
        mtime: i64,
        outcome: RowOutcome,
    }

    // Phase 1: sequential DB/rule preflight over up to `max` rows.
    let mut outcomes = Vec::with_capacity(total_rows.min(max));
    let mut ready_indices = Vec::new();
    let mut planned_new: i64 = 0;
    let mut stopped = false;
    for (idx, (id, path, mtime, prior, occupied)) in rows.into_iter().take(max).enumerate() {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            if idx == 0 {
                return Ok((None, true));
            }
            stopped = true;
            break;
        }
        if Rules::read(reader)?.as_ref() != Some(&rules) {
            if yield_on_scope_change {
                return Ok((None, true));
            }
            bail!("image or filename scope changed; retry the batch");
        }
        let source = Path::new(&path);
        if !rules.allows(source) {
            outcomes.push(PreflightRow {
                id,
                mtime,
                outcome: RowOutcome::Skipped {
                    skip_stamp: None,
                    limited: false,
                },
            });
            continue;
        }
        let Some(stamp) = local_stamp(source, false) else {
            let transient = is_transient_metadata_error(source);
            outcomes.push(PreflightRow {
                id,
                mtime,
                outcome: RowOutcome::Skipped {
                    skip_stamp: (!transient).then(|| format!("unreadable:{mtime}")),
                    limited: false,
                },
            });
            continue;
        };
        if prior
            .as_deref()
            .is_some_and(|prior| crate::index::stamp_matches(prior, &stamp))
        {
            outcomes.push(PreflightRow {
                id,
                mtime,
                outcome: RowOutcome::Reused,
            });
            continue;
        }
        if !occupied && planned_new >= available {
            outcomes.push(PreflightRow {
                id,
                mtime,
                outcome: RowOutcome::Skipped {
                    skip_stamp: None,
                    limited: true,
                },
            });
            continue;
        }
        planned_new += i64::from(!occupied);
        ready_indices.push(outcomes.len());
        outcomes.push(PreflightRow {
            id,
            mtime,
            outcome: RowOutcome::Ready {
                path,
                stamp,
                decode: DecodeState::Pending,
                packed: None,
            },
        });
    }

    // Phase 2: parallel checked local read + ImageIO thumbnail decode (up to 4 threads).
    let decoded_states =
        if !ready_indices.is_empty() && !stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            let decode_targets: Vec<(&str, &str)> = ready_indices
                .iter()
                .map(|&row_idx| match &outcomes[row_idx].outcome {
                    RowOutcome::Ready { path, stamp, .. } => (path.as_str(), stamp.as_str()),
                    _ => unreachable!("ready_indices only references Ready rows"),
                })
                .collect();
            let next = AtomicUsize::new(0);
            let decoded: Mutex<Vec<Option<DecodeState>>> =
                Mutex::new((0..decode_targets.len()).map(|_| None).collect());
            let workers = decode_targets.len().min(DECODE_CONCURRENCY);
            thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        loop {
                            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                                break;
                            }
                            let idx = next.fetch_add(1, Ordering::AcqRel);
                            if idx >= decode_targets.len() {
                                break;
                            }
                            let (path, stamp) = decode_targets[idx];
                            let state = match platform::read_local_checked(
                                Path::new(path),
                                MAX_FILE_BYTES,
                                Some(stamp),
                            ) {
                                Ok(bytes) => match thumbnail(&bytes) {
                                    Some(thumb) => DecodeState::Thumbnail(thumb),
                                    None => DecodeState::Failed { cache_skip: true },
                                },
                                Err(err) => DecodeState::Failed {
                                    cache_skip: should_cache_read_failure(Path::new(path), &err),
                                },
                            };
                            decoded.lock().unwrap_or_else(|e| e.into_inner())[idx] = Some(state);
                        }
                    });
                }
            });
            Some(decoded.into_inner().unwrap_or_else(|e| e.into_inner()))
        } else {
            None
        };
    if let Some(states) = decoded_states {
        for (&row_idx, state) in ready_indices.iter().zip(states) {
            if let Some(state) = state
                && let RowOutcome::Ready { decode, .. } = &mut outcomes[row_idx].outcome
            {
                *decode = state;
            }
        }
    }

    // Phase 3: concurrent encode over decoded thumbnails, honoring stop and scope revocations.
    let mut stop_at: Option<usize> = None;
    let mut to_encode: Vec<usize> = Vec::new();
    for &row_idx in &ready_indices {
        match &outcomes[row_idx].outcome {
            RowOutcome::Ready {
                decode: DecodeState::Thumbnail(_),
                ..
            } => to_encode.push(row_idx),
            RowOutcome::Ready {
                decode: DecodeState::Failed { .. },
                ..
            } => {}
            RowOutcome::Ready {
                decode: DecodeState::Pending,
                ..
            } => {
                stop_at = Some(row_idx);
                stopped = true;
                break;
            }
            _ => unreachable!("ready_indices only references Ready rows"),
        }
    }
    if !to_encode.is_empty() {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            stop_at = Some(to_encode[0]);
            stopped = true;
        } else {
            if Rules::read(reader)?.as_ref() != Some(&rules) {
                if yield_on_scope_change {
                    return Ok((None, true));
                }
                bail!("image or filename scope changed; retry the batch");
            }
            let worker = match worker {
                Some(worker) => worker,
                None => worker.insert(connect.take().expect("image worker connects once")()?),
            };
            let encoded_vecs = {
                let slices: Vec<&[u8]> = to_encode
                    .iter()
                    .map(|&row_idx| match &outcomes[row_idx].outcome {
                        RowOutcome::Ready {
                            decode: DecodeState::Thumbnail(bytes),
                            ..
                        } => bytes.as_slice(),
                        _ => unreachable!("to_encode only references decoded thumbnails"),
                    })
                    .collect();
                worker.encode_image_batch(&slices, stop)?
            };
            ensure!(
                encoded_vecs.len() == to_encode.len(),
                "image encoder returned a mismatched batch length"
            );
            if Rules::read(reader)?.as_ref() != Some(&rules) {
                if yield_on_scope_change {
                    return Ok((None, true));
                }
                bail!("image or filename scope changed; retry the batch");
            }
            for (row_idx, vec_opt) in to_encode.into_iter().zip(encoded_vecs) {
                if let Some(vector) = vec_opt {
                    if let RowOutcome::Ready { packed, .. } = &mut outcomes[row_idx].outcome {
                        *packed = Some(pack(&vector));
                    }
                } else {
                    stop_at.get_or_insert(row_idx);
                    stopped = true;
                    break;
                }
            }
        }
    }

    let completed_len = stop_at.unwrap_or(outcomes.len());
    if stopped && completed_len == 0 {
        return Ok((None, true));
    }
    let mut batch = ImageBatch {
        model_id: MODEL_ID,
        processed: completed_len,
        indexed: 0,
        reused: 0,
        skipped: 0,
        limited: false,
        next_after: if completed_len > 0 && total_rows > completed_len {
            let last = &outcomes[completed_len - 1];
            Some(format_cursor(last.mtime, last.id))
        } else {
            None
        },
    };
    let mut encoded = Vec::new();
    let mut skips = Vec::new();
    for row in outcomes.into_iter().take(completed_len) {
        match row.outcome {
            RowOutcome::Reused => batch.reused += 1,
            RowOutcome::Skipped {
                skip_stamp,
                limited,
            } => {
                batch.skipped += 1;
                batch.limited |= limited;
                if let Some(stamp) = skip_stamp {
                    skips.push((row.id, stamp));
                }
            }
            RowOutcome::Ready {
                path,
                stamp,
                decode,
                packed,
            } => match (decode, packed) {
                (_, Some(packed)) => encoded.push((row.id, path, stamp, packed)),
                (DecodeState::Failed { cache_skip }, None) => {
                    batch.skipped += 1;
                    if cache_skip {
                        skips.push((row.id, stamp));
                    }
                }
                _ => unreachable!("completed ready rows either encoded or failed decode"),
            },
        }
    }
    if encoded.is_empty() && skips.is_empty() {
        return Ok((Some((batch, rules)), stopped));
    }

    if writer.is_none() {
        *writer = Some(open_write(database, false)?.0);
    }
    let conn = writer.as_mut().expect("opened writer connection");
    ensure_schema(conn)?;
    let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if Rules::read(&txn)?.as_ref() != Some(&rules) {
        if yield_on_scope_change {
            return Ok((None, true));
        }
        bail!("image or filename scope changed; retry the batch");
    }
    for (id, skip_stamp) in skips {
        txn.execute(
            "INSERT INTO image_skip VALUES (?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET model=excluded.model,stamp=excluded.stamp",
            params![id, MODEL_ID, skip_stamp],
        )?;
    }
    let mut total: i64 = txn.query_row("SELECT count(*) FROM image_embedding", [], |r| r.get(0))?;
    for (id, path, stamp, packed) in encoded {
        let still_indexed: bool = txn.query_row(
            "SELECT EXISTS(SELECT 1 FROM item WHERE id=?1 AND path=?2 AND kind='file' AND availability IN ('local','provider_metadata_only'))",
            params![id, path],
            |r| r.get(0),
        )?;
        if !still_indexed
            || !local_stamp(Path::new(&path), false)
                .as_deref()
                .is_some_and(|live| crate::index::stamp_matches(&stamp, live))
        {
            batch.skipped += 1;
            continue;
        }
        let existing: bool = txn.query_row(
            "SELECT EXISTS(SELECT 1 FROM image_embedding WHERE id=?1)",
            [id],
            |r| r.get(0),
        )?;
        if !existing && total >= limit {
            batch.skipped += 1;
            batch.limited = true;
            continue;
        }
        txn.execute(
            "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET model=excluded.model,stamp=excluded.stamp,vector=excluded.vector",
            params![id, MODEL_ID, stamp, packed],
        )?;
        txn.execute("DELETE FROM image_skip WHERE id=?1", [id])?;
        total += i64::from(!existing);
        batch.indexed += 1;
    }
    txn.commit()?;
    Ok((Some((batch, rules)), stopped))
}

fn is_transient_io_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::TimedOut
            | io::ErrorKind::OutOfMemory
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        error.raw_os_error(),
        Some(
            libc::EBUSY
                | libc::EAGAIN
                | libc::ETXTBSY
                | libc::EMFILE
                | libc::ENFILE
                | libc::ENOMEM
                | libc::ENOBUFS
        )
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(5 | 32 | 33)) {
        return true;
    }
    false
}

fn is_transient_metadata_error(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Err(err) => is_transient_io_error(&err),
        Ok(meta) => {
            if !meta.is_file() || platform::availability(path, &meta) == "placeholder" {
                return false;
            }
            match platform::open_local_checked(path, u64::MAX, None) {
                Err(err) => !should_cache_read_failure(path, &err),
                Ok(_) => false,
            }
        }
    }
}

fn should_cache_read_failure(path: &Path, error: &anyhow::Error) -> bool {
    for cause in error.chain() {
        if let Some(io_err) = cause.downcast_ref::<io::Error>() {
            return !is_transient_io_error(io_err) && io_err.kind() != io::ErrorKind::NotFound;
        }
    }
    let msg = error.to_string();
    if msg.contains("file changed before reading") || msg.contains("file changed while reading") {
        return false;
    }
    if msg.contains("size limit") {
        return true;
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            !meta.is_file()
                || meta.len() > MAX_FILE_BYTES
                || platform::availability(path, &meta) == "placeholder"
        }
        Err(io_err) => !is_transient_io_error(&io_err) && io_err.kind() != io::ErrorKind::NotFound,
    }
}

fn image_stream_with<E: ImageEncoder>(
    database: &Path,
    connect: impl FnOnce() -> Result<E>,
    after: Option<&str>,
    max: usize,
    stop: &AtomicBool,
    mut emit: impl FnMut(&ImageBatch) -> Result<()>,
    pace: &mut impl FnMut(Duration, &AtomicBool),
) -> Result<()> {
    ensure!(
        (1..=MAX_BATCH).contains(&max),
        "image batch size must be 1 through {MAX_BATCH}"
    );
    let database = absolute(database)?;
    let reader = open_read(&database)?;
    let mut writer = None;
    let mut worker = None;
    let mut connect = Some(connect);
    let mut cursor = after.map(str::to_owned);
    let mut locked_rules = None;
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let started = Instant::now();
        let (step, stopped) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            cursor.as_deref(),
            max,
            locked_rules.as_ref(),
            Some(stop),
            true,
        )?;
        let elapsed = started.elapsed();
        let Some((batch, rules)) = step else {
            break;
        };
        if locked_rules.is_none() {
            locked_rules = Some(rules);
        }
        let done = stopped
            || batch.limited
            || batch.next_after.as_deref() == cursor.as_deref()
            || batch.next_after.is_none();
        emit(&batch)?;
        if done {
            break;
        }
        pace(elapsed, stop);
        cursor = batch.next_after;
    }
    Ok(())
}

/// Called by the standard activation validator after current live metadata has matched.
pub(crate) fn stored_match(conn: &Connection, id: i64, path: &Path, stamp: &str) -> Result<bool> {
    if !supported_path(path) {
        return Ok(false);
    }
    let Some(rules) = Rules::read(conn)? else {
        return Ok(false);
    };
    if !rules.allows(path) {
        return Ok(false);
    }
    let stored: Option<String> = conn
        .query_row(
            "SELECT stamp FROM image_embedding WHERE id=?1 AND model=?2
             AND typeof(vector)='blob' AND length(vector) IN (?3/2,?3)",
            params![id, MODEL_ID, LEGACY_VECTOR_BYTES],
            |r| r.get(0),
        )
        .optional()?;
    Ok(stored
        .as_deref()
        .is_some_and(|stored| crate::index::stamp_matches(stored, stamp)))
}

// A lone Han character can retrieve lettering and logos ahead of the
// depicted object. Give only explicit image retrieval a visual context.
// Keep the original query for display, lexical search and mixed text results.
pub(crate) fn image_query(text: &str) -> std::borrow::Cow<'_, str> {
    let mut chars = text.chars();
    if chars.next().is_some_and(crate::pinyin::is_han) && chars.next().is_none() {
        format!("{text}的照片").into()
    } else {
        text.into()
    }
}

pub struct ImageSearchSession<'a> {
    conn: Connection,
    model: &'a GemmaModel,
    projector: PathBuf,
    worker: Option<GemmaQuery>,
    matrix: QuantizedMatrixCache<ImageRow>,
    last_image_query: Option<(String, Vec<f32>)>,
}

impl<'a> ImageSearchSession<'a> {
    pub fn index_stream(
        database: &Path,
        model: &GemmaModel,
        projector: &Path,
        after: Option<&str>,
        max: usize,
        stop: &AtomicBool,
        emit: impl FnMut(&ImageBatch) -> Result<()>,
    ) -> Result<()> {
        image_stream_with(
            database,
            || model.start_images(projector),
            after,
            max,
            stop,
            emit,
            &mut crate::platform::pace_stream_batch,
        )
    }

    pub fn open(database: &Path, model: &'a GemmaModel, projector: PathBuf) -> Result<Self> {
        Ok(Self {
            conn: open_read(database)?,
            model,
            projector,
            worker: None,
            matrix: QuantizedMatrixCache::default(),
            last_image_query: None,
        })
    }

    pub fn release_cached_matrices(&mut self) -> bool {
        self.last_image_query = None;
        self.matrix.clear()
    }

    pub fn evict_idle(&mut self, max_idle: Duration) -> bool {
        let evicted = self.matrix.evict_if_idle(max_idle);
        if evicted {
            self.last_image_query = None;
        }
        evicted
    }

    pub fn cached_matrix_bytes(&self) -> usize {
        self.matrix.approx_bytes()
    }

    pub fn is_warm(&self) -> bool {
        self.worker.is_some() && self.matrix.is_loaded()
    }

    #[cfg(test)]
    pub(crate) fn set_worker_for_test(&mut self, worker: GemmaQuery) {
        self.worker = Some(worker);
        self.last_image_query = None;
    }

    /// Prewarm the pure text tower and preload the image vector matrix cache from
    /// private sidecar / SQLite so the first user query only encodes text and scores.
    pub fn warm(&mut self) -> Result<()> {
        if !has_vectors(&self.conn)? {
            return Ok(());
        }
        if self.worker.is_none() {
            self.last_image_query = None;
            self.worker = Some(GemmaQuery::Worker(
                self.model
                    .start_text_with_verified_projector(&self.projector)?,
            ));
        }
        read_snapshot(&self.conn, |snapshot| {
            warm_cache_in_snapshot(snapshot, &mut self.matrix)
        })
    }

    pub fn search(&mut self, text: &str, limit: usize) -> Result<Vec<Hit>> {
        self.search_candidates(text, limit.clamp(1, MAX_IMAGE_RESULTS))
    }

    #[doc(hidden)]
    pub fn search_candidates(&mut self, text: &str, limit: usize) -> Result<Vec<Hit>> {
        let text = text.trim();
        if text.is_empty() || text.len() > 8192 || limit == 0 || !crate::query_allows_semantic(text)
        {
            return Ok(Vec::new());
        }
        let prompt = image_query(text);
        let query_slice: &[f32] = match self.last_image_query.as_ref() {
            Some((cached_prompt, cached_vec))
                if self.worker.is_some() && cached_prompt == prompt.as_ref() =>
            {
                cached_vec
            }
            _ => {
                let worker = match &mut self.worker {
                    Some(worker) => worker,
                    None => {
                        self.last_image_query = None;
                        // O(1) cold-start check avoids launching an unused model.
                        // Ranking rechecks scope and availability after inference.
                        if !has_vectors(&self.conn)? {
                            return Ok(Vec::new());
                        }
                        self.worker.insert(GemmaQuery::Worker(
                            self.model
                                .start_text_with_verified_projector(&self.projector)?,
                        ))
                    }
                };
                let encoded = match worker.encode(prompt.as_ref()) {
                    Ok(vector) => vector,
                    Err(error) => {
                        self.last_image_query = None;
                        return Err(error);
                    }
                };
                &self
                    .last_image_query
                    .insert((prompt.into_owned(), encoded))
                    .1
            }
        };
        read_snapshot(&self.conn, |snapshot| {
            rank_with_query_in_snapshot(snapshot, &mut self.matrix, query_slice, limit)
        })
    }
}

/// Image vectors cached for blending into unified semantic results.
pub(crate) type ImageCache = QuantizedMatrixCache<ImageRow>;

/// Preload stored image vectors (via binary sidecar or SQLite) into `cache` without scoring.
pub(crate) fn warm_cache_in_snapshot(snapshot: &Connection, cache: &mut ImageCache) -> Result<()> {
    let scope_hash = image_scope_fingerprint(snapshot)?;
    let sidecar = sidecar_path_for(snapshot, MODEL_ID);
    let _ = cache.get_or_update(
        snapshot,
        "img_generation",
        MODEL_ID,
        DIMENSIONS,
        scope_hash,
        sidecar.as_deref(),
        try_append_images,
        load_images_with_watermark,
    )?;
    Ok(())
}

/// Rank stored image vectors against an already encoded text query. The text
/// tower is shared, so semantic search needs no extra worker for this.
pub(crate) fn rank_with_query(
    conn: &Connection,
    cache: &mut ImageCache,
    query: &[f32],
    limit: usize,
) -> Result<Vec<Hit>> {
    read_snapshot(conn, |snapshot| {
        rank_with_query_in_snapshot(snapshot, cache, query, limit)
    })
}

fn image_scope_fingerprint(snapshot: &Connection) -> Result<u64> {
    let raw: Option<String> = snapshot
        .prepare_cached("SELECT value FROM info WHERE key='scope'")?
        .query_row([], |r| r.get(0))
        .optional()?;
    let mut buf = Vec::with_capacity(MODEL_ID.len() + 1 + raw.as_deref().map_or(0, str::len));
    buf.extend_from_slice(MODEL_ID.as_bytes());
    buf.push(0);
    if let Some(s) = raw {
        buf.extend_from_slice(s.as_bytes());
    }
    Ok(fnv1a_64(&buf))
}

/// Rank stored image vectors inside a caller-held WAL snapshot so callers
/// blending text and image hits observe a single consistent database view.
pub(crate) fn rank_with_query_in_snapshot(
    snapshot: &Connection,
    cache: &mut ImageCache,
    query: &[f32],
    limit: usize,
) -> Result<Vec<Hit>> {
    let scope_hash = image_scope_fingerprint(snapshot)?;
    let sidecar = sidecar_path_for(snapshot, MODEL_ID);
    let matrix = cache.get_or_update(
        snapshot,
        "img_generation",
        MODEL_ID,
        DIMENSIONS,
        scope_hash,
        sidecar.as_deref(),
        try_append_images,
        load_images_with_watermark,
    )?;
    Ok(rank_images(snapshot, matrix, query, limit))
}

pub(crate) struct ImageRow {
    id: i64,
    path: Box<str>,
    name: Box<str>,
    availability: Box<str>,
    stamp: Box<str>,
}

impl SidecarRow for ImageRow {
    fn write_sidecar(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.id.to_le_bytes());
        write_sidecar_str(out, &self.path);
        write_sidecar_str(out, &self.name);
        write_sidecar_str(out, &self.availability);
        write_sidecar_str(out, &self.stamp);
    }

    fn read_sidecar(cur: &mut &[u8]) -> Option<Self> {
        let id = crate::vector::read_i64_le(cur)?;
        let path = read_sidecar_str(cur)?;
        let name = read_sidecar_str(cur)?;
        let availability = read_sidecar_str(cur)?;
        let stamp = read_sidecar_str(cur)?;
        Some(Self {
            id,
            path,
            name,
            availability,
            stamp,
        })
    }

    fn read_sidecar_stream<R: io::Read>(
        r: &mut R,
        scratch: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> Option<Self> {
        let id = read_i64_le_stream(r, remaining)?;
        let path = read_sidecar_str_stream(r, scratch, remaining)?;
        let name = read_sidecar_str_stream(r, scratch, remaining)?;
        let availability = read_sidecar_str_stream(r, scratch, remaining)?;
        let stamp = read_sidecar_str_stream(r, scratch, remaining)?;
        Some(Self {
            id,
            path,
            name,
            availability,
            stamp,
        })
    }
}

fn load_images_with_watermark(
    snapshot: &Connection,
) -> Result<(QuantizedMatrix<ImageRow>, DeltaWatermark)> {
    let mut matrix = QuantizedMatrix::new(DIMENSIONS);
    let mut watermark = DeltaWatermark::default();
    let Some(rules) = Rules::read(snapshot)? else {
        return Ok((matrix, watermark));
    };
    let mut stmt = snapshot.prepare_cached(&format!(
        "SELECT i.id,i.path,i.display,i.availability,e.stamp,e.vector {IMAGE_LIVE} ORDER BY i.id ASC"
    ))?;
    for (lower, upper) in rules.bounds() {
        let mut rows = stmt.query(params![MODEL_ID, lower, upper, LEGACY_VECTOR_BYTES])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            watermark.sql_count_le += 1;
            watermark.sql_sum_le = watermark.sql_sum_le.wrapping_add(id);
            let path = row.get_ref(1)?.as_str()?;
            if rules.allows(Path::new(path)) {
                matrix.push_with_id(
                    id,
                    ImageRow {
                        id,
                        path: path.into(),
                        name: row.get_ref(2)?.as_str()?.into(),
                        availability: row.get_ref(3)?.as_str()?.into(),
                        stamp: row.get_ref(4)?.as_str()?.into(),
                    },
                    row.get_ref(5)?.as_blob()?,
                );
            }
        }
    }
    Ok((matrix, watermark))
}

fn try_append_images(
    snapshot: &Connection,
    matrix: &mut QuantizedMatrix<ImageRow>,
    watermark: &mut DeltaWatermark,
) -> Result<DeltaOutcome> {
    let Some(rules) = Rules::read(snapshot)? else {
        return Ok(DeltaOutcome::NeedFullReload);
    };
    let max_id = matrix.max_row_id();
    let mut agg_stmt = snapshot.prepare_cached(&format!(
        "SELECT count(*) FILTER (WHERE i.id <= ?5), \
                coalesce(sum(i.id) FILTER (WHERE i.id <= ?5), 0), \
                count(*) FILTER (WHERE i.id > ?5) {IMAGE_LIVE}"
    ))?;
    let mut count_le = 0_i64;
    let mut sum_le = 0_i64;
    let mut count_gt = 0_i64;
    for (lower, upper) in rules.bounds() {
        let (c_le, s_le, c_gt): (i64, i64, i64) = agg_stmt.query_row(
            params![MODEL_ID, lower, upper, LEGACY_VECTOR_BYTES, max_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        count_le += c_le;
        sum_le = sum_le.wrapping_add(s_le);
        count_gt += c_gt;
    }
    if count_le != watermark.sql_count_le || sum_le != watermark.sql_sum_le || count_gt <= 0 {
        return Ok(DeltaOutcome::NeedFullReload);
    }

    let mut delta_stmt = snapshot.prepare_cached(&format!(
        "SELECT i.id,i.path,i.display,i.availability,e.stamp,e.vector {IMAGE_LIVE} AND i.id > ?5 ORDER BY i.id ASC"
    ))?;
    let mut batch: Vec<(i64, ImageRow, Vec<u8>)> = Vec::new();
    let mut added_sql_count = 0_i64;
    let mut added_sql_sum = 0_i64;
    for (lower, upper) in rules.bounds() {
        let mut rows =
            delta_stmt.query(params![MODEL_ID, lower, upper, LEGACY_VECTOR_BYTES, max_id])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            added_sql_count += 1;
            added_sql_sum = added_sql_sum.wrapping_add(id);
            let path = row.get_ref(1)?.as_str()?;
            if rules.allows(Path::new(path)) {
                batch.push((
                    id,
                    ImageRow {
                        id,
                        path: path.into(),
                        name: row.get_ref(2)?.as_str()?.into(),
                        availability: row.get_ref(3)?.as_str()?.into(),
                        stamp: row.get_ref(4)?.as_str()?.into(),
                    },
                    row.get_ref(5)?.as_blob()?.to_vec(),
                ));
            }
        }
    }
    let appended = matrix.append_rows(batch);
    watermark.sql_count_le += added_sql_count;
    watermark.sql_sum_le = watermark.sql_sum_le.wrapping_add(added_sql_sum);
    Ok(DeltaOutcome::Applied(appended))
}

fn rank_images(
    snapshot: &Connection,
    matrix: &QuantizedMatrix<ImageRow>,
    query: &[f32],
    limit: usize,
) -> Vec<Hit> {
    if limit == 0 || matrix.is_empty() {
        return Vec::new();
    }

    let initial_cap = (limit.saturating_mul(4)).clamp(128, 512).min(matrix.len());
    let retry_cap = if limit >= 96 { 1024 } else { 512 }.min(matrix.len());
    let mut exact_scores: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
    let mut stamp_cache: std::collections::HashMap<usize, Option<String>> =
        std::collections::HashMap::new();

    let mut resolve_live_hits = |candidates: Vec<(f32, usize)>| -> Vec<Hit> {
        let mut sorted = candidates;
        sorted.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| matrix.rows[a.1].path.cmp(&matrix.rows[b.1].path))
        });
        let mut out = Vec::with_capacity(limit.min(sorted.len()));
        for (score, idx) in sorted {
            let row = &matrix.rows[idx];
            if row.availability.as_ref() == "placeholder" {
                continue;
            }
            let live_opt = stamp_cache.entry(idx).or_insert_with(|| {
                let live = local_stamp(Path::new(row.path.as_ref()), false)?;
                crate::index::stamp_matches(row.stamp.as_ref(), &live).then_some(live)
            });
            let Some(live) = live_opt.as_ref() else {
                continue;
            };
            out.push(Hit {
                path: row.path.to_string(),
                name: row.name.to_string(),
                kind: "file".into(),
                availability: row.availability.to_string(),
                matched_by: "image_embedding".into(),
                snippet: None,
                document_stamp: Some(live.clone()),
                pdf_page: None,
                score: Some(score.into()),
                mtime: None,
                size_bytes: None,
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    };

    if matrix.has_ivf() {
        // Stage 1 (CoarseIvf fast path for >= 4096 images): O(1) strided sample for unbiased
        // adaptive_floor + IVF coarse cluster probing / 1-bit residual screen + Int8 shortlist,
        // filtering known cloud placeholders out before shortlist slot truncation or SQLite fetch.
        let mut sample_scores =
            matrix.sample_scores(query, 512, |row| row.availability.as_ref() != "placeholder");
        if sample_scores.is_empty() {
            sample_scores = matrix.sample_scores(query, 512, |_| true);
        }
        let floor = adaptive_floor(&sample_scores, MIN_COSINE, Z_THRESHOLD);

        let mut run_ivf_pass = |shortlist_cap: usize| -> (Vec<Hit>, bool) {
            let raw_shortlist = matrix.shortlist_filtered(query, shortlist_cap, |row| {
                row.availability.as_ref() != "placeholder"
            });
            let raw_len = raw_shortlist.len();
            let mut candidates: Vec<(usize, f32)> = raw_shortlist
                .into_iter()
                .filter(|(_, s)| s.is_finite() && f64::from(*s) >= floor - 0.04)
                .collect();
            let saturated = raw_len >= shortlist_cap && candidates.len() >= shortlist_cap;

            // Stage 2: Exact f16/f32 dot-product rescore for newly shortlisted candidates.
            let missing_ids: Vec<i64> = candidates
                .iter()
                .map(|(idx, _)| matrix.rows[*idx].id)
                .filter(|id| !exact_scores.contains_key(id))
                .collect();
            if !missing_ids.is_empty() {
                exact_scores.extend(fetch_exact_image_scores(snapshot, &missing_ids, query));
            }
            for (idx, score) in &mut candidates {
                if let Some(&exact) = exact_scores.get(&matrix.rows[*idx].id) {
                    *score = exact;
                }
            }
            let filtered: Vec<(f32, usize)> = candidates
                .into_iter()
                .filter(|(_, score)| score.is_finite() && f64::from(*score) >= floor)
                .map(|(idx, score)| (score, idx))
                .collect();
            (resolve_live_hits(filtered), saturated)
        };

        let (hits, saturated) = run_ivf_pass(initial_cap);
        if saturated && hits.len() < limit && initial_cap < retry_cap {
            return run_ivf_pass(retry_cap).0;
        }
        return hits;
    }

    // Non-IVF path (< 4096 images): full Int8 SIMD scan excluding known cloud placeholders.
    let mut base_scores: Vec<f32> = matrix
        .scores(query)
        .zip(&matrix.rows)
        .map(|(score, row)| {
            if row.availability.as_ref() == "placeholder" {
                f32::NAN
            } else {
                score
            }
        })
        .collect();
    let stage1_floor = adaptive_floor(&base_scores, MIN_COSINE, Z_THRESHOLD);
    let eligible_len = base_scores.len();

    let mut run_dense_pass = |shortlist_cap: usize, scores: &mut [f32]| -> (Vec<Hit>, bool) {
        let mut shortlist: Vec<(usize, f32)> = scores
            .iter()
            .enumerate()
            .filter(|&(idx, s)| {
                matrix.rows[idx].availability.as_ref() != "placeholder"
                    && s.is_finite()
                    && (eligible_len <= 64 || f64::from(*s) >= stage1_floor - 0.04)
            })
            .map(|(idx, &s)| (idx, s))
            .collect();
        let saturated = shortlist.len() >= shortlist_cap;
        if shortlist.len() > shortlist_cap {
            shortlist.select_nth_unstable_by(shortlist_cap - 1, |a, b| {
                b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
            });
            shortlist.truncate(shortlist_cap);
        }
        let missing_ids: Vec<i64> = shortlist
            .iter()
            .map(|(idx, _)| matrix.rows[*idx].id)
            .filter(|id| !exact_scores.contains_key(id))
            .collect();
        if !missing_ids.is_empty() {
            exact_scores.extend(fetch_exact_image_scores(snapshot, &missing_ids, query));
        }
        for (idx, _) in shortlist {
            if let Some(&exact) = exact_scores.get(&matrix.rows[idx].id) {
                scores[idx] = exact;
            }
        }
        let floor = adaptive_floor(scores, MIN_COSINE, Z_THRESHOLD);
        let filtered: Vec<(f32, usize)> = scores
            .iter()
            .copied()
            .enumerate()
            .filter(|&(idx, score)| {
                matrix.rows[idx].availability.as_ref() != "placeholder"
                    && score.is_finite()
                    && f64::from(score) >= floor
            })
            .map(|(idx, score)| (score, idx))
            .collect();
        (resolve_live_hits(filtered), saturated)
    };

    let (hits, saturated) = run_dense_pass(initial_cap, &mut base_scores);
    if saturated && hits.len() < limit && initial_cap < retry_cap {
        return run_dense_pass(retry_cap, &mut base_scores).0;
    }
    hits
}

fn fetch_exact_image_scores(
    snapshot: &Connection,
    ids: &[i64],
    query: &[f32],
) -> std::collections::HashMap<i64, f32> {
    let mut exact_scores = std::collections::HashMap::new();
    if ids.is_empty() {
        return exact_scores;
    }
    let Ok(ids_json) = serde_json::to_string(ids) else {
        return exact_scores;
    };
    let Ok(mut exact_stmt) = snapshot.prepare_cached(
        "SELECT id, vector FROM image_embedding WHERE model=?1 AND id IN (SELECT value FROM json_each(?2))",
    ) else {
        return exact_scores;
    };
    if let Ok(mut rows) = exact_stmt.query(params![MODEL_ID, ids_json]) {
        exact_scores.reserve(ids.len());
        while let Ok(Some(row)) = rows.next() {
            if let Ok(id) = row.get::<_, i64>(0)
                && let Ok(rusqlite::types::ValueRef::Blob(blob)) = row.get_ref(1)
                && let Some(exact) = dot_blob_f32(blob, query)
            {
                exact_scores.insert(id, exact);
            }
        }
    }
    exact_scores
}

/// Score already-indexed `image_embedding` rows for a specific set of file paths
/// inside an existing read snapshot, strictly restricting to local / metadata-only items.
/// Never reads files from disk (zero cloud hydration).
pub(crate) fn score_image_paths_in_snapshot(
    snapshot: &Connection,
    paths: &[String],
    query: &[f32],
    min_cosine: f32,
) -> Result<std::collections::HashMap<String, f32>> {
    let mut scores = std::collections::HashMap::new();
    if paths.is_empty() || query.is_empty() || !has_table(snapshot, "image_embedding")? {
        return Ok(scores);
    }
    let paths_json = serde_json::to_string(paths)?;
    let mut stmt = snapshot.prepare_cached(
        "SELECT i.path, e.vector
         FROM item i
         JOIN image_embedding e ON e.id = i.id
         WHERE i.path IN (SELECT value FROM json_each(?1))
           AND i.kind = 'file'
           AND i.availability IN ('local', 'provider_metadata_only')
           AND e.model = ?2
           AND typeof(e.vector) = 'blob'",
    )?;
    let mut rows = stmt.query(params![paths_json, MODEL_ID])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        if let rusqlite::types::ValueRef::Blob(blob) = row.get_ref(1)?
            && let Some(cos) = dot_blob_f32(blob, query)
            && cos.is_finite()
            && cos >= min_cosine
        {
            scores
                .entry(path)
                .and_modify(|best: &mut f32| {
                    if cos > *best {
                        *best = cos;
                    }
                })
                .or_insert(cos);
        }
    }
    Ok(scores)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnose::snapshot_tests::{start_benign_writes, stop_benign_writes};
    use std::fs;

    fn query_vector() -> Vec<f32> {
        let mut query = vec![0.0; DIMENSIONS];
        query[0] = 1.0;
        query
    }

    #[test]
    fn isolated_han_image_queries_get_visual_context_only() {
        for (term, expected) in [
            ("鹿", "鹿的照片"),
            ("山", "山的照片"),
            ("鹿的照片", "鹿的照片"),
            ("手绘小鹿", "手绘小鹿"),
            ("deer", "deer"),
            ("A", "A"),
            ("あ", "あ"),
            ("🐈", "🐈"),
        ] {
            assert_eq!(image_query(term), expected);
        }
    }

    #[test]
    fn image_cache_ranks_mixed_formats_and_refreshes_when_scope_changes() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-matrix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let paths: Vec<_> = [
            "a.HEIC",
            "b.heif",
            "c.webp",
            "d.png",
            "e.jpg",
            "f.jpeg",
            "g.webp",
            "h.png",
            "malformed.webp",
        ]
        .into_iter()
        .map(|name| {
            let path = images.join(name);
            fs::write(&path, "index entry for a precomputed vector").unwrap();
            path
        })
        .collect();
        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();
        let writer = Connection::open(&database).unwrap();
        let store = |i: usize| {
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = if i == 0 { 0.9375 } else { 0.6875 };
            v[1] = (1.0 - v[0].powi(2)).sqrt();
            let bytes = match i {
                8 => vec![0_u8],
                i if i.is_multiple_of(2) => pack(&v),
                _ => v.into_iter().flat_map(f32::to_le_bytes).collect(),
            };
            let path = &paths[i];
            let stamp = local_stamp(path, false).unwrap();
            let id: i64 = writer
                .query_row(
                    "SELECT id FROM item WHERE path=?1",
                    [path.to_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            writer
                .execute(
                    "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                    params![id, MODEL_ID, stamp, bytes],
                )
                .unwrap();
            assert_eq!(stored_match(&writer, id, path, &stamp).unwrap(), i != 8);
        };
        for i in [0, 1, 2, 8] {
            store(i);
        }
        assert_eq!(image_status(&database).unwrap().vectors, 3);
        let model = GemmaModel::installed(Some(&root)).unwrap();
        let mut session =
            ImageSearchSession::open(&database, &model, "unused-projector".into()).unwrap();
        session.worker = Some(GemmaQuery::Fixture(Box::new(query_vector)));
        let lookup = |session: &mut ImageSearchSession<'_>| {
            session
                .search("image fixture", 20)
                .unwrap()
                .into_iter()
                .map(|hit| hit.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(lookup(&mut session), ["a.HEIC", "b.heif", "c.webp"]);
        read_snapshot(&session.conn, |snapshot| {
            session
                .matrix
                .get_for_bucket(snapshot, "img_generation", |_| {
                    panic!("unchanged image scope reloaded the matrix")
                })?;
            Ok(())
        })
        .unwrap();
        for i in 3..8 {
            store(i);
        }
        assert_eq!(lookup(&mut session), ["a.HEIC"]);
        let batch = image_batch(
            &database,
            &GemmaModel::installed(None).unwrap(),
            Path::new("unused-projector"),
            None,
            16,
        )
        .unwrap();
        assert_eq!((batch.processed, batch.reused, batch.skipped), (9, 8, 1));
        image_scope(&database, None).unwrap();
        assert!(lookup(&mut session).is_empty());
        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn image_search_survives_benign_writes_and_honors_revocations_during_inference() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-snapshot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let path = images.join("sample.png");
        fs::write(&path, "image fixture with a precomputed vector").unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();
        let writer = Connection::open(&database).unwrap();
        let vector = pack(&query_vector());
        assert_eq!(
            writer
                .execute(
                    "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                    params![
                        MODEL_ID,
                        local_stamp(&path, false).unwrap(),
                        vector,
                        path.to_str().unwrap()
                    ],
                )
                .unwrap(),
            1
        );
        let model = GemmaModel::installed(Some(&root)).unwrap();
        let mut session =
            ImageSearchSession::open(&database, &model, "unused-projector".into()).unwrap();
        let text = "image fixture";
        let assert_visible = |session: &mut ImageSearchSession<'_>| {
            session.set_worker_for_test(GemmaQuery::Fixture(Box::new(query_vector)));
            let hits = session.search(text, 20).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].path, path.to_str().unwrap());
        };
        assert_visible(&mut session);
        start_benign_writes(&session.conn, &database);
        for _ in 0..8 {
            let hits = session.search_candidates(text, 20).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].path, path.to_str().unwrap());
        }
        assert!(stop_benign_writes(&session.conn) >= 8);

        for update in [
            // Leave the item and vector in place when changing only policy.
            "UPDATE info SET value=json_set(value,'$.deny',json_array((SELECT path FROM item WHERE display='sample.png'))) WHERE key='scope'",
            // Keep the vector to make sure availability is independently checked.
            "DROP TRIGGER image_entry_moved; UPDATE item SET availability='unverified' WHERE display='sample.png'",
            // Image vectors follow content_filter.enable_images in the one saved scope.
            "UPDATE info SET value=json_set(value,'$.content_filter',json('{\"enable_images\":false}')) WHERE key='scope'",
        ] {
            assert_visible(&mut session);
            let database = database.clone();
            session.set_worker_for_test(GemmaQuery::Fixture(Box::new(move || {
                // Commit from a separate connection while search is encoding,
                // before its ranking snapshot can be pinned.
                Connection::open(&database)
                    .unwrap()
                    .execute_batch(update)
                    .unwrap();
                query_vector()
            })));
            assert!(
                session.search_candidates(text, 20).unwrap().is_empty(),
                "{update}"
            );
            writer.execute_batch("UPDATE info SET value=json_remove(json_set(value,'$.deny',json('[]')),'$.content_filter') WHERE key='scope'; UPDATE item SET availability='local' WHERE display='sample.png'").unwrap();
        }
        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resident_cloud_images_index_search_and_match_legacy_seven_field_stamps() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-cloud-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cloud_images = root.join("Library/CloudStorage/OneDrive-Test/Photos");
        fs::create_dir_all(&cloud_images).unwrap();
        let path = cloud_images.join("resident.png");
        fs::write(&path, "resident cloud image fixture").unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![cloud_images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let status = image_scope(&database, Some(&cloud_images)).unwrap();
        assert_eq!(status.root.as_deref(), cloud_images.to_str());

        let writer = Connection::open(&database).unwrap();
        let (id, availability): (i64, String) = writer
            .query_row(
                "SELECT id,availability FROM item WHERE path=?1",
                [path.to_str().unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(availability, "provider_metadata_only");

        let live_stamp = local_stamp(&path, false).unwrap();
        assert_eq!(live_stamp.split(':').count(), 5);
        let legacy_stamp = format!("{live_stamp}:123456:789");
        let vector = pack(&query_vector());
        writer
            .execute(
                "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                params![id, MODEL_ID, legacy_stamp, vector],
            )
            .unwrap();
        assert!(stored_match(&writer, id, &path, &live_stamp).unwrap());
        assert_eq!(image_status(&database).unwrap().vectors, 1);

        let batch = image_batch(
            &database,
            &GemmaModel::installed(None).unwrap(),
            Path::new("unused-projector"),
            None,
            16,
        )
        .unwrap();
        assert_eq!((batch.processed, batch.reused, batch.skipped), (1, 1, 0));

        let model = GemmaModel::installed(Some(&root)).unwrap();
        let mut session =
            ImageSearchSession::open(&database, &model, "unused-projector".into()).unwrap();
        session.worker = Some(GemmaQuery::Fixture(Box::new(query_vector)));
        let hits = session.search("resident photo", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, path.to_str().unwrap());
        assert_eq!(hits[0].availability, "provider_metadata_only");
        assert_eq!(hits[0].document_stamp.as_deref(), Some(live_stamp.as_str()));

        drop(session);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn image_stream_boots_worker_once_and_stops_on_completion_or_signal() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-stream-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        // Minimal valid 1x1 PNG so thumbnail() succeeds without CoreGraphics errors.
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08,
            0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d,
            0xb0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ];
        for i in 0..5 {
            fs::write(images.join(format!("img-{i}.png")), png).unwrap();
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();

        struct MockImageEncoder {
            on_encode: Box<dyn FnMut() -> Result<Vec<f32>>>,
        }
        impl ImageEncoder for MockImageEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                (self.on_encode)()
            }
        }

        let mut connect_count = 0usize;
        let stop = AtomicBool::new(false);
        let mut batches = Vec::new();
        image_stream_with(
            &database,
            || {
                connect_count += 1;
                Ok(MockImageEncoder {
                    on_encode: Box::new(|| Ok(query_vector())),
                })
            },
            None,
            2,
            &stop,
            |batch| {
                batches.push((
                    batch.processed,
                    batch.indexed,
                    batch.reused,
                    batch.next_after.is_some(),
                ));
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(connect_count, 1);
        assert_eq!(
            batches,
            [(2, 2, 0, true), (2, 2, 0, true), (1, 1, 0, false)]
        );
        assert_eq!(image_status(&database).unwrap().vectors, 5);

        // Cached re-run skips launching the worker completely.
        let mut cached_connects = 0usize;
        let mut cached_batches = Vec::new();
        image_stream_with(
            &database,
            || {
                cached_connects += 1;
                Ok(MockImageEncoder {
                    on_encode: Box::new(|| Ok(query_vector())),
                })
            },
            None,
            2,
            &stop,
            |batch| {
                cached_batches.push((
                    batch.processed,
                    batch.indexed,
                    batch.reused,
                    batch.next_after.is_some(),
                ));
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(cached_connects, 0);
        assert_eq!(
            cached_batches,
            [(2, 0, 2, true), (2, 0, 2, true), (1, 0, 1, false)]
        );

        // Clean stop signal mid-batch yields partial progress and exits cleanly.
        let writer = Connection::open(&database).unwrap();
        writer.execute("DELETE FROM image_embedding", []).unwrap();
        drop(writer);
        let stop_flag = std::sync::Arc::new(AtomicBool::new(false));
        let trigger = stop_flag.clone();
        let mut stopped_batches = Vec::new();
        image_stream_with(
            &database,
            || {
                Ok(MockImageEncoder {
                    on_encode: Box::new(move || {
                        trigger.store(true, Ordering::Release);
                        Ok(query_vector())
                    }),
                })
            },
            None,
            2,
            &stop_flag,
            |batch| {
                stopped_batches.push((batch.processed, batch.indexed, batch.next_after.is_some()));
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(stopped_batches, [(1, 1, true)]);
        assert_eq!(image_status(&database).unwrap().vectors, 1);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_image_scope_migrates_once_into_content_roots_which_drive_image_status() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-unified-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (photos, docs) = (root.join("photos"), root.join("docs"));
        fs::create_dir_all(&photos).unwrap();
        fs::create_dir_all(&docs).unwrap();
        let (photo, scan) = (photos.join("a.png"), docs.join("b.jpg"));
        fs::write(&photo, "image").unwrap();
        fs::write(&scan, "image").unwrap();
        fs::write(docs.join("notes.txt"), "notes").unwrap();
        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                content_roots: Some(vec![docs.clone()]),
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        // An index written by the previous engine kept a second, image-only list.
        let legacy = Connection::open(&database).unwrap();
        legacy
            .execute(
                "INSERT OR REPLACE INTO image_scope VALUES(1,?1,3)",
                [photos.to_str().unwrap()],
            )
            .unwrap();
        // Readers never treat the legacy row as authority.
        assert_eq!(
            image_status(&database).unwrap().roots,
            [docs.to_str().unwrap()]
        );
        drop(crate::open_write(&database, false).unwrap());
        let saved = saved_index_scope(&legacy).unwrap().unwrap();
        assert_eq!(
            saved.content_roots,
            Some(vec![docs.clone(), photos.clone()])
        );
        assert!(saved.documents && saved.content_filter.enable_images);
        let leftover: Option<String> = legacy
            .query_row("SELECT root FROM image_scope WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(leftover, None);
        let status = image_status(&database).unwrap();
        assert_eq!(
            status.roots,
            [docs.to_str().unwrap(), photos.to_str().unwrap()]
        );
        // The migration re-seeds content jobs for the merged folder on the next pass.
        crate::apply_content_scope(&database, saved.content_roots.clone().unwrap(), false).unwrap();
        // Store one vector per folder, then turn images off through the adapter.
        for path in [&photo, &scan] {
            legacy
                .execute(
                    "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                    params![
                        MODEL_ID,
                        local_stamp(path, false).unwrap(),
                        pack(&query_vector()),
                        path.to_str().unwrap()
                    ],
                )
                .unwrap();
        }
        assert_eq!(image_status(&database).unwrap().vectors, 2);
        // Narrowing content_roots drops the other folder's vectors too.
        crate::apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        assert_eq!(image_status(&database).unwrap().vectors, 1);
        let cleared = image_scope(&database, None).unwrap();
        assert_eq!((cleared.root, cleared.vectors), (None, 0));
        let stored: i64 = legacy
            .query_row("SELECT count(*) FROM image_embedding", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, 0);
        let kept = saved_index_scope(&legacy).unwrap().unwrap();
        assert_eq!(kept.content_roots, Some(vec![docs.clone()]));
        assert!(kept.documents && !kept.content_filter.enable_images);
        // Re-enabling through the adapter adds the folder to the same list.
        let enabled = image_scope(&database, Some(&photos)).unwrap();
        assert_eq!(enabled.root.as_deref(), photos.to_str());
        assert_eq!(
            enabled.roots,
            [docs.to_str().unwrap(), photos.to_str().unwrap()]
        );
        drop(legacy);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adding_an_image_folder_never_narrows_legacy_whole_scope_documents() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-legacy-docs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (photos, docs) = (root.join("photos"), root.join("docs"));
        fs::create_dir_all(&photos).unwrap();
        fs::create_dir_all(&docs).unwrap();
        fs::write(photos.join("a.png"), "image").unwrap();
        fs::write(docs.join("notes.txt"), "legacy whole scope prose").unwrap();
        let database = root.join("index.db");
        // Legacy mode: documents everywhere in the scope, no content_roots.
        crate::scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let documents = |database: &Path| -> i64 {
            open_read(database)
                .unwrap()
                .query_row("SELECT count(*) FROM document", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(documents(&database), 1);
        let legacy = Connection::open(&database).unwrap();
        legacy
            .execute(
                "INSERT OR REPLACE INTO image_scope VALUES(1,?1,1)",
                [photos.to_str().unwrap()],
            )
            .unwrap();
        drop(crate::open_write(&database, false).unwrap());
        let migrated = saved_index_scope(&legacy).unwrap().unwrap();
        assert_eq!(migrated.content_roots, Some(vec![root.clone()]));
        // The adapter path keeps the same coverage too.
        image_scope(&database, Some(&photos)).unwrap();
        let adapted = saved_index_scope(&legacy).unwrap().unwrap();
        assert_eq!(adapted.content_roots, Some(vec![root.clone()]));
        assert_eq!(documents(&database), 1);
        drop(legacy);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn image_limit_scales_with_physical_memory_and_clamps_bounds() {
        const GIB: u64 = 1024 * 1024 * 1024;
        const BYTES_PER_VEC: u64 = quantized_row_bytes(DIMENSIONS) as u64;
        assert!(SCHEMA.contains(CREATE_IMAGE_MTIME_INDEX));
        assert_eq!(
            image_limit_for_memory(2 * GIB),
            (MIN_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64
        );
        assert_eq!(
            image_limit_for_memory(8 * GIB),
            (MIN_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64
        );
        assert_eq!(
            image_limit_for_memory(16 * GIB),
            ((16 * GIB / 100) / BYTES_PER_VEC) as i64
        );
        assert_eq!(
            image_limit_for_memory(32 * GIB),
            (BALANCED_MAX_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64
        );
        assert_eq!(
            image_limit_for_memory(64 * GIB),
            (MAX_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64
        );
        assert_eq!(
            image_limit_for_memory(128 * GIB),
            (MAX_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64
        );
        assert!(image_limit() >= (MIN_IMAGE_VECTOR_BYTES / BYTES_PER_VEC) as i64);

        assert_eq!(parse_cursor(None).unwrap(), None);
        assert_eq!(parse_cursor(Some("")).unwrap(), None);
        assert_eq!(
            parse_cursor(Some("mtime:1700000000:42")).unwrap(),
            Some((1_700_000_000, 42))
        );
        assert_eq!(parse_cursor(Some("mtime:-5:1")).unwrap(), Some((-5, 1)));
        for invalid in ["/tmp/a.png", "mtime:123", "mtime:1:2:3", "mtime:abc:1"] {
            let err = parse_cursor(Some(invalid)).unwrap_err().to_string();
            assert!(err.contains("invalid image cursor"), "{invalid}: {err}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mtime_index_covers_batch_and_pending_queries_and_indexes_recent_first_across_roots() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-mtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let root_a = root.join("aaa");
        let root_z = root.join("zzz");
        fs::create_dir_all(&root_a).unwrap();
        fs::create_dir_all(&root_z).unwrap();
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08,
            0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d,
            0xb0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ];
        let old_img = root_a.join("old.png");
        let new_img = root_z.join("new.png");
        fs::write(&old_img, png).unwrap();
        fs::write(&new_img, png).unwrap();
        let set_mtime = |path: &Path, secs: u64| {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_times(
                fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)),
            )
            .unwrap();
        };
        set_mtime(&old_img, 1_700_000_000);
        set_mtime(&new_img, 1_700_010_000);

        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                content_roots: Some(vec![root_a.clone(), root_z.clone()]),
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&root_a)).unwrap();
        image_scope(&database, Some(&root_z)).unwrap();

        let reader = open_read(&database).unwrap();
        assert!(has_mtime_index(&reader).unwrap());
        let rules = Rules::read(&reader).unwrap().unwrap();
        let bounds: Vec<(String, String)> = rules.bounds().collect();
        assert_eq!(bounds.len(), 2);

        let explain = |sql: &str, values: Vec<rusqlite::types::Value>| -> Vec<String> {
            let mut stmt = reader
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            stmt.query_map(rusqlite::params_from_iter(values), |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
        };
        let (batch_sql, batch_vals) = build_batch_query(&bounds, true, true, None, 2);
        let batch_plan = explain(&batch_sql, batch_vals).join(" | ");
        assert!(
            batch_plan.contains("COVERING INDEX item_image_mtime"),
            "unexpected batch plan: {batch_plan}"
        );
        assert!(
            !batch_plan.contains("TEMP B-TREE"),
            "batch query should not sort with temp b-tree: {batch_plan}"
        );
        let (cursor_sql, cursor_vals) =
            build_batch_query(&bounds, true, true, Some((1_700_010_000, 99)), 2);
        let cursor_plan = explain(&cursor_sql, cursor_vals).join(" | ");
        assert!(
            cursor_plan.contains("COVERING INDEX item_image_mtime"),
            "unexpected cursor batch plan: {cursor_plan}"
        );
        assert!(
            !cursor_plan.contains("TEMP B-TREE"),
            "cursor batch query should not sort with temp b-tree: {cursor_plan}"
        );
        let (pending_sql, pending_vals) = build_pending_query(&bounds, true, true, true);
        let pending_plan = explain(&pending_sql, pending_vals).join(" | ");
        assert!(
            pending_plan.contains("COVERING INDEX item_image_mtime"),
            "unexpected pending plan: {pending_plan}"
        );

        assert!(!has_vectors(&reader).unwrap());
        let before = coverage(&reader).unwrap();
        assert!(before.enabled);
        assert_eq!(before.vectors, 0);
        assert!(before.pending);
        assert!(!before.limited);
        assert_eq!(before.vector_limit, image_limit());

        struct FixedEncoder;
        impl ImageEncoder for FixedEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
        }
        let mut writer = None;
        let mut worker = None;
        let mut connect = Some(|| Ok(FixedEncoder));
        let (step1, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            1,
            None,
            None,
            false,
        )
        .unwrap();
        let (batch1, _) = step1.unwrap();
        assert_eq!((batch1.processed, batch1.indexed), (1, 1));
        assert!(
            batch1
                .next_after
                .as_deref()
                .is_some_and(|cursor| cursor.starts_with("mtime:"))
        );
        let first_indexed_path: String = reader
            .query_row(
                "SELECT i.path FROM image_embedding e JOIN item i USING(id)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            first_indexed_path,
            new_img.to_str().unwrap(),
            "newer zzz/new.png must be indexed before older aaa/old.png"
        );
        assert!(has_vectors(&reader).unwrap());
        let mid = coverage(&reader).unwrap();
        assert!(mid.enabled && mid.vectors == 1 && mid.pending && !mid.limited);
        let capped = coverage_with_limit(&reader, 1).unwrap();
        assert!(capped.enabled && capped.vectors == 1 && capped.pending && capped.limited);

        let (step2, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            batch1.next_after.as_deref(),
            1,
            None,
            None,
            false,
        )
        .unwrap();
        let (batch2, _) = step2.unwrap();
        assert_eq!((batch2.processed, batch2.indexed), (1, 1));
        assert_eq!(batch2.next_after, None);

        let after = coverage(&reader).unwrap();
        assert!(after.enabled);
        assert_eq!(after.vectors, 2);
        assert!(!after.pending);
        assert!(!after.limited);
        assert_eq!(after.vector_limit, image_limit());

        let report = crate::status(&reader).unwrap();
        assert_eq!(report["images"]["enabled"], true);
        assert_eq!(report["images"]["vectors"], 2);
        assert_eq!(report["images"]["pending"], false);
        assert_eq!(report["images"]["limited"], false);
        assert_eq!(report["images"]["vector_limit"], image_limit());

        // A watcher may see a replacement at the original path with the same size and
        // second-resolution mtime. Its full file stamp must still requeue only this image.
        let replacement = root_a.join("replacement");
        fs::write(&replacement, png).unwrap();
        set_mtime(&replacement, 1_700_000_000);
        fs::rename(&replacement, &old_img).unwrap();
        let scope = saved_index_scope(&reader).unwrap().unwrap();
        let watch_scope = crate::index::Coverage::new(database.clone(), &scope).unwrap();
        let changed = crate::index::apply_changes_tracked(
            writer.as_mut().unwrap(),
            &watch_scope,
            [(old_img.clone(), false)].into(),
        )
        .unwrap();
        assert!(changed.changed);
        let stale = coverage(&reader).unwrap();
        assert!(stale.pending && stale.vectors == 1);

        // Full scans also see coarse bulk metadata. A changed mtime invalidates the
        // other stored image even without another unindexed file to trigger a pass.
        set_mtime(&new_img, 1_700_015_000);
        crate::scan(&database, &scope).unwrap();
        let stale = coverage(&reader).unwrap();
        assert!(stale.pending && stale.vectors == 0);
        let (step, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            4,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(step.unwrap().0.indexed, 2);
        crate::scan(&database, &scope).unwrap();
        let fresh = coverage(&reader).unwrap();
        assert!(!fresh.pending && fresh.vectors == 2);
        assert_eq!(
            rank_with_query(&reader, &mut ImageCache::default(), &query_vector(), 5)
                .unwrap()
                .len(),
            2
        );

        // An un-decodable / corrupt image is recorded in image_skip so coverage().pending settles to false
        // until the item's mtime changes.
        let bad_img = root_z.join("bad.png");
        fs::write(&bad_img, b"not a valid png payload").unwrap();
        set_mtime(&bad_img, 1_700_020_000);
        crate::scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                content_roots: Some(vec![root_a.clone(), root_z.clone()]),
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        assert!(coverage(&reader).unwrap().pending);
        let (skip_step, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            4,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(skip_step.unwrap().0.skipped, 1);
        assert!(!coverage(&reader).unwrap().pending);

        // Updating mtime on item clears image_skip via SQLite trigger so it becomes pending again.
        let tx = writer.as_mut().unwrap();
        tx.execute(
            "UPDATE item SET mtime=?1 WHERE path=?2",
            params![1_700_030_000_i64, bad_img.to_str().unwrap()],
        )
        .unwrap();
        assert!(coverage(&reader).unwrap().pending);

        drop(writer);
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    const TINY_PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08, 0xd7, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00,
        0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];

    #[cfg(target_os = "macos")]
    fn axis_vec(axis: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; DIMENSIONS];
        v[axis] = 1.0;
        v
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn batch_encode_preserves_order_across_mixed_valid_unreadable_and_reused_rows() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-mixed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();

        let set_mtime = |path: &Path, secs: u64| {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_times(
                fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)),
            )
            .unwrap();
        };

        let a_reused = images.join("a_reused.png");
        let b_valid = images.join("b_valid.png");
        let c_corrupt = images.join("c_corrupt.png");
        let d_missing = images.join("d_missing.png");
        let e_valid = images.join("e_valid.png");

        fs::write(&a_reused, TINY_PNG).unwrap();
        fs::write(&b_valid, TINY_PNG).unwrap();
        fs::write(&c_corrupt, b"corrupt image bytes").unwrap();
        fs::write(&d_missing, TINY_PNG).unwrap();
        fs::write(&e_valid, TINY_PNG).unwrap();

        set_mtime(&a_reused, 1_700_000_500);
        set_mtime(&b_valid, 1_700_000_400);
        set_mtime(&c_corrupt, 1_700_000_300);
        set_mtime(&d_missing, 1_700_000_200);
        set_mtime(&e_valid, 1_700_000_100);

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();

        // Remove d_missing after scan so Phase 1 marks it unreadable.
        fs::remove_file(&d_missing).unwrap();

        // Pre-populate a_reused with axis 1 so Phase 1 reuses it.
        let writer_conn = open_write(&database, false).unwrap().0;
        ensure_schema(&writer_conn).unwrap();
        writer_conn
            .execute(
                "INSERT INTO image_embedding VALUES ((SELECT id FROM item WHERE path=?1), ?2, ?3, ?4)",
                params![
                    a_reused.to_str().unwrap(),
                    MODEL_ID,
                    local_stamp(&a_reused, false).unwrap(),
                    pack(&axis_vec(1))
                ],
            )
            .unwrap();
        drop(writer_conn);

        struct BatchOrderEncoder {
            calls: std::sync::Arc<Mutex<Vec<usize>>>,
        }
        impl ImageEncoder for BatchOrderEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                unreachable!("batch step must call encode_image_batch")
            }
            fn encode_image_batch(
                &mut self,
                images: &[&[u8]],
                _: Option<&AtomicBool>,
            ) -> Result<Vec<Option<Vec<f32>>>> {
                self.calls.lock().unwrap().push(images.len());
                Ok((0..images.len()).map(|i| Some(axis_vec(10 + i))).collect())
            }
        }

        let reader = open_read(&database).unwrap();
        let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mut writer = None;
        let mut worker = None;
        let mut connect = Some(|| {
            Ok(BatchOrderEncoder {
                calls: calls.clone(),
            })
        });
        let (step, stopped) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            8,
            None,
            None,
            false,
        )
        .unwrap();
        assert!(!stopped);
        let (batch, _) = step.unwrap();
        assert_eq!(
            (batch.processed, batch.indexed, batch.reused, batch.skipped),
            (5, 2, 1, 2)
        );
        assert!(batch.next_after.is_none());
        assert_eq!(*calls.lock().unwrap(), vec![2]);

        let unpack_axis = |path: &Path| -> usize {
            let blob: Vec<u8> = reader
                .query_row(
                    "SELECT e.vector FROM image_embedding e JOIN item i USING(id) WHERE i.path=?1",
                    [path.to_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(blob.len(), DIMENSIONS * 2);
            (0..DIMENSIONS)
                .max_by(|&a, &b| {
                    let fa = half_to_f32(&blob[a * 2..a * 2 + 2]);
                    let fb = half_to_f32(&blob[b * 2..b * 2 + 2]);
                    fa.total_cmp(&fb)
                })
                .unwrap()
        };
        assert_eq!(unpack_axis(&a_reused), 1);
        assert_eq!(unpack_axis(&b_valid), 10);
        assert_eq!(unpack_axis(&e_valid), 11);
        let skipped_count: i64 = reader
            .query_row("SELECT count(*) FROM image_skip", [], |r| r.get(0))
            .unwrap();
        assert_eq!(skipped_count, 2);

        drop(writer);
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    fn half_to_f32(bytes: &[u8]) -> f32 {
        let bits = u16::from_le_bytes([bytes[0], bytes[1]]);
        let sign = ((bits & 0x8000) as u32) << 16;
        let exp = (bits >> 10) & 0x1f;
        let frac = (bits & 0x03ff) as u32;
        if exp == 0 {
            f32::from_bits(sign)
        } else {
            f32::from_bits(sign | (((exp as u32) + 112) << 23) | (frac << 13))
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mid_batch_stop_pins_cursor_to_last_completed_row_without_skipping_unencoded_rows() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-midstop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();

        let set_mtime = |path: &Path, secs: u64| {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_times(
                fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)),
            )
            .unwrap();
        };

        let r0 = images.join("r0_reused.png");
        let r1 = images.join("r1_corrupt.png");
        let r2 = images.join("r2_valid.png");
        let r3 = images.join("r3_valid.png");
        let r4 = images.join("r4_reused.png");
        fs::write(&r0, TINY_PNG).unwrap();
        fs::write(&r1, b"bad").unwrap();
        fs::write(&r2, TINY_PNG).unwrap();
        fs::write(&r3, TINY_PNG).unwrap();
        fs::write(&r4, TINY_PNG).unwrap();
        for (p, m) in [
            (&r0, 1_700_000_500),
            (&r1, 1_700_000_400),
            (&r2, 1_700_000_300),
            (&r3, 1_700_000_200),
            (&r4, 1_700_000_100),
        ] {
            set_mtime(p, m);
        }

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();

        let writer = open_write(&database, false).unwrap().0;
        ensure_schema(&writer).unwrap();
        for p in [&r0, &r4] {
            writer
                .execute(
                    "INSERT INTO image_embedding VALUES ((SELECT id FROM item WHERE path=?1), ?2, ?3, ?4)",
                    params![
                        p.to_str().unwrap(),
                        MODEL_ID,
                        local_stamp(p, false).unwrap(),
                        pack(&query_vector())
                    ],
                )
                .unwrap();
        }
        drop(writer);

        struct StopAfterFirstEncoder {
            stop_on_encode: bool,
        }
        impl ImageEncoder for StopAfterFirstEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
            fn encode_image_batch(
                &mut self,
                images: &[&[u8]],
                stop: Option<&AtomicBool>,
            ) -> Result<Vec<Option<Vec<f32>>>> {
                let mut out = Vec::with_capacity(images.len());
                for (idx, _) in images.iter().enumerate() {
                    if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                        out.push(None);
                    } else {
                        out.push(Some(query_vector()));
                        if self.stop_on_encode
                            && idx == 0
                            && let Some(flag) = stop
                        {
                            flag.store(true, Ordering::Release);
                        }
                    }
                }
                Ok(out)
            }
        }

        let stop = AtomicBool::new(false);
        let mut first_batches = Vec::new();
        let mut cursor = None;
        image_stream_with(
            &database,
            || {
                Ok(StopAfterFirstEncoder {
                    stop_on_encode: true,
                })
            },
            None,
            5,
            &stop,
            |batch| {
                first_batches.push((
                    batch.processed,
                    batch.indexed,
                    batch.reused,
                    batch.skipped,
                    batch.next_after.is_some(),
                ));
                cursor = batch.next_after.clone();
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();
        // Rows completed before r3 (where encode returned None): r0 (reused), r1 (skip), r2 (indexed).
        // r4 (reused) comes after r3 and MUST NOT be counted before r3 is visited.
        assert_eq!(first_batches, [(3, 1, 1, 1, true)]);
        assert_eq!(image_status(&database).unwrap().vectors, 3);

        // Resuming from next_after visits r3 (indexed) and r4 (reused).
        let stop2 = AtomicBool::new(false);
        let mut resumed_batches = Vec::new();
        image_stream_with(
            &database,
            || {
                Ok(StopAfterFirstEncoder {
                    stop_on_encode: false,
                })
            },
            cursor.as_deref(),
            5,
            &stop2,
            |batch| {
                resumed_batches.push((
                    batch.processed,
                    batch.indexed,
                    batch.reused,
                    batch.skipped,
                    batch.next_after.is_some(),
                ));
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(resumed_batches, [(2, 1, 1, 0, false)]);
        assert_eq!(image_status(&database).unwrap().vectors, 4);

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn image_stream_invokes_pace_between_batches_only() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-pace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        for i in 0..5 {
            fs::write(images.join(format!("p-{i}.png")), TINY_PNG).unwrap();
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();

        struct SimpleEncoder;
        impl ImageEncoder for SimpleEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
        }

        let stop = AtomicBool::new(false);
        let events = std::cell::RefCell::new(Vec::new());
        image_stream_with(
            &database,
            || Ok(SimpleEncoder),
            None,
            2,
            &stop,
            |_| {
                events.borrow_mut().push("emit");
                Ok(())
            },
            &mut |elapsed, flag| {
                assert!(!flag.load(Ordering::Acquire));
                let _ = elapsed;
                events.borrow_mut().push("pace");
            },
        )
        .unwrap();
        assert_eq!(*events.borrow(), ["emit", "pace", "emit", "pace", "emit"]);

        // Stopping on the first batch must never invoke pace.
        let writer = open_write(&database, false).unwrap().0;
        writer.execute("DELETE FROM image_embedding", []).unwrap();
        drop(writer);
        struct StopOnFirst;
        impl ImageEncoder for StopOnFirst {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
            fn encode_image_batch(
                &mut self,
                images: &[&[u8]],
                stop: Option<&AtomicBool>,
            ) -> Result<Vec<Option<Vec<f32>>>> {
                if let Some(flag) = stop {
                    flag.store(true, Ordering::Release);
                }
                Ok(vec![Some(query_vector()), None][..images.len()].to_vec())
            }
        }
        let stop2 = AtomicBool::new(false);
        let stop_events = std::cell::RefCell::new(Vec::new());
        image_stream_with(
            &database,
            || Ok(StopOnFirst),
            None,
            2,
            &stop2,
            |_| {
                stop_events.borrow_mut().push("emit");
                Ok(())
            },
            &mut |_, _| stop_events.borrow_mut().push("pace"),
        )
        .unwrap();
        assert_eq!(*stop_events.borrow(), ["emit"]);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transient_vs_permanent_read_failure_classification() {
        let missing = Path::new("/nonexistent/image.png");
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::Interrupted,
            io::ErrorKind::TimedOut,
        ] {
            let err = anyhow::Error::new(io::Error::new(kind, "transient"));
            assert!(
                !should_cache_read_failure(missing, &err),
                "transient {kind:?} must not populate image_skip"
            );
        }
        assert!(!should_cache_read_failure(
            missing,
            &anyhow::anyhow!("file changed while reading")
        ));
        assert!(should_cache_read_failure(
            missing,
            &anyhow::anyhow!("file exceeded size limit")
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn transient_permission_denied_images_are_not_skipped_and_retry_without_mtime_change() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-image-retry-transient-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        let blocked_dir = images.join("locked");
        fs::create_dir_all(&blocked_dir).unwrap();

        let good = images.join("good.png");
        let corrupt = images.join("corrupt.png");
        let blocked_file = images.join("blocked.png");
        let blocked_nested = blocked_dir.join("nested.png");
        fs::write(&good, TINY_PNG).unwrap();
        fs::write(&corrupt, b"corrupt image bytes").unwrap();
        fs::write(&blocked_file, TINY_PNG).unwrap();
        fs::write(&blocked_nested, TINY_PNG).unwrap();

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&database, Some(&images)).unwrap();

        fs::set_permissions(&blocked_file, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&blocked_dir, fs::Permissions::from_mode(0o000)).unwrap();

        struct SimpleEncoder;
        impl ImageEncoder for SimpleEncoder {
            fn encode_image_bytes(&mut self, _: &[u8]) -> Result<Vec<f32>> {
                Ok(query_vector())
            }
        }

        let reader = open_read(&database).unwrap();
        let mut writer = None;
        let mut worker = None;
        let mut connect = Some(|| Ok(SimpleEncoder));
        let (step1, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            8,
            None,
            None,
            false,
        )
        .unwrap();

        fs::set_permissions(&blocked_dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&blocked_file, fs::Permissions::from_mode(0o644)).unwrap();

        let (batch1, _) = step1.unwrap();
        assert_eq!((batch1.indexed, batch1.skipped), (1, 3));

        // Only the deterministic corrupt image enters image_skip; transient errors stay retryable.
        let skipped_paths: Vec<String> = reader
            .prepare("SELECT i.path FROM image_skip s JOIN item i USING(id)")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(skipped_paths, vec![corrupt.to_str().unwrap().to_owned()]);
        assert!(coverage(&reader).unwrap().pending);

        let (step2, _) = image_batch_step(
            &database,
            &reader,
            &mut writer,
            &mut connect,
            &mut worker,
            None,
            8,
            None,
            None,
            false,
        )
        .unwrap();
        let (batch2, _) = step2.unwrap();
        assert_eq!((batch2.indexed, batch2.skipped), (2, 0));
        assert!(!coverage(&reader).unwrap().pending);

        drop(writer);
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rank_images_activates_coarse_ivf_shortlist_and_preserves_exact_top10_recall() {
        const ROWS: usize = 4_500; // >= IVF_MIN_ROWS (4096) activates CoarseIvf
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-img-ivf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let db = root.join("index.sqlite");
        let (mut writer, _lease) = crate::open_write(&db, false).unwrap();

        let query = query_vector();
        let mut seed = 0x1a9e_2026_0001_u64;
        let mut next_f32 = || -> f32 {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let u = ((z ^ (z >> 31)) >> 40) as f32 / ((1_u32 << 24) as f32);
            u * 2.0 - 1.0
        };

        // Create 10 real resident image files for planted Top-10 targets (local_stamp verifies disk files).
        let planted: Vec<(usize, f32, String, String)> = (0..10)
            .map(|rank| {
                let idx = rank * 421 + 13;
                let name = format!("img_{idx:04}.png");
                let path = images.join(&name);
                fs::write(&path, format!("fixture image {idx}")).unwrap();
                let stamp = local_stamp(&path, false).unwrap();
                (
                    idx,
                    0.97 - (rank as f32) * 0.015,
                    path.to_string_lossy().into_owned(),
                    stamp,
                )
            })
            .collect();
        let planted_map: std::collections::HashMap<usize, (f32, &str, &str)> = planted
            .iter()
            .map(|(idx, alpha, path, stamp)| (*idx, (*alpha, path.as_str(), stamp.as_str())))
            .collect();

        let mut matrix = QuantizedMatrix::<ImageRow>::new(DIMENSIONS);
        let tx = writer.transaction().unwrap();
        for idx in 0..ROWS {
            let id = (idx + 1) as i64;
            let name = format!("img_{idx:04}.png");
            let mut v = vec![0.0_f32; DIMENSIONS];
            for slot in v.iter_mut().take(32) {
                *slot = next_f32();
            }
            let (path_s, stamp_s) = if let Some(&(alpha, p, st)) = planted_map.get(&idx) {
                v[0] = 0.0;
                let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                let beta = (1.0 - alpha * alpha).sqrt();
                for x in &mut v {
                    *x = (*x / n) * beta;
                }
                v[0] = alpha;
                (p.to_owned(), st.to_owned())
            } else {
                v[0] *= 0.1;
                let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                for x in &mut v {
                    *x /= n;
                }
                (
                    images.join(&name).to_string_lossy().into_owned(),
                    "0:0:10:1:0".to_owned(),
                )
            };
            let blob = pack(&v);
            if planted_map.contains_key(&idx) {
                tx.execute(
                    "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                    params![id, MODEL_ID, &stamp_s, &blob],
                )
                .unwrap();
            }
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: path_s.into_boxed_str(),
                    name: name.into_boxed_str(),
                    availability: "local".into(),
                    stamp: stamp_s.into_boxed_str(),
                },
                &blob,
            ));
        }
        tx.commit().unwrap();
        drop((writer, _lease));

        matrix.ensure_ivf();
        assert!(
            matrix.has_ivf(),
            "4500-image matrix must activate CoarseIvf"
        );

        let reader = open_read(&db).unwrap();
        let hits = read_snapshot(&reader, |snapshot| {
            Ok(rank_images(snapshot, &matrix, &query, 10))
        })
        .unwrap();
        assert_eq!(hits.len(), 10);
        let expected_names: Vec<String> = planted
            .iter()
            .map(|(idx, ..)| format!("img_{idx:04}.png"))
            .collect();
        let got_names: Vec<String> = hits.into_iter().map(|h| h.name).collect();
        assert_eq!(
            got_names, expected_names,
            "CoarseIvf two-stage rank_images must recover exact Top-10 ordering"
        );
        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn count_images_query_plan_drives_from_image_embedding_not_item_path_index() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-img-count-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let media = root.join("media");
        fs::create_dir_all(&media).unwrap();
        let photo = media.join("shot.png");
        fs::write(&photo, "img").unwrap();
        let db = root.join("index.sqlite");
        crate::scan(
            &db,
            &Scope {
                roots: vec![media.clone()],
                documents: true,
                content_roots: Some(vec![media.clone()]),
                ..Scope::default()
            },
        )
        .unwrap();

        let (mut writer, _lease) = open_write(&db, false).unwrap();
        {
            let tx = writer.transaction().unwrap();
            // Seed many non-image items so SQLite statistics see a huge `item` table vs tiny `image_embedding`.
            for i in 0..2000 {
                let p = media.join(format!("file_{i:04}.txt"));
                let ps = p.to_string_lossy();
                tx.execute(
                    "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                     VALUES(?1,?2,'file','local',?2,'','',?1,100)",
                    params![ps.as_ref(), format!("file_{i:04}.txt")],
                )
                .unwrap();
            }
            let img_id: i64 = tx
                .query_row(
                    "SELECT id FROM item WHERE path=?1",
                    [photo.to_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            tx.execute(
                "INSERT INTO image_embedding VALUES (?1,?2,'0:0:3:1:0',?3)",
                params![img_id, MODEL_ID, pack(&query_vector())],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        writer.execute_batch("ANALYZE;").unwrap();
        drop((writer, _lease));

        let reader = open_read(&db).unwrap();
        let plan: Vec<String> = reader
            .prepare(&format!("EXPLAIN QUERY PLAN {IMAGE_COUNT_SQL}"))
            .unwrap()
            .query_map(params![MODEL_ID, LEGACY_VECTOR_BYTES], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let joined = plan.join(" | ");
        let scan_e_idx = plan
            .iter()
            .position(|line| line.contains("SCAN e"))
            .unwrap_or_else(|| {
                panic!("count_images must drive from image_embedding (SCAN e): {joined}")
            });
        let search_i_idx = plan
            .iter()
            .position(|line| line.contains("SEARCH i USING INTEGER PRIMARY KEY"))
            .unwrap_or_else(|| {
                panic!("count_images must join item via INTEGER PRIMARY KEY: {joined}")
            });
        assert!(
            scan_e_idx < search_i_idx,
            "image_embedding must drive before item lookup: {joined}"
        );
        assert!(
            !joined.contains("sqlite_autoindex_item_1"),
            "count_images must NEVER scan item path index sqlite_autoindex_item_1: {joined}"
        );

        let rules = Rules::read(&reader).unwrap().unwrap();
        assert_eq!(count_images(&reader, &rules).unwrap(), 1);
        assert!(read_has_vectors(&reader).unwrap());
        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn batched_rank_images_matches_baseline_including_missing_and_malformed_vectors() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-img-parity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let db = root.join("index.sqlite");
        let (mut writer, _lease) = crate::open_write(&db, false).unwrap();

        let query = query_vector();
        let make_vec = |alpha: f32, slot: usize| -> Vec<f32> {
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = alpha;
            v[1 + (slot % (DIMENSIONS - 1))] = (1.0 - alpha * alpha).max(0.0).sqrt();
            v
        };

        // 0: normal exact vector (0.96)
        // 1: missing row in image_embedding -> keeps Stage 1 approximate score (~0.93)
        // 2: malformed blob in image_embedding -> keeps Stage 1 approximate score (~0.91)
        // 3: wrong model in image_embedding -> keeps Stage 1 approximate score (~0.89)
        // 4 & 5: exact tie (0.87) -> path ascending tie-break (a_tie.png before b_tie.png)
        let specs: &[(i64, &str, f32, &str)] = &[
            (1, "exact.png", 0.96, "exact"),
            (2, "missing.png", 0.93, "missing"),
            (3, "malformed.png", 0.91, "malformed"),
            (4, "wrong_model.png", 0.89, "wrong_model"),
            (5, "b_tie.png", 0.87, "exact"),
            (6, "a_tie.png", 0.87, "exact"),
        ];

        let mut matrix = QuantizedMatrix::<ImageRow>::new(DIMENSIONS);
        let tx = writer.transaction().unwrap();
        for &(id, name, alpha, mode) in specs {
            let path = images.join(name);
            fs::write(&path, format!("fixture {name}")).unwrap();
            let stamp = local_stamp(&path, false).unwrap();
            let blob = pack(&make_vec(alpha, id as usize));
            match mode {
                "exact" => {
                    tx.execute(
                        "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                        params![id, MODEL_ID, &stamp, &blob],
                    )
                    .unwrap();
                }
                "malformed" => {
                    tx.execute(
                        "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                        params![id, MODEL_ID, &stamp, vec![1u8, 2, 3, 4]],
                    )
                    .unwrap();
                }
                "wrong_model" => {
                    tx.execute(
                        "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                        params![id, "other-model", &stamp, &blob],
                    )
                    .unwrap();
                }
                "missing" => {}
                _ => unreachable!(),
            }
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: path.to_string_lossy().into_owned().into_boxed_str(),
                    name: name.into(),
                    availability: "local".into(),
                    stamp: stamp.into_boxed_str(),
                },
                &blob,
            ));
        }
        tx.commit().unwrap();
        drop((writer, _lease));

        let reader = open_read(&db).unwrap();
        let hits = read_snapshot(&reader, |snapshot| {
            Ok(rank_images(snapshot, &matrix, &query, 10))
        })
        .unwrap();

        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "exact.png",
                "missing.png",
                "malformed.png",
                "wrong_model.png",
                "a_tie.png",
                "b_tie.png",
            ]
        );
        // Exact vector was rescored from SQLite, while missing/malformed/wrong-model kept Stage 1 scores.
        let stage1_scores: Vec<f32> = matrix.scores(&query).collect();
        assert_eq!(hits[1].score, Some(f64::from(stage1_scores[1])));
        assert_eq!(hits[2].score, Some(f64::from(stage1_scores[2])));
        assert_eq!(hits[3].score, Some(f64::from(stage1_scores[3])));
        assert_eq!(hits[4].score, hits[5].score);

        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rank_images_stage2_executes_o1_sqlite_queries_across_limits() {
        use rusqlite::ffi;
        use std::ffi::{CStr, c_char, c_int, c_void};

        #[derive(Default)]
        struct StmtCounts {
            total: usize,
            vec_fetch: usize,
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
                if s.contains("FROM image_embedding") {
                    counts.vec_fetch += 1;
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

        for &(label, rows, use_ivf) in &[("ivf", 4_200usize, true), ("non_ivf", 1_000usize, false)]
        {
            let root = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("lumen-img-o1-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let images = root.join("images");
            fs::create_dir_all(&images).unwrap();
            let db = root.join("index.sqlite");
            let (mut writer, _lease) = crate::open_write(&db, false).unwrap();

            let query = query_vector();
            let mut seed = 0x1a9e_2026_2001_u64;
            let mut next_f32 = || -> f32 {
                seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = seed;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                let u = ((z ^ (z >> 31)) >> 40) as f32 / ((1_u32 << 24) as f32);
                u * 2.0 - 1.0
            };

            let mut matrix = QuantizedMatrix::<ImageRow>::new(DIMENSIONS);
            let tx = writer.transaction().unwrap();
            for idx in 0..rows {
                let id = (idx + 1) as i64;
                let name = format!("img_{idx:04}.png");
                let mut v = vec![0.0_f32; DIMENSIONS];
                for slot in v.iter_mut().take(32) {
                    *slot = next_f32();
                }
                let is_aligned = idx < 120;
                let (path_s, stamp_s) = if is_aligned {
                    let alpha = 0.96 - (idx as f32) * 0.001;
                    v[0] = 0.0;
                    let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                    let beta = (1.0 - alpha * alpha).sqrt();
                    for x in &mut v {
                        *x = (*x / n) * beta;
                    }
                    v[0] = alpha;
                    let path = images.join(&name);
                    fs::write(&path, format!("fixture image {idx}")).unwrap();
                    let stamp = local_stamp(&path, false).unwrap();
                    (path.to_string_lossy().into_owned(), stamp)
                } else {
                    v[0] *= 0.08;
                    let n = v.iter().map(|&x| x * x).sum::<f32>().sqrt().max(1e-6);
                    for x in &mut v {
                        *x /= n;
                    }
                    (
                        images.join(&name).to_string_lossy().into_owned(),
                        "0:0:10:1:0".to_owned(),
                    )
                };
                let blob = pack(&v);
                if is_aligned {
                    tx.execute(
                        "INSERT INTO image_embedding VALUES (?1,?2,?3,?4)",
                        params![id, MODEL_ID, &stamp_s, &blob],
                    )
                    .unwrap();
                }
                assert!(matrix.push_with_id(
                    id,
                    ImageRow {
                        id,
                        path: path_s.into_boxed_str(),
                        name: name.into_boxed_str(),
                        availability: "local".into(),
                        stamp: stamp_s.into_boxed_str(),
                    },
                    &blob,
                ));
            }
            tx.commit().unwrap();
            drop((writer, _lease));

            if use_ivf {
                matrix.ensure_ivf();
                assert!(matrix.has_ivf());
            } else {
                assert!(!matrix.has_ivf());
            }

            let reader = open_read(&db).unwrap();
            let measure = |limit: usize| -> (usize, StmtCounts) {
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
                    Ok(rank_images(snapshot, &matrix, &query, limit))
                })
                .unwrap();
                drop(guard);
                (hits.len(), counts)
            };

            let (len_16, c16) = measure(16);
            let (len_100, c100) = measure(100);
            assert_eq!(len_16, 16, "{label}: expected 16 hits");
            assert_eq!(len_100, 100, "{label}: expected 100 hits");
            assert_eq!(c16.vec_fetch, 1, "{label} limit=16 vec_fetch");
            assert_eq!(c100.vec_fetch, 1, "{label} limit=100 vec_fetch");
            assert_eq!(
                c16.total, c100.total,
                "{label}: SQLite statement count must stay O(1) as limit grows 16 -> 100"
            );

            drop(reader);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn has_image_vectors_and_session_warm_preload_matrix_in_o1() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-warm-o1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();
        let photo = images.join("deer.jpg");
        fs::write(&photo, "precomputed deer image fixture").unwrap();

        let db = root.join("index.db");
        crate::scan(
            &db,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        assert!(!has_image_vectors(&db).unwrap());

        let model = GemmaModel::installed(Some(&root)).unwrap();
        let mut empty_session =
            ImageSearchSession::open(&db, &model, root.join("missing-mmproj.gguf")).unwrap();
        // Empty image DB must return Ok(()) on warm() without touching missing model/projector.
        empty_session.warm().unwrap();
        assert!(!empty_session.is_warm());
        assert_eq!(empty_session.cached_matrix_bytes(), 0);
        drop(empty_session);

        image_scope(&db, Some(&images)).unwrap();
        assert!(!has_image_vectors(&db).unwrap());

        let writer = Connection::open(&db).unwrap();
        let stamp = local_stamp(&photo, false).unwrap();
        let vector = pack(&query_vector());
        writer
            .execute(
                "INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4",
                params![MODEL_ID, stamp, vector, photo.to_str().unwrap()],
            )
            .unwrap();
        assert!(has_image_vectors(&db).unwrap());

        let mut session = ImageSearchSession::open(&db, &model, "unused-projector".into()).unwrap();
        session.worker = Some(GemmaQuery::Fixture(Box::new(|| {
            panic!("warm() must not encode any query text")
        })));
        assert!(!session.is_warm());
        session.warm().unwrap();
        assert!(session.is_warm());
        assert!(session.cached_matrix_bytes() > 0);
        assert_eq!(session.matrix.full_load_count(), 1);

        // Subsequent search hits the prewarmed in-memory matrix with 0 additional reloads.
        session.set_worker_for_test(GemmaQuery::Fixture(Box::new(query_vector)));
        let hits = session.search("鹿", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "deer.jpg");
        assert_eq!(session.matrix.full_load_count(), 1);

        image_scope(&db, None).unwrap();
        assert!(!has_image_vectors(&db).unwrap());

        drop(session);
        drop(writer);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn image_search_dynamic_limit_progressive_cache_and_eviction() {
        use std::sync::Arc;

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-image-dyn-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();

        // 260 deer matches (along e_0), 65 sunset matches (along e_1), 400 noise images (along e_3).
        // Total = 725 images (> 512 so shortlist_cap scaling 192 -> 384 -> 512 is exercised).
        let mut specs: Vec<(PathBuf, Vec<f32>)> = Vec::with_capacity(725);
        for i in 0..260 {
            let path = images.join(format!("deer-{i:03}.jpg"));
            fs::write(&path, b"img").unwrap();
            let c = 0.99_f32 - (i as f32) * 0.0005;
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = c;
            v[2] = (1.0 - c * c).sqrt();
            specs.push((path, v));
        }
        for j in 0..65 {
            let path = images.join(format!("sunset-{j:03}.jpg"));
            fs::write(&path, b"img").unwrap();
            let c = 0.98_f32 - (j as f32) * 0.001;
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[1] = c;
            v[2] = (1.0 - c * c).sqrt();
            specs.push((path, v));
        }
        for k in 0..400 {
            let path = images.join(format!("noise-{k:03}.jpg"));
            fs::write(&path, b"img").unwrap();
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[3] = 1.0;
            specs.push((path, v));
        }

        let db = root.join("index.db");
        crate::scan(
            &db,
            &Scope {
                roots: vec![images.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        image_scope(&db, Some(&images)).unwrap();

        let mut writer = Connection::open(&db).unwrap();
        {
            let tx = writer.transaction().unwrap();
            let mut stmt = tx
                .prepare("INSERT INTO image_embedding SELECT id,?1,?2,?3 FROM item WHERE path=?4")
                .unwrap();
            for (path, vec) in &specs {
                let stamp = local_stamp(path, false).unwrap();
                stmt.execute(params![MODEL_ID, stamp, pack(vec), path.to_str().unwrap()])
                    .unwrap();
            }
            drop(stmt);
            tx.commit().unwrap();
        }

        let model = GemmaModel::installed(Some(&root)).unwrap();
        let mut session = ImageSearchSession::open(&db, &model, "unused-projector".into()).unwrap();

        // Scripted query vectors per encode call:
        // call 1 ("deer") -> e_0
        // call 2 ("鹿" -> "鹿的照片") -> e_0
        // call 3+ ("sunset") -> e_1
        let encode_calls = Arc::new(AtomicUsize::new(0));
        let encode_calls_cb = encode_calls.clone();
        session.set_worker_for_test(GemmaQuery::Fixture(Box::new(move || {
            let call = encode_calls_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let mut v = vec![0.0_f32; DIMENSIONS];
            if call <= 2 {
                v[0] = 1.0;
            } else {
                v[1] = 1.0;
            }
            v
        })));

        // Progressive expansion 48 -> 96 -> 160 -> 240 -> 999 encodes "deer" ONLY ONCE,
        // and each page is an exact deterministic prefix of the wider page.
        let hits_48 = session.search("deer", 48).unwrap();
        assert_eq!(hits_48.len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert!(hits_48.iter().all(|h| h.name.starts_with("deer-")));

        let hits_96 = session.search("deer", 96).unwrap();
        assert_eq!(hits_96.len(), 96);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            hits_48.iter().map(|h| &h.path).collect::<Vec<_>>(),
            hits_96[..48].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let hits_160 = session.search("  deer  ", 160).unwrap();
        assert_eq!(hits_160.len(), 160);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            hits_96.iter().map(|h| &h.path).collect::<Vec<_>>(),
            hits_160[..96].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let hits_240 = session.search("deer", 240).unwrap();
        assert_eq!(hits_240.len(), MAX_IMAGE_RESULTS);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);
        assert_eq!(
            hits_160.iter().map(|h| &h.path).collect::<Vec<_>>(),
            hits_240[..160].iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        // Requests above MAX_IMAGE_RESULTS clamp cleanly to 240 without re-encoding.
        let hits_clamped = session.search("deer", 999).unwrap();
        assert_eq!(hits_clamped.len(), MAX_IMAGE_RESULTS);
        assert_eq!(encode_calls.load(Ordering::Acquire), 1);

        // Single-Han normalization ("鹿" -> "鹿的照片") keys the 1-entry cache on image_query(text).
        let han_48 = session.search("鹿", 48).unwrap();
        assert_eq!(han_48.len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 2);
        let han_96 = session.search("鹿的照片", 96).unwrap();
        assert_eq!(han_96.len(), 96);
        assert_eq!(encode_calls.load(Ordering::Acquire), 2);

        // Relevance-driven floor: only 65 sunset images pass adaptive_floor (> 20, < 240);
        // all 660 orthogonal images below adaptive_floor are filtered out.
        let sunset_hits = session.search("sunset", MAX_IMAGE_RESULTS).unwrap();
        assert_eq!(sunset_hits.len(), 65);
        assert_eq!(encode_calls.load(Ordering::Acquire), 3);
        assert!(sunset_hits.iter().all(|h| h.name.starts_with("sunset-")));

        // Non-evicting evict_idle preserves the 1-entry query cache.
        assert!(!session.evict_idle(Duration::from_secs(3600)));
        assert_eq!(session.search("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 3);

        // Evicting evict_idle clears last_image_query so the next query re-encodes.
        assert!(session.evict_idle(Duration::ZERO));
        assert_eq!(session.search("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 4);

        // release_cached_matrices clears last_image_query so the next query re-encodes.
        assert!(session.release_cached_matrices());
        assert_eq!(session.search("sunset", 48).unwrap().len(), 48);
        assert_eq!(encode_calls.load(Ordering::Acquire), 5);

        // Resetting the worker clears last_image_query as well.
        let reset_calls = Arc::new(AtomicUsize::new(0));
        let reset_calls_cb = reset_calls.clone();
        session.set_worker_for_test(GemmaQuery::Fixture(Box::new(move || {
            reset_calls_cb.fetch_add(1, Ordering::AcqRel);
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[1] = 1.0;
            v
        })));
        assert_eq!(session.search("sunset", 48).unwrap().len(), 48);
        assert_eq!(reset_calls.load(Ordering::Acquire), 1);

        drop(session);
        drop(writer);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rank_images_prevents_cloud_placeholder_and_evicted_shortlist_starvation() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-image-placeholder-starve-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&root);
        let images = root.join("images");
        fs::create_dir_all(&images).unwrap();

        let query = query_vector();
        let db = root.join("index.db");
        let (mut writer, _lease) = open_write(&db, false).unwrap();
        ensure_schema(&writer).unwrap();

        // Build an IVF-scale matrix (>= 4096 rows) reproducing the real 30k-image OneDrive failure:
        // - 80 known cloud `"placeholder"` rows with highest cosine (0.999..0.991)
        // - 150 higher-scoring `"provider_metadata_only"` rows evicted/missing on disk (0.990..0.945)
        // - 60 resident `"local"` images on disk (0.940..0.910)
        // - 3,900 orthogonal background images (0.0) so CoarseIvf (>= 4096) activates!
        let mut resident_expected: Vec<String> = Vec::with_capacity(60);
        let mut matrix = QuantizedMatrix::<ImageRow>::new(DIMENSIONS);
        let tx = writer.transaction().unwrap();
        let mut next_id = 1_i64;

        // 1. 80 `"placeholder"` rows (must be skipped BEFORE shortlist slot cap & BEFORE Stage-2 SQL).
        for i in 0..80 {
            let id = next_id;
            next_id += 1;
            let path = images.join(format!("cloud-placeholder-{i:03}.jpg"));
            // Even if a file existed, availability == "placeholder" must never be fetched or shortlisted.
            let c = 0.999_f32 - (i as f32) * 0.0001;
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = c;
            v[1] = (1.0 - c * c).sqrt();
            let packed = pack(&v);
            let p_str = path.to_str().unwrap();
            let name = format!("cloud-placeholder-{i:03}.jpg");
            tx.execute(
                "INSERT INTO item VALUES(?1,?2,?3,'file','placeholder',?3,'jpg','',?4,0)",
                params![id, p_str, name, images.to_str().unwrap()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO image_embedding(id,model,stamp,vector) VALUES(?1,?2,'0:0',?3)",
                params![id, MODEL_ID, &packed],
            )
            .unwrap();
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: p_str.into(),
                    name: name.into(),
                    availability: "placeholder".into(),
                    stamp: "0:0".into(),
                },
                &packed,
            ));
        }

        // 2. 150 higher-scoring evicted/missing files (`availability = "provider_metadata_only"`,
        //    absent on disk so `local_stamp(path, false)` returns `None` after Stage 2).
        //    Notice 150 + 60 = 210 > initial shortlist_cap (192 for limit=48), which previously
        //    truncated the 60 resident local images down to 42 (< 48)!
        for i in 0..150 {
            let id = next_id;
            next_id += 1;
            let path = images.join(format!("onedrive-evicted-{i:03}.jpg"));
            let c = 0.990_f32 - (i as f32) * 0.0003;
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = c;
            v[1] = (1.0 - c * c).sqrt();
            let packed = pack(&v);
            let p_str = path.to_str().unwrap();
            let name = format!("onedrive-evicted-{i:03}.jpg");
            tx.execute(
                "INSERT INTO item VALUES(?1,?2,?3,'file','provider_metadata_only',?3,'jpg','',?4,0)",
                params![id, p_str, name, images.to_str().unwrap()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO image_embedding(id,model,stamp,vector) VALUES(?1,?2,'1:1',?3)",
                params![id, MODEL_ID, &packed],
            )
            .unwrap();
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: p_str.into(),
                    name: name.into(),
                    availability: "provider_metadata_only".into(),
                    stamp: "1:1".into(),
                },
                &packed,
            ));
        }

        // 3. 60 real resident local images on disk.
        for i in 0..60 {
            let id = next_id;
            next_id += 1;
            let name = format!("resident-cycling-{i:03}.jpg");
            let path = images.join(&name);
            fs::write(&path, b"resident-jpeg-bytes").unwrap();
            let stamp = local_stamp(&path, false).unwrap();
            let c = 0.940_f32 - (i as f32) * 0.0005;
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[0] = c;
            v[1] = (1.0 - c * c).sqrt();
            let packed = pack(&v);
            let p_str = path.to_str().unwrap();
            resident_expected.push(name.clone());
            tx.execute(
                "INSERT INTO item VALUES(?1,?2,?3,'file','local',?3,'jpg','',?4,0)",
                params![id, p_str, name, images.to_str().unwrap()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO image_embedding(id,model,stamp,vector) VALUES(?1,?2,?3,?4)",
                params![id, MODEL_ID, &stamp, &packed],
            )
            .unwrap();
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: p_str.into(),
                    name: name.into(),
                    availability: "local".into(),
                    stamp: stamp.into(),
                },
                &packed,
            ));
        }

        // 4. 3,900 orthogonal background images so matrix.len() == 4,190 >= IVF_MIN_ROWS (4,096).
        for i in 0..3900 {
            let id = next_id;
            next_id += 1;
            let name = format!("bg-{i:04}.jpg");
            let path = images.join(&name);
            let mut v = vec![0.0_f32; DIMENSIONS];
            v[2 + (i % 16)] = 1.0;
            let packed = pack(&v);
            let p_str = path.to_str().unwrap();
            assert!(matrix.push_with_id(
                id,
                ImageRow {
                    id,
                    path: p_str.into(),
                    name: name.into(),
                    availability: "local".into(),
                    stamp: "0:0".into(),
                },
                &packed,
            ));
        }
        tx.commit().unwrap();
        drop((writer, _lease));

        matrix.ensure_ivf();
        assert!(
            matrix.has_ivf(),
            "expected CoarseIvf to activate at >= 4096 rows"
        );

        let reader = open_read(&db).unwrap();
        let hits_48 = read_snapshot(&reader, |snapshot| {
            Ok(rank_images(snapshot, &matrix, &query, 48))
        })
        .unwrap();
        assert_eq!(
            hits_48.len(),
            48,
            "limit=48 must return all 48 resident local images instead of starving behind 230 placeholders/evicted rows"
        );
        assert_eq!(
            hits_48.iter().map(|h| h.name.clone()).collect::<Vec<_>>(),
            resident_expected[..48]
        );

        let hits_96 = read_snapshot(&reader, |snapshot| {
            Ok(rank_images(snapshot, &matrix, &query, 96))
        })
        .unwrap();
        assert_eq!(
            hits_96.len(),
            60,
            "limit=96 must widen to 1024 and recover all 60 resident local images"
        );
        assert_eq!(
            hits_96.iter().map(|h| h.name.clone()).collect::<Vec<_>>(),
            resident_expected[..]
        );

        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }
}
