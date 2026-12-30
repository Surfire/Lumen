use crate::index::{
    Coverage, DocumentKind, ImageOcrExtractor, can_open_document, check_document_access,
    document_version, document_version_matches, extract_document, remove_document,
    resident_content_availability, restrict_scope, save_document_with_normalized,
};
use crate::{
    ContentCategory, ContentFilter, MAX_DOCUMENT, PdfHelperPolicy, Scope, absolute, open_read,
    open_write, platform,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS content_job(item_id INTEGER PRIMARY KEY, stamp TEXT);
    CREATE INDEX IF NOT EXISTS content_job_pending ON content_job(item_id) WHERE stamp IS NULL;
    CREATE TRIGGER IF NOT EXISTS content_job_delete AFTER DELETE ON item
    BEGIN DELETE FROM content_job WHERE item_id=old.id; END;
    CREATE TABLE IF NOT EXISTS pdf_page(document_id INTEGER NOT NULL, page INTEGER NOT NULL,
        start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, PRIMARY KEY(document_id,page));
    CREATE TRIGGER IF NOT EXISTS pdf_pages_delete AFTER DELETE ON document
    BEGIN DELETE FROM pdf_page WHERE document_id=old.id; END;
";

fn saved_scope(conn: &Connection) -> Result<(String, Scope)> {
    let raw: String =
        conn.query_row("SELECT value FROM info WHERE key='scope'", [], |r| r.get(0))?;
    let scope = serde_json::from_str(&raw)?;
    Ok((raw, scope))
}

pub fn apply_content_scope(
    database: &Path,
    roots: Vec<PathBuf>,
    bundled_pdf: bool,
) -> Result<serde_json::Value> {
    apply_content_scope_with_image_ocr(database, roots, bundled_pdf, false)
}

pub fn apply_content_scope_with_image_ocr(
    database: &Path,
    roots: Vec<PathBuf>,
    bundled_pdf: bool,
    image_ocr: bool,
) -> Result<serde_json::Value> {
    apply_content_scope_with_filter(database, roots, bundled_pdf, image_ocr, None)
}

/// Apply content roots and, when given, a new content filter. Without a filter
/// the saved one is kept.
pub fn apply_content_scope_with_filter(
    database: &Path,
    roots: Vec<PathBuf>,
    bundled_pdf: bool,
    image_ocr: bool,
    filter: Option<ContentFilter>,
) -> Result<serde_json::Value> {
    update_scope(database, |scope| {
        scope.documents = !roots.is_empty();
        scope.content_roots = Some(roots);
        scope.image_ocr = image_ocr;
        scope.pdf_helper = if scope.documents && !bundled_pdf {
            scope.pdf_helper.take()
        } else {
            None
        };
        scope.pdf_helper_policy = if !scope.documents {
            None
        } else if bundled_pdf {
            Some(PdfHelperPolicy::Bundled)
        } else {
            scope.pdf_helper_policy
        };
        if let Some(filter) = filter {
            scope.content_filter = filter;
        }
        Ok(())
    })
}

/// The one write path for content settings (`content-scope` and the
/// `image-scope` compatibility adapter): edit the saved scope, then reconcile.
pub(crate) fn update_scope(
    database: &Path,
    change: impl FnOnce(&mut Scope) -> Result<()>,
) -> Result<serde_json::Value> {
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    let database = absolute(database)?;
    drop(open_read(&database)?);
    let (mut conn, _lease) = open_write(&database, true)?;
    conn.execute_batch(crate::image_search::SCHEMA)?;
    let (_, mut scope) = saved_scope(&conn)?;
    let prior_scope = scope.clone();
    change(&mut scope)?;
    let coverage = Coverage::new(database, &scope)?;
    let added: Vec<PathBuf> = coverage
        .scope
        .content_roots
        .iter()
        .flatten()
        .filter(|root| {
            (!prior_scope.allows(root) || prior_scope.is_traversal_ancestor(root))
                && coverage.contains(root)
        })
        .cloned()
        .collect();
    restrict_scope(&mut conn, &coverage)?;
    if !added.is_empty() {
        crate::index::scan_added_roots(&mut conn, &coverage, &added)?;
    }
    let mut report = crate::status(&conn)?;
    report["scope"] = serde_json::json!({
        "roots": coverage.scope.roots, "allow": coverage.scope.allow, "deny": coverage.scope.deny,
        "documents": coverage.scope.documents, "content_roots": coverage.scope.content_roots,
        "image_ocr": coverage.scope.image_ocr, "content_filter": coverage.scope.content_filter,
    });
    Ok(report)
}

pub(super) fn restrict_and_seed(conn: &Connection, coverage: &Coverage) -> Result<()> {
    fn retired(conn: &Connection, coverage: &Coverage, sql: &str) -> Result<Vec<i64>> {
        let mut statement = conn.prepare(sql)?;
        let mut rows = statement.query([])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(1)?;
            let path = Path::new(&path);
            let availability: String = row.get(2)?;
            // Keep access gaps for watch to revalidate. They are not runnable jobs.
            if !coverage.permits_content(path)
                || eligible_kind(coverage, path).is_none()
                || (availability != "unverified"
                    && !resident_content_availability(
                        &availability,
                        coverage.scope.content_roots.is_some(),
                    ))
            {
                ids.push(row.get(0)?);
            }
        }
        Ok(ids)
    }
    for id in retired(
        conn,
        coverage,
        "SELECT i.id,i.path,i.availability FROM document d JOIN item i USING(id)",
    )? {
        remove_document(conn, id)?;
    }
    for id in retired(
        conn,
        coverage,
        "SELECT i.id,i.path,i.availability FROM content_job j JOIN item i ON i.id=j.item_id",
    )? {
        conn.prepare_cached("DELETE FROM content_job WHERE item_id=?")?
            .execute([id])?;
    }
    if let Some(roots) = &coverage.scope.content_roots {
        let mut select = conn.prepare("SELECT id,path FROM item WHERE path>=?1 AND path<?2 AND kind='file' AND availability IN ('local','provider_metadata_only')")?;
        let mut add = conn.prepare("INSERT OR IGNORE INTO content_job(item_id) VALUES(?)")?;
        for root in roots {
            let Some(root) = root.to_str() else {
                continue;
            };
            for (lo, hi) in crate::child_prefix_bounds(root) {
                let mut rows = select.query(params![lo, hi])?;
                while let Some(row) = rows.next()? {
                    let path: String = row.get(1)?;
                    if coverage.permits_content(Path::new(&path))
                        && eligible_kind(coverage, Path::new(&path)).is_some()
                    {
                        add.execute([row.get::<_, i64>(0)?])?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn eligible_kind(coverage: &Coverage, path: &Path) -> Option<DocumentKind> {
    let scope = &coverage.scope;
    let filter = &scope.content_filter;
    if filter.excludes(path, scope.content_roots.as_deref().unwrap_or(&scope.roots)) {
        return None;
    }
    DocumentKind::for_path(path).filter(|kind| match kind {
        // OCR keeps its own opt-in; `enable_images` governs image vectors.
        DocumentKind::Image => scope.image_ocr,
        DocumentKind::Pdf => coverage.pdf.is_some() && filter.category(path).is_some(),
        _ => filter.category(path).is_some(),
    })
}

pub(super) struct Observation {
    version: Option<String>,
    verified: bool,
}

/// Prepare the version and, if there is already a body to publish, verify
/// read access. Neither operation belongs inside the writer's transaction.
pub(super) fn prepare(
    conn: &Connection,
    coverage: &Coverage,
    path: &Path,
    metadata: Option<&fs::Metadata>,
    kind: DocumentKind,
) -> Result<Option<Observation>> {
    let version = metadata.map(|meta| document_version(coverage, kind, meta));
    let mut verified = false;
    if let Some(meta) = metadata {
        let has_body: bool = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM item JOIN document USING(id) WHERE path=?)",
            )?
            .query_row([path.to_str().expect("checked UTF-8 path")], |r| r.get(0))?;
        if has_body {
            if !can_open_document(path, meta) {
                return Ok(None);
            }
            verified = true;
        }
    }
    Ok(Some(Observation { version, verified }))
}

pub(super) fn observe(conn: &Connection, id: i64, observation: &Observation) -> Result<bool> {
    let version = observation.version.as_deref();
    // An orphaned body (e.g. a cleared stamp in an older catalog) is stale,
    // as is any body added since preparation that we did not verify.
    let verified_version = version.filter(|_| observation.verified);
    let existing_doc: Option<Option<String>> = conn
        .prepare_cached(
            "SELECT s.stamp FROM document d LEFT JOIN document_state s USING(id) WHERE d.id=?1",
        )?
        .query_row([id], |r| r.get(0))
        .optional()?;
    let stale = match existing_doc {
        Some(Some(stored)) => {
            !verified_version.is_some_and(|current| document_version_matches(&stored, current))
        }
        Some(None) => true,
        None => false,
    };
    if stale {
        remove_document(conn, id)?;
    }
    let existing_job: Option<Option<String>> = conn
        .prepare_cached("SELECT stamp FROM content_job WHERE item_id=?1")?
        .query_row([id], |r| r.get(0))
        .optional()?;
    let changed = match existing_job {
        None => {
            conn.prepare_cached("INSERT INTO content_job(item_id) VALUES(?1)")?
                .execute([id])?
                != 0
        }
        Some(Some(job_stamp))
            if stale
                || !version
                    .is_some_and(|current| document_version_matches(&job_stamp, current)) =>
        {
            conn.prepare_cached("UPDATE content_job SET stamp=NULL WHERE item_id=?1")?
                .execute([id])?
                != 0
        }
        Some(_) => false,
    };
    Ok(stale || changed)
}

pub(super) fn retire(conn: &Connection, id: i64) -> Result<bool> {
    let job = conn
        .prepare_cached("DELETE FROM content_job WHERE item_id=?")?
        .execute([id])?
        != 0;
    Ok(remove_document(conn, id)? || job)
}

#[derive(Default, Deserialize, Serialize)]
pub struct ContentBatch {
    pub processed: usize,
    pub indexed: usize,
    pub pending: i64,
    #[serde(default)]
    pub skipped: usize,
}

impl ContentBatch {
    pub fn stream(
        database: &Path,
        max: usize,
        stop: &AtomicBool,
        emit: impl FnMut(&Self) -> Result<()>,
    ) -> Result<()> {
        stream_content(database, max, stop, emit)
    }
}

#[derive(Default, Serialize)]
pub(super) struct ContentCoverage {
    pub pending: i64,
    pub checked: i64,
    pub total: i64,
}

pub(super) fn coverage(conn: &Connection) -> Result<ContentCoverage> {
    if !has_table(conn, "content_job")? {
        return Ok(ContentCoverage::default());
    }
    // Scope reconciliation and the watcher keep jobs inside explicit roots.
    // Force `content_job` as the outer loop so SQLite never full-scans `item`.
    Ok(conn.query_row(
        "SELECT count(*)-count(j.stamp),count(j.stamp),count(*)
        FROM content_job j CROSS JOIN item i ON i.id=j.item_id WHERE i.availability IN ('local','provider_metadata_only')",
        [],
        |r| {
            Ok(ContentCoverage {
                pending: r.get(0)?,
                checked: r.get(1)?,
                total: r.get(2)?,
            })
        },
    )?)
}

/// A position in the newest-first job order `(item.mtime DESC, item_id ASC)`.
type JobPosition = (i64, i64);
/// Before the newest job.
const JOBS_TOP: JobPosition = (i64::MAX, i64::MIN);
/// After the oldest job.
const JOBS_END: JobPosition = (i64::MIN, i64::MAX);
/// Dynamic worker count for in-process extraction of resident text and Office files.
fn parallel_workers_for(cpus: usize, on_battery: bool, low_power: bool) -> usize {
    if low_power {
        return 1;
    }
    if on_battery {
        return cpus.clamp(1, 2);
    }
    cpus.clamp(4, 16)
}

fn parallel_workers() -> usize {
    let cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);
    parallel_workers_for(
        cpus,
        crate::platform::on_battery_power(),
        crate::platform::low_power_mode(),
    )
}

fn parse_position(raw: &str) -> Option<JobPosition> {
    let (mtime, id) = raw.split_once(':')?;
    Some((mtime.parse().ok()?, id.parse().ok()?))
}

fn save_cursor(conn: &Connection, (mtime, id): JobPosition) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO info(key,value) VALUES('content_cursor',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )?
    .execute([format!("{mtime}:{id}")])?;
    Ok(())
}

/// Text, subtitle, RTF, OOXML, and legacy OLE2 Office files are read in-process;
/// PDF and OCR run helpers with their own deadlines and stay sequential.
fn parallel_kind(coverage: &Coverage, path: &Path) -> bool {
    matches!(
        eligible_kind(coverage, path),
        Some(
            DocumentKind::Text
                | DocumentKind::Docx
                | DocumentKind::Xlsx
                | DocumentKind::Pptx
                | DocumentKind::LegacyDoc
                | DocumentKind::LegacyXls
                | DocumentKind::LegacyPpt
                | DocumentKind::Rtf
                | DocumentKind::Subtitle
        )
    ) && coverage.permits_content(path)
}

const MAX_CONTENT_BATCH: usize = 128;
const BATCH_TIME_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(all(test, unix))]
thread_local! {
    static TEST_BATCH_TIME_BUDGET: std::cell::Cell<std::time::Duration> =
        const { std::cell::Cell::new(BATCH_TIME_BUDGET) };
}

#[cfg(all(test, unix))]
fn with_test_batch_time_budget<R>(timeout: std::time::Duration, f: impl FnOnce() -> R) -> R {
    struct Reset(std::time::Duration);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_BATCH_TIME_BUDGET.with(|cell| cell.set(self.0));
        }
    }
    let previous = TEST_BATCH_TIME_BUDGET.with(|cell| cell.replace(timeout));
    let _reset = Reset(previous);
    f()
}

fn batch_time_budget() -> std::time::Duration {
    #[cfg(all(test, unix))]
    {
        TEST_BATCH_TIME_BUDGET.with(|cell| cell.get())
    }
    #[cfg(not(all(test, unix)))]
    {
        BATCH_TIME_BUDGET
    }
}

struct BatchOutcome {
    batch: ContentBatch,
    timed_out: bool,
    scope_changed: bool,
    stopped: bool,
}

fn with_content_session<T>(
    database: &Path,
    max: usize,
    run: impl FnOnce(
        &mut Connection,
        &Coverage,
        Option<&ImageOcrExtractor>,
        &mut ContentWorkerPool,
        &str,
        usize,
    ) -> Result<T>,
) -> Result<T> {
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    let database = absolute(database)?;
    let reader = open_read(&database)?;
    let (_, saved) = saved_scope(&reader)?;
    ensure!(
        saved.content_roots.is_some(),
        "select document folders before indexing content"
    );
    drop(reader);
    let (mut conn, _lease) = open_write(&database, false)?;
    let (scope_identity, scope) = saved_scope(&conn)?;
    let configured = Coverage::new(database, &scope)?;
    let ocr = scope
        .image_ocr
        .then(ImageOcrExtractor::bundled)
        .transpose()?;
    let mut pool = ContentWorkerPool::for_session(&configured, ocr.is_some());
    let limit = max.clamp(1, MAX_CONTENT_BATCH);
    run(
        &mut conn,
        &configured,
        ocr.as_ref(),
        &mut pool,
        &scope_identity,
        limit,
    )
}

pub fn index_content(database: &Path, max: usize) -> Result<ContentBatch> {
    with_content_session(
        database,
        max,
        |conn, configured, ocr, pool, scope_identity, limit| {
            Ok(run_content_batch(conn, configured, ocr, pool, scope_identity, limit, None)?.batch)
        },
    )
}

/// Extract content batches continuously over one database lease and emit one
/// `ContentBatch` per processed batch until pending work drains, stalls, or stops.
pub fn stream_content(
    database: &Path,
    max: usize,
    stop: &AtomicBool,
    mut emit: impl FnMut(&ContentBatch) -> Result<()>,
) -> Result<()> {
    with_content_session(
        database,
        max,
        |conn, configured, ocr, pool, scope_identity, limit| {
            if coverage(conn)?.pending == 0 {
                while !stop.load(Ordering::Acquire)
                    && saved_scope(conn)?.0 == scope_identity
                    && !crate::cjk_bigram_ready(conn)?
                {
                    let started = std::time::Instant::now();
                    if crate::index::backfill_cjk_bigrams_batch(conn, 64)? {
                        break;
                    }
                    crate::platform::pace_stream_batch(started.elapsed(), stop);
                }
                emit(&ContentBatch::default())?;
                return Ok(());
            }
            let mut skipped_without_progress = 0usize;
            loop {
                if stop.load(Ordering::Acquire) || saved_scope(conn)?.0 != scope_identity {
                    break;
                }
                let started = std::time::Instant::now();
                let outcome = run_content_batch(
                    conn,
                    configured,
                    ocr,
                    pool,
                    scope_identity,
                    limit,
                    Some(stop),
                )?;
                if (outcome.stopped || outcome.scope_changed)
                    && outcome.batch.processed == 0
                    && outcome.batch.skipped == 0
                {
                    break;
                }
                let done = if outcome.batch.pending == 0 || outcome.stopped || outcome.scope_changed
                {
                    true
                } else if outcome.batch.processed > 0 {
                    skipped_without_progress = 0;
                    false
                } else if outcome.batch.skipped == 0 || !outcome.timed_out {
                    true
                } else {
                    skipped_without_progress =
                        skipped_without_progress.saturating_add(outcome.batch.skipped);
                    skipped_without_progress >= outcome.batch.pending.max(0) as usize
                };
                emit(&outcome.batch)?;
                if done {
                    break;
                }
                crate::platform::pace_stream_batch(started.elapsed(), stop);
            }
            Ok(())
        },
    )
}

fn run_content_batch(
    conn: &mut Connection,
    configured: &Coverage,
    ocr: Option<&ImageOcrExtractor>,
    pool: &mut ContentWorkerPool,
    scope_identity: &str,
    limit: usize,
    stop: Option<&AtomicBool>,
) -> Result<BatchOutcome> {
    let mut batch = ContentBatch::default();
    let started = std::time::Instant::now();
    let cursor = conn
        .query_row(
            "SELECT value FROM info WHERE key='content_cursor'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        .and_then(parse_position)
        .unwrap_or(JOBS_TOP);
    // Jobs queued while this batch runs wait for the next invocation.
    let upper: i64 = conn.query_row(
        "SELECT coalesce(max(item_id),0) FROM content_job",
        [],
        |r| r.get(0),
    )?;
    let mut attempted = false;
    let mut timed_out = false;
    let mut scope_changed = false;
    let mut stopped = false;
    // Newest documents first. Wrap once, and never try the same pending job
    // twice in this invocation. Only completed jobs count toward --max; skip
    // fast failures until the time budget expires, then resume after the last
    // attempt on the next run so a failing job cannot starve the others.
    'batch: for (mut after, end) in [(cursor, JOBS_END), (JOBS_TOP, cursor)] {
        loop {
            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                stopped = true;
                break 'batch;
            }
            if batch.processed >= limit {
                break 'batch;
            }
            if attempted && started.elapsed() >= batch_time_budget() {
                timed_out = true;
                break 'batch;
            }
            if saved_scope(conn)?.0 != scope_identity {
                scope_changed = true;
                break 'batch;
            }
            let jobs: Vec<Job> = conn
                .prepare_cached(
                    "SELECT i.id,i.path,i.mtime,ds.stamp
                     FROM content_job j
                     JOIN item i ON i.id=j.item_id
                     LEFT JOIN document_state ds ON ds.id=i.id
                     WHERE j.stamp IS NULL AND i.availability IN ('local','provider_metadata_only')
                       AND (i.mtime<?1 OR (i.mtime=?1 AND j.item_id>?2))
                       AND (i.mtime>?3 OR (i.mtime=?3 AND j.item_id<=?4)) AND j.item_id<=?6
                     ORDER BY i.mtime DESC, j.item_id LIMIT ?5",
                )?
                .query_map(
                    params![
                        after.0,
                        after.1,
                        end.0,
                        end.1,
                        (limit - batch.processed) as i64,
                        upper
                    ],
                    |r| {
                        Ok(Job {
                            id: r.get(0)?,
                            path: r.get(1)?,
                            mtime: r.get(2)?,
                            cached_stamp: r.get(3)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<_>>()?;
            let Some(last) = jobs.last() else {
                break;
            };
            let (last_id, last_mtime) = (last.id, last.mtime);
            attempted = true;
            // Keep strict newest-first order: consecutive small text/DOCX jobs
            // are extracted together, PDF and OCR jobs one at a time between them.
            let mut group = Vec::new();
            for job in jobs {
                if parallel_kind(configured, Path::new(&job.path)) {
                    group.push(job);
                    continue;
                }
                let budget = Budget {
                    scope: scope_identity,
                    limit,
                    started,
                    stop,
                };
                if !flush_group(conn, configured, &budget, &mut group, &mut batch)? {
                    stopped = stop.is_some_and(|flag| flag.load(Ordering::Acquire));
                    scope_changed = saved_scope(conn)?.0 != scope_identity;
                    timed_out = !stopped
                        && !scope_changed
                        && batch.processed < limit
                        && started.elapsed() >= batch_time_budget();
                    break 'batch;
                }
                match budget.state(conn, &batch)? {
                    BudgetState::Ready => {}
                    BudgetState::Exhausted | BudgetState::Stopped => {
                        let was_stopped = stop.is_some_and(|flag| flag.load(Ordering::Acquire));
                        // Resume at this unattempted job.
                        save_resume_cursor(
                            conn,
                            scope_identity,
                            (job.mtime, job.id.saturating_sub(1)),
                        )?;
                        stopped = was_stopped;
                        timed_out = !was_stopped && batch.processed < limit;
                        break 'batch;
                    }
                    BudgetState::ScopeChanged => {
                        scope_changed = true;
                        break 'batch;
                    }
                }
                // Both metadata passes and extraction must finish before acquiring the
                // SQLite write lock. Recheck the database scope and job under that lock.
                let update = resolve_prepared_update(prepare_update(
                    configured,
                    ocr,
                    Some(pool),
                    Path::new(&job.path),
                    job.cached_stamp.as_deref(),
                ))?;
                if !commit_updates(
                    conn,
                    scope_identity,
                    (job.mtime, job.id),
                    [(job.id, job.path.as_str(), update)],
                    &mut batch,
                )? {
                    scope_changed = true;
                    break 'batch;
                }
            }
            let budget = Budget {
                scope: scope_identity,
                limit,
                started,
                stop,
            };
            if !flush_group(conn, configured, &budget, &mut group, &mut batch)? {
                stopped = stop.is_some_and(|flag| flag.load(Ordering::Acquire));
                scope_changed = saved_scope(conn)?.0 != scope_identity;
                timed_out = !stopped
                    && !scope_changed
                    && batch.processed < limit
                    && started.elapsed() >= batch_time_budget();
                break 'batch;
            }
            after = (last_mtime, last_id);
        }
    }
    if !stopped && !scope_changed && !crate::cjk_bigram_ready(conn).unwrap_or(true) {
        let _ = crate::index::backfill_cjk_bigrams_batch(conn, 64);
    }
    batch.pending = coverage(conn)?.pending;
    Ok(BatchOutcome {
        batch,
        timed_out,
        scope_changed,
        stopped,
    })
}

struct Job {
    id: i64,
    path: String,
    mtime: i64,
    cached_stamp: Option<String>,
}

enum BudgetState {
    Ready,
    Exhausted,
    Stopped,
    ScopeChanged,
}

struct Budget<'a> {
    scope: &'a str,
    limit: usize,
    started: std::time::Instant,
    stop: Option<&'a AtomicBool>,
}

impl Budget<'_> {
    fn state(&self, conn: &Connection, batch: &ContentBatch) -> Result<BudgetState> {
        if saved_scope(conn)?.0 != self.scope {
            return Ok(BudgetState::ScopeChanged);
        }
        if self.stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(BudgetState::Stopped);
        }
        if batch.processed >= self.limit || self.started.elapsed() >= batch_time_budget() {
            return Ok(BudgetState::Exhausted);
        }
        Ok(BudgetState::Ready)
    }
}

fn resolve_prepared_update(result: Result<Option<Update>>) -> Result<Option<Update>> {
    match result {
        Ok(update) => Ok(update),
        Err(error) if has_io_error(&error, ErrorKind::PermissionDenied) => Ok(Some(Update::Denied)),
        Err(error) => Err(error),
    }
}

fn commit_updates<'a>(
    conn: &mut Connection,
    scope: &str,
    cursor: JobPosition,
    updates: impl IntoIterator<Item = (i64, &'a str, Option<Update>)>,
    batch: &mut ContentBatch,
) -> Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if saved_scope(&tx)?.0 != scope {
        return Ok(false);
    }
    for (id, path, update) in updates {
        if let Some(update) = update {
            apply_update(&tx, id, path, update, batch)?;
        } else {
            batch.skipped += 1;
        }
    }
    save_cursor(&tx, cursor)?;
    tx.commit()?;
    Ok(true)
}

fn save_resume_cursor(conn: &mut Connection, scope: &str, pos: JobPosition) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if saved_scope(&tx)?.0 == scope {
        save_cursor(&tx, pos)?;
        tx.commit()?;
    }
    Ok(())
}

/// Extract a run of small documents in parallel and publish them in one
/// writer transaction. Returns false when the batch must stop.
fn flush_group(
    conn: &mut Connection,
    coverage: &Coverage,
    budget: &Budget<'_>,
    group: &mut Vec<Job>,
    batch: &mut ContentBatch,
) -> Result<bool> {
    let Some(first) = group.first() else {
        return Ok(true);
    };
    let (first_id, first_mtime) = (first.id, first.mtime);
    match budget.state(conn, batch)? {
        BudgetState::Ready => {}
        BudgetState::Exhausted | BudgetState::Stopped => {
            // Resume at the first unattempted job of the group.
            save_resume_cursor(
                conn,
                budget.scope,
                (first_mtime, first_id.saturating_sub(1)),
            )?;
            return Ok(false);
        }
        BudgetState::ScopeChanged => return Ok(false),
    }
    let last = group.last().expect("non-empty group");
    let (last_id, last_mtime) = (last.id, last.mtime);
    let prepared = extract_parallel(coverage, group);
    let mut updates = Vec::with_capacity(group.len());
    for (job, result) in group.iter().zip(prepared) {
        updates.push((job.id, job.path.as_str(), resolve_prepared_update(result)?));
    }
    // One writer transaction for the whole group, rechecking scope and each
    // job under the lock.
    if !commit_updates(conn, budget.scope, (last_mtime, last_id), updates, batch)? {
        return Ok(false);
    }
    group.clear();
    Ok(true)
}

/// Extract small resident documents concurrently. Every worker thread disables
/// dataless-file materialization for itself before touching any path.
fn extract_parallel(coverage: &Coverage, jobs: &[Job]) -> Vec<Result<Option<Update>>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<Result<Option<Update>>>>> =
        jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let workers = jobs.len().min(parallel_workers());
    std::thread::scope(|threads| {
        for _ in 0..workers {
            threads.spawn(|| {
                crate::platform::set_background_thread_priority();
                #[cfg(target_os = "macos")]
                let guard = platform::NoMaterialization::enter();
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    #[cfg(target_os = "macos")]
                    if let Err(error) = &guard {
                        *slots[index].lock().expect("slot") = Some(Err(anyhow::anyhow!(
                            "disable APFS materialization: {error}"
                        )));
                        continue;
                    }
                    let result = prepare_update(
                        coverage,
                        None,
                        None,
                        Path::new(&job.path),
                        job.cached_stamp.as_deref(),
                    );
                    *slots[index].lock().expect("slot") = Some(result);
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().expect("slot").unwrap_or_else(|| Ok(None)))
        .collect()
}

/// Publish one prepared job inside the caller's writer transaction.
fn apply_update(
    tx: &Connection,
    id: i64,
    path: &str,
    update: Update,
    batch: &mut ContentBatch,
) -> Result<()> {
    let pending: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM content_job j JOIN item i ON i.id=j.item_id
            WHERE i.id=?1 AND i.path=?2 AND i.availability IN ('local','provider_metadata_only') AND j.stamp IS NULL)",
        )?
        .query_row(params![id, path], |r| r.get(0))?;
    if !pending {
        return Ok(());
    }
    match update {
        Update::Denied => {
            // A job seeded from the legacy index may still have a body.
            // Clear it now, but keep the job pending for a later retry.
            remove_document(tx, id)?;
            batch.skipped += 1;
            return Ok(());
        }
        Update::Retire => {
            retire(tx, id)?;
        }
        Update::Complete {
            version,
            unchanged,
            extracted,
        } => {
            if let (Some(version), Some((extracted, normalized))) = (&version, extracted) {
                save_document_with_normalized(tx, id, version, &extracted, &normalized)?;
                batch.indexed += 1;
            } else if !unchanged {
                remove_document(tx, id)?;
            }
            tx.prepare_cached("UPDATE content_job SET stamp=?2 WHERE item_id=?1")?
                .execute(params![id, version.as_deref().unwrap_or("unavailable")])?;
        }
    }
    batch.processed += 1;
    Ok(())
}

enum Update {
    Denied,
    Retire,
    Complete {
        version: Option<String>,
        unchanged: bool,
        extracted: Option<(Extracted, String)>,
    },
}

fn prepare_update(
    coverage: &Coverage,
    ocr: Option<&ImageOcrExtractor>,
    pool: Option<&mut ContentWorkerPool>,
    path: &Path,
    cached: Option<&str>,
) -> Result<Option<Update>> {
    let Some(kind) = eligible_kind(coverage, path).filter(|_| coverage.permits_content(path))
    else {
        return Ok(Some(Update::Retire));
    };
    let metadata = || match resident_metadata(path, coverage.scope.content_roots.is_some()) {
        Err(error) if error.kind() != ErrorKind::PermissionDenied => Ok(None),
        result => result,
    };
    let stamp = |meta: &fs::Metadata| document_version(coverage, kind, meta);
    let before = metadata()?;
    let version = before.as_ref().map(stamp);
    let same_version = version
        .as_deref()
        .zip(cached)
        .is_some_and(|(live, stored)| document_version_matches(stored, live));
    let unchanged = if let Some(meta) = before.as_ref().filter(|_| same_version) {
        match check_document_access(path, meta) {
            Ok(unchanged) => unchanged,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return Err(error.into()),
            Err(_) => false,
        }
    } else {
        false
    };
    let extracted = if let Some(meta) = before.as_ref().filter(|_| !unchanged) {
        let extracted = match (kind, pool) {
            (DocumentKind::Pdf, Some(pool)) if pool.has_pdf() => {
                match pool.extract_pdf_local(path, meta)? {
                    PoolOutcome::Extracted(res) => res,
                    PoolOutcome::FallbackSingleShot => extract_document(coverage, path, kind, meta),
                }
            }
            (DocumentKind::Image, Some(pool)) if pool.has_ocr() => {
                match pool.extract_ocr_local(path, meta)? {
                    PoolOutcome::Extracted(res) => res,
                    PoolOutcome::FallbackSingleShot => {
                        ocr.context("image OCR is not enabled")?.extract(path, meta)
                    }
                }
            }
            (DocumentKind::Image, _) => {
                ocr.context("image OCR is not enabled")?.extract(path, meta)
            }
            _ => extract_document(coverage, path, kind, meta),
        };
        match extracted {
            Ok(extracted) => Some(extracted)
                .filter(|item| !item.body.trim().is_empty())
                .map(|item| {
                    let normalized = crate::norm(&item.body);
                    (item, normalized)
                }),
            Err(error) if has_io_error(&error, ErrorKind::PermissionDenied) => return Err(error),
            Err(error) if has_io_error(&error, ErrorKind::TimedOut) => return Ok(None),
            Err(_) => None,
        }
    } else {
        None
    };
    if version != metadata()?.as_ref().map(stamp) {
        return Ok(None);
    }
    Ok(Some(Update::Complete {
        version,
        unchanged,
        extracted,
    }))
}

const BATCH_HANDSHAKE: &[u8; 8] = b"LUMNBT01";
const PDF_MAX_INPUT_BYTES: u64 = 24 * 1024 * 1024;
const PDF_BATCH_MAX_RESPONSE_BYTES: usize = (3 * MAX_DOCUMENT) as usize;
const OCR_BATCH_MAX_RESPONSE_BYTES: usize = MAX_DOCUMENT as usize;
const BATCH_STARTUP_TIMEOUT: Duration = Duration::from_secs(3);

/// Reply from a persistent length-prefixed `--batch` extractor worker.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BatchWorkerReply {
    /// Successful extraction (`status == 0`) with payload bytes.
    Ok(Vec<u8>),
    /// Worker rejected the file (`status != 0`) while remaining healthy.
    Rejected(u8),
    /// Binary does not speak the `--batch` handshake; caller should fall back to single-shot.
    UnsupportedBatch,
}

enum PoolOutcome {
    Extracted(Result<Extracted>),
    FallbackSingleShot,
}

#[cfg(windows)]
struct WinJobObject(isize);

#[cfg(windows)]
impl WinJobObject {
    fn assign_child(child: &Child) -> Result<Self> {
        use std::{ffi::c_void, os::windows::io::AsRawHandle};

        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectBasicLimitInformation {
            per_process_user_time_limit: i64,
            per_job_user_time_limit: i64,
            limit_flags: u32,
            minimum_working_set_size: usize,
            maximum_working_set_size: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
        }

        #[repr(C)]
        #[derive(Default)]
        struct IoCounters {
            read_operation_count: u64,
            write_operation_count: u64,
            other_operation_count: u64,
            read_transfer_count: u64,
            write_transfer_count: u64,
            other_transfer_count: u64,
        }

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectExtendedLimitInformation {
            basic_limit_information: JobObjectBasicLimitInformation,
            io_info: IoCounters,
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory_used: usize,
            peak_job_memory_used: usize,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateJobObjectW(
                lp_job_attributes: *const c_void,
                lp_name: *const u16,
            ) -> *mut c_void;
            fn SetInformationJobObject(
                h_job: *mut c_void,
                job_object_information_class: i32,
                lp_job_object_information: *const c_void,
                cb_job_object_information_length: u32,
            ) -> i32;
            fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        }

        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        ensure!(!handle.is_null(), "CreateJobObjectW failed");
        let job = Self(handle as isize);
        let mut info = JobObjectExtendedLimitInformation::default();
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set_ok = unsafe {
            SetInformationJobObject(
                handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&raw const info).cast(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        ensure!(set_ok != 0, "SetInformationJobObject failed");
        let assign_ok = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle().cast()) };
        ensure!(assign_ok != 0, "AssignProcessToJobObject failed");
        Ok(job)
    }
}

#[cfg(windows)]
impl Drop for WinJobObject {
    fn drop(&mut self) {
        use std::ffi::c_void;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CloseHandle(h_object: *mut c_void) -> i32;
        }
        if self.0 != 0 {
            unsafe { CloseHandle(std::ptr::without_provenance_mut(self.0 as usize)) };
            self.0 = 0;
        }
    }
}

/// Persistent length-prefixed stdio worker for multi-file PDF/OCR extraction batches.
/// Enforces process-group / Windows Job Object cleanup on Drop, strict per-file deadlines,
/// binary stamp pinning, and 1-attempt automatic crash-restart without touching `src/index.rs`.
pub(crate) struct PersistentExtractorWorker {
    executable: PathBuf,
    args: Vec<String>,
    binary_stamp: Option<String>,
    max_response_bytes: usize,
    default_timeout: Duration,
    child: Option<Child>,
    #[cfg(not(unix))]
    transport: Option<ThreadedPipeTransport>,
    #[cfg(windows)]
    job: Option<WinJobObject>,
    batch_supported: bool,
    restarts: usize,
}

impl PersistentExtractorWorker {
    pub(crate) fn new(
        executable: PathBuf,
        args: Vec<String>,
        binary_stamp: Option<String>,
        max_response_bytes: usize,
        default_timeout: Duration,
    ) -> Self {
        Self {
            executable,
            args,
            binary_stamp,
            max_response_bytes,
            default_timeout,
            child: None,
            #[cfg(not(unix))]
            transport: None,
            #[cfg(windows)]
            job: None,
            batch_supported: true,
            restarts: 0,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn restart_count(&self) -> usize {
        self.restarts
    }

    #[allow(dead_code)]
    pub(crate) fn is_running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn verify_binary(&self) -> Result<()> {
        if let Some(expected) = &self.binary_stamp {
            let live = helper_binary_stamp(&self.executable)?;
            ensure!(
                *expected == live,
                "bundled extractor binary changed while running; restart from the current app"
            );
        }
        Ok(())
    }

    fn kill_and_reap(&mut self) {
        #[cfg(not(unix))]
        drop(self.transport.take());
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            drop(child.stdout.take());
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
            }
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        drop(self.job.take());
    }

    fn ensure_started(&mut self) -> Result<bool> {
        if !self.batch_supported {
            return Ok(false);
        }
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return Ok(true),
                _ => {
                    self.kill_and_reap();
                    self.restarts += 1;
                }
            }
        }
        let mut command = Command::new(&self.executable);
        command.args(&self.args);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        #[cfg(windows)]
        let job = WinJobObject::assign_child(&child).ok();

        let deadline = Instant::now() + BATCH_STARTUP_TIMEOUT;
        #[cfg(unix)]
        let handshake_ok = {
            let mut banner = [0_u8; 8];
            let stdout = child.stdout.as_mut().context("batch worker stdout")?;
            read_exact_with_deadline(stdout, &mut banner, deadline)
                .map(|ok| ok && &banner == BATCH_HANDSHAKE)
                .unwrap_or(false)
        };
        #[cfg(not(unix))]
        let (transport, handshake_ok) = {
            let stdin = child.stdin.take().context("batch worker stdin")?;
            let stdout = child.stdout.take().context("batch worker stdout")?;
            let transport = ThreadedPipeTransport::spawn(stdin, stdout, self.max_response_bytes)?;
            let ok = transport.wait_banner(deadline).unwrap_or(false);
            (transport, ok)
        };
        if !handshake_ok {
            #[cfg(not(unix))]
            {
                self.transport = Some(transport);
            }
            #[cfg(windows)]
            {
                self.job = job;
            }
            self.child = Some(child);
            self.kill_and_reap();
            self.batch_supported = false;
            return Ok(false);
        }
        #[cfg(not(unix))]
        {
            self.transport = Some(transport);
        }
        #[cfg(windows)]
        {
            self.job = job;
        }
        self.child = Some(child);
        Ok(true)
    }

    pub(crate) fn extract_bytes(
        &mut self,
        payload: &[u8],
        timeout: Option<Duration>,
    ) -> Result<BatchWorkerReply> {
        #[cfg(target_os = "macos")]
        let _io = platform::NoMaterialization::enter()?;
        self.verify_binary()?;
        let timeout = timeout.unwrap_or(self.default_timeout);
        let len_u32 = u32::try_from(payload.len())
            .map_err(|_| anyhow::anyhow!("batch payload exceeded 4 GiB"))?;
        ensure!(len_u32 > 0, "empty batch payload");

        for attempt in 0..2 {
            if !self.ensure_started()? {
                return Ok(BatchWorkerReply::UnsupportedBatch);
            }
            let deadline = Instant::now() + timeout;
            #[cfg(unix)]
            let exchange = {
                let child = self.child.as_mut().expect("started child");
                let stdin = child.stdin.as_mut().context("batch worker stdin")?;
                let stdout = child.stdout.as_mut().context("batch worker stdout")?;
                exchange_batch_frame(stdin, stdout, payload, self.max_response_bytes, deadline)
            };
            #[cfg(not(unix))]
            let exchange = {
                let transport = self.transport.as_ref().context("batch worker transport")?;
                transport.exchange_frame(payload, deadline)
            };
            match exchange {
                Ok((0, data)) => return Ok(BatchWorkerReply::Ok(data)),
                Ok((status, _)) => return Ok(BatchWorkerReply::Rejected(status)),
                Err(err) if has_io_error(&err, ErrorKind::TimedOut) => {
                    self.kill_and_reap();
                    return Err(err);
                }
                Err(err) => {
                    self.kill_and_reap();
                    if attempt == 0 {
                        self.restarts += 1;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        unreachable!("loop returns on attempt 1")
    }
}

impl Drop for PersistentExtractorWorker {
    fn drop(&mut self) {
        #[cfg(not(unix))]
        if let Some(mut transport) = self.transport.take() {
            transport.send_shutdown();
        }
        if let Some(mut child) = self.child.take() {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(&0_u32.to_be_bytes());
                let _ = stdin.flush();
            }
            let deadline = Instant::now() + Duration::from_millis(50);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => {
                        #[cfg(windows)]
                        drop(self.job.take());
                        return;
                    }
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    _ => break,
                }
            }
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
            }
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        drop(self.job.take());
    }
}

#[cfg(unix)]
fn set_nonblocking(fd: libc::c_int, nonblocking: bool) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let next = if nonblocking {
        flags | libc::O_NONBLOCK
    } else {
        flags & !libc::O_NONBLOCK
    };
    if unsafe { libc::fcntl(fd, libc::F_SETFL, next) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn poll_remaining_ms(deadline: Instant) -> io::Result<libc::c_int> {
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        return Err(io::Error::new(
            ErrorKind::TimedOut,
            "batch extractor timed out",
        ));
    }
    Ok(rem.as_millis().clamp(1, i32::MAX as u128) as libc::c_int)
}

#[cfg(unix)]
fn read_exact_with_deadline(
    stdout: &mut std::process::ChildStdout,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<bool> {
    use std::os::fd::AsRawFd;
    let fd = stdout.as_raw_fd();
    set_nonblocking(fd, true)?;
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = unsafe { libc::read(fd, buf[filled..].as_mut_ptr().cast(), buf.len() - filled) };
        if n > 0 {
            filled += n as usize;
            continue;
        }
        if n == 0 {
            return Ok(false);
        }
        let err = io::Error::last_os_error();
        if err.kind() == ErrorKind::Interrupted {
            continue;
        }
        if err.kind() != ErrorKind::WouldBlock {
            return Err(err.into());
        }
        let timeout_ms = poll_remaining_ms(deadline)?;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc == 0 {
            return Err(io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into());
        }
        if rc < 0 {
            let poll_err = io::Error::last_os_error();
            if poll_err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(poll_err.into());
        }
    }
    Ok(true)
}

#[cfg(any(not(unix), test))]
enum PipeWriteCmd {
    Frame(Vec<u8>),
    Shutdown,
}

#[cfg(any(not(unix), test))]
enum PipeIoEvent {
    Banner(Result<bool>),
    WriteDone(io::Result<()>),
    Response(Result<(u8, Vec<u8>)>),
}

/// Dedicated reader + writer thread pair over anonymous pipes for platforms without
/// `poll(2)` on pipe handles (Windows). Concurrent draining of stdout eliminates
/// bidirectional pipe buffer deadlocks on large frames, and `recv_timeout(deadline - now)`
/// strictly enforces both startup handshake and per-frame deadlines.
#[cfg(any(not(unix), test))]
struct ThreadedPipeTransport {
    write_tx: Option<std::sync::mpsc::SyncSender<PipeWriteCmd>>,
    event_rx: std::sync::mpsc::Receiver<PipeIoEvent>,
}

#[cfg(any(not(unix), test))]
fn read_exact_or_eof(reader: &mut impl io::Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(any(not(unix), test))]
impl ThreadedPipeTransport {
    fn spawn<W, R>(mut stdin: W, mut stdout: R, max_response_bytes: usize) -> Result<Self>
    where
        W: io::Write + Send + 'static,
        R: io::Read + Send + 'static,
    {
        let (event_tx, event_rx) = std::sync::mpsc::channel::<PipeIoEvent>();
        let (write_tx, write_rx) = std::sync::mpsc::sync_channel::<PipeWriteCmd>(1);

        let read_tx = event_tx.clone();
        std::thread::Builder::new()
            .name("lumen-batch-read".to_owned())
            .spawn(move || {
                let mut banner = [0_u8; 8];
                match read_exact_or_eof(&mut stdout, &mut banner) {
                    Ok(true) if &banner == BATCH_HANDSHAKE => {
                        if read_tx.send(PipeIoEvent::Banner(Ok(true))).is_err() {
                            return;
                        }
                    }
                    Ok(_) => {
                        let _ = read_tx.send(PipeIoEvent::Banner(Ok(false)));
                        return;
                    }
                    Err(e) => {
                        let _ = read_tx.send(PipeIoEvent::Banner(Err(e.into())));
                        return;
                    }
                }

                loop {
                    let mut hdr = [0_u8; 5];
                    match read_exact_or_eof(&mut stdout, &mut hdr) {
                        Ok(true) => {}
                        Ok(false) => {
                            let _ = read_tx.send(PipeIoEvent::Response(Err(io::Error::new(
                                ErrorKind::UnexpectedEof,
                                "batch worker exited early",
                            )
                            .into())));
                            break;
                        }
                        Err(e) => {
                            let _ = read_tx.send(PipeIoEvent::Response(Err(e.into())));
                            break;
                        }
                    }
                    let resp_len = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
                    if resp_len > max_response_bytes {
                        let _ = read_tx.send(PipeIoEvent::Response(Err(anyhow::anyhow!(
                            "batch extractor response exceeded limit"
                        ))));
                        break;
                    }
                    let mut body = vec![0_u8; resp_len];
                    if resp_len > 0 {
                        match read_exact_or_eof(&mut stdout, &mut body) {
                            Ok(true) => {}
                            Ok(false) => {
                                let _ = read_tx.send(PipeIoEvent::Response(Err(io::Error::new(
                                    ErrorKind::UnexpectedEof,
                                    "batch worker truncated response",
                                )
                                .into())));
                                break;
                            }
                            Err(e) => {
                                let _ = read_tx.send(PipeIoEvent::Response(Err(e.into())));
                                break;
                            }
                        }
                    }
                    if read_tx
                        .send(PipeIoEvent::Response(Ok((hdr[0], body))))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .context("spawn batch worker reader thread")?;

        std::thread::Builder::new()
            .name("lumen-batch-write".to_owned())
            .spawn(move || {
                for cmd in write_rx {
                    match cmd {
                        PipeWriteCmd::Frame(payload) => {
                            let res = stdin
                                .write_all(&(payload.len() as u32).to_be_bytes())
                                .and_then(|()| stdin.write_all(&payload))
                                .and_then(|()| stdin.flush());
                            let failed = res.is_err();
                            if event_tx.send(PipeIoEvent::WriteDone(res)).is_err() || failed {
                                break;
                            }
                        }
                        PipeWriteCmd::Shutdown => {
                            let _ = stdin.write_all(&0_u32.to_be_bytes());
                            let _ = stdin.flush();
                            break;
                        }
                    }
                }
            })
            .context("spawn batch worker writer thread")?;

        Ok(Self {
            write_tx: Some(write_tx),
            event_rx,
        })
    }

    fn wait_banner(&self, deadline: Instant) -> Result<bool> {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into());
        }
        match self.event_rx.recv_timeout(rem) {
            Ok(PipeIoEvent::Banner(res)) => res,
            Ok(_) => Ok(false),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err(io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(false),
        }
    }

    fn exchange_frame(&self, payload: &[u8], deadline: Instant) -> Result<(u8, Vec<u8>)> {
        let tx = self
            .write_tx
            .as_ref()
            .ok_or_else(|| io::Error::new(ErrorKind::BrokenPipe, "batch worker closed stdin"))?;
        tx.try_send(PipeWriteCmd::Frame(payload.to_vec()))
            .map_err(|_| io::Error::new(ErrorKind::BrokenPipe, "batch worker stdin unavailable"))?;

        let mut write_done = false;
        let mut response: Option<(u8, Vec<u8>)> = None;
        while !write_done || response.is_none() {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(
                    io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into(),
                );
            }
            match self.event_rx.recv_timeout(rem) {
                Ok(PipeIoEvent::WriteDone(Ok(()))) => write_done = true,
                Ok(PipeIoEvent::WriteDone(Err(e))) => return Err(e.into()),
                Ok(PipeIoEvent::Response(Ok(frame))) => response = Some(frame),
                Ok(PipeIoEvent::Response(Err(e))) => return Err(e),
                Ok(PipeIoEvent::Banner(_)) => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "unexpected duplicate batch handshake",
                    )
                    .into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err(
                        io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into(),
                    );
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "batch worker exited early",
                    )
                    .into());
                }
            }
        }
        Ok(response.expect("response received"))
    }

    fn send_shutdown(&mut self) {
        if let Some(tx) = self.write_tx.take() {
            let _ = tx.try_send(PipeWriteCmd::Shutdown);
        }
    }
}

#[cfg(unix)]
fn exchange_batch_frame(
    stdin: &mut std::process::ChildStdin,
    stdout: &mut std::process::ChildStdout,
    payload: &[u8],
    max_response_bytes: usize,
    deadline: Instant,
) -> Result<(u8, Vec<u8>)> {
    use std::os::fd::AsRawFd;
    let in_fd = stdin.as_raw_fd();
    let out_fd = stdout.as_raw_fd();
    set_nonblocking(in_fd, true)?;
    set_nonblocking(out_fd, true)?;

    let len_hdr = (payload.len() as u32).to_be_bytes();
    let total_write = 4 + payload.len();
    let mut written = 0usize;

    let mut resp_hdr = [0_u8; 5];
    let mut hdr_read = 0usize;
    let mut resp_body: Vec<u8> = Vec::new();
    let mut resp_len = 0usize;
    let mut body_read = 0usize;

    loop {
        // 1. Progress writing request header + payload without blocking.
        while written < total_write {
            let (ptr, rem) = if written < 4 {
                (len_hdr[written..].as_ptr(), 4 - written)
            } else {
                let off = written - 4;
                (payload[off..].as_ptr(), payload.len() - off)
            };
            let n = unsafe { libc::write(in_fd, ptr.cast(), rem) };
            if n > 0 {
                written += n as usize;
                continue;
            }
            if n == 0 {
                return Err(
                    io::Error::new(ErrorKind::WriteZero, "batch worker closed stdin").into(),
                );
            }
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == ErrorKind::WouldBlock {
                break;
            }
            return Err(err.into());
        }

        // 2. Progress reading response header + body without blocking.
        loop {
            if hdr_read < 5 {
                let n = unsafe {
                    libc::read(
                        out_fd,
                        resp_hdr[hdr_read..].as_mut_ptr().cast(),
                        5 - hdr_read,
                    )
                };
                if n > 0 {
                    hdr_read += n as usize;
                    if hdr_read == 5 {
                        resp_len = u32::from_be_bytes([
                            resp_hdr[1],
                            resp_hdr[2],
                            resp_hdr[3],
                            resp_hdr[4],
                        ]) as usize;
                        ensure!(
                            resp_len <= max_response_bytes,
                            "batch extractor response exceeded limit"
                        );
                        resp_body.resize(resp_len, 0);
                        if resp_len == 0 && written == total_write {
                            return Ok((resp_hdr[0], resp_body));
                        }
                    }
                    continue;
                }
                if n == 0 {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "batch worker exited early",
                    )
                    .into());
                }
                let err = io::Error::last_os_error();
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == ErrorKind::WouldBlock {
                    break;
                }
                return Err(err.into());
            } else if body_read < resp_len {
                let n = unsafe {
                    libc::read(
                        out_fd,
                        resp_body[body_read..].as_mut_ptr().cast(),
                        resp_len - body_read,
                    )
                };
                if n > 0 {
                    body_read += n as usize;
                    if body_read == resp_len && written == total_write {
                        return Ok((resp_hdr[0], resp_body));
                    }
                    continue;
                }
                if n == 0 {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "batch worker truncated response",
                    )
                    .into());
                }
                let err = io::Error::last_os_error();
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == ErrorKind::WouldBlock {
                    break;
                }
                return Err(err.into());
            } else if written == total_write {
                return Ok((resp_hdr[0], resp_body));
            } else {
                break;
            }
        }

        let timeout_ms = poll_remaining_ms(deadline)?;
        let mut pfds = [
            libc::pollfd {
                fd: out_fd,
                events: if hdr_read < 5 || body_read < resp_len {
                    libc::POLLIN
                } else {
                    0
                },
                revents: 0,
            },
            libc::pollfd {
                fd: in_fd,
                events: if written < total_write {
                    libc::POLLOUT
                } else {
                    0
                },
                revents: 0,
            },
        ];
        let nfds = if written < total_write { 2 } else { 1 };
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
        if rc == 0 {
            return Err(io::Error::new(ErrorKind::TimedOut, "batch extractor timed out").into());
        }
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }
}

#[cfg(not(windows))]
fn is_app_resource_helper(path: &Path, helper_name: &str) -> bool {
    path.file_name().and_then(|n| n.to_str()) == Some(helper_name)
        && path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Resources"))
        && path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Contents"))
        && path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .and_then(Path::extension)
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

fn helper_binary_stamp(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path).context("read bundled extractor metadata")?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = meta.is_file();
    ensure!(
        executable,
        "bundled extractor must be an executable regular file"
    );
    Ok(crate::index::stamp(&meta))
}

fn resolve_bundled_helper(helper_name: &str) -> Option<(PathBuf, String)> {
    #[cfg(windows)]
    {
        let _ = helper_name;
        None
    }
    #[cfg(not(windows))]
    {
        let engine = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
        let executable = engine.with_file_name(helper_name);
        if !is_app_resource_helper(&executable, helper_name) {
            return None;
        }
        let stamp = helper_binary_stamp(&executable).ok()?;
        Some((executable, stamp))
    }
}

struct ContentWorkerPool {
    pdf: Option<PersistentExtractorWorker>,
    ocr: Option<PersistentExtractorWorker>,
}

impl ContentWorkerPool {
    fn for_session(coverage: &Coverage, ocr_enabled: bool) -> Self {
        let pdf = if coverage.scope.pdf_helper_policy == Some(PdfHelperPolicy::Bundled) {
            resolve_bundled_helper("LumenPdfExtractor").map(|(exe, stamp)| {
                PersistentExtractorWorker::new(
                    exe,
                    vec!["--pages-v1".into(), "--batch".into()],
                    Some(stamp),
                    PDF_BATCH_MAX_RESPONSE_BYTES,
                    Duration::from_secs(15),
                )
            })
        } else {
            None
        };
        let ocr = if ocr_enabled {
            resolve_bundled_helper("LumenImageOcrExtractor").map(|(exe, stamp)| {
                PersistentExtractorWorker::new(
                    exe,
                    vec!["--batch".into()],
                    Some(stamp),
                    OCR_BATCH_MAX_RESPONSE_BYTES,
                    Duration::from_secs(30),
                )
            })
        } else {
            None
        };
        Self { pdf, ocr }
    }

    fn has_pdf(&self) -> bool {
        self.pdf.as_ref().is_some_and(|w| w.batch_supported)
    }

    fn has_ocr(&self) -> bool {
        self.ocr.as_ref().is_some_and(|w| w.batch_supported)
    }

    fn extract_pdf_local(&mut self, path: &Path, meta: &fs::Metadata) -> Result<PoolOutcome> {
        let Some(worker) = self.pdf.as_mut() else {
            return Ok(PoolOutcome::FallbackSingleShot);
        };
        if !meta.is_file()
            || platform::availability(path, meta) == "placeholder"
            || meta.len() > PDF_MAX_INPUT_BYTES
        {
            return Ok(PoolOutcome::Extracted(Err(anyhow::anyhow!(
                "PDF exceeded size limit or is not resident"
            ))));
        }
        let expected_stamp = crate::index::stamp(meta);
        let bytes =
            match platform::read_local_checked(path, PDF_MAX_INPUT_BYTES, Some(&expected_stamp)) {
                Ok(b) => b,
                Err(err) => return Ok(PoolOutcome::Extracted(Err(err))),
            };
        match worker.extract_bytes(&bytes, None) {
            Ok(BatchWorkerReply::Ok(json)) => Ok(PoolOutcome::Extracted(parse_pages(&json))),
            Ok(BatchWorkerReply::Rejected(_)) => Ok(PoolOutcome::Extracted(Err(anyhow::anyhow!(
                "PDF batch extractor rejected file"
            )))),
            Ok(BatchWorkerReply::UnsupportedBatch) => Ok(PoolOutcome::FallbackSingleShot),
            Err(err) => Ok(PoolOutcome::Extracted(Err(err))),
        }
    }

    fn extract_ocr_local(&mut self, path: &Path, meta: &fs::Metadata) -> Result<PoolOutcome> {
        let Some(worker) = self.ocr.as_mut() else {
            return Ok(PoolOutcome::FallbackSingleShot);
        };
        if !meta.is_file()
            || platform::availability(path, meta) == "placeholder"
            || meta.len() > crate::image_decode::MAX_FILE_BYTES
        {
            return Ok(PoolOutcome::Extracted(Err(anyhow::anyhow!(
                "image exceeded size limit or is not resident"
            ))));
        }
        let expected_stamp = crate::index::stamp(meta);
        let bytes = match platform::read_local_checked(
            path,
            crate::image_decode::MAX_FILE_BYTES,
            Some(&expected_stamp),
        ) {
            Ok(b) => b,
            Err(err) => return Ok(PoolOutcome::Extracted(Err(err))),
        };
        match worker.extract_bytes(&bytes, None) {
            Ok(BatchWorkerReply::Ok(text)) => Ok(PoolOutcome::Extracted(
                String::from_utf8(text)
                    .map(|body| Extracted {
                        body,
                        pages: Vec::new(),
                    })
                    .map_err(Into::into),
            )),
            Ok(BatchWorkerReply::Rejected(_)) => Ok(PoolOutcome::Extracted(Err(anyhow::anyhow!(
                "OCR batch extractor rejected image"
            )))),
            Ok(BatchWorkerReply::UnsupportedBatch) => Ok(PoolOutcome::FallbackSingleShot),
            Err(err) => Ok(PoolOutcome::Extracted(Err(err))),
        }
    }
}

fn has_io_error(error: &anyhow::Error, kind: ErrorKind) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(|io| io.kind() == kind)
    })
}

fn resident_metadata(path: &Path, explicit: bool) -> io::Result<Option<fs::Metadata>> {
    // Check ancestors in root order before examining any child. Opening document
    // bytes repeats the engine's no-follow and no-materialization protections.
    let parents: Vec<_> = path.ancestors().skip(1).collect();
    for parent in parents.into_iter().rev() {
        let meta = fs::symlink_metadata(parent)?;
        if !meta.is_dir() || platform::availability(parent, &meta) == "placeholder" {
            return Ok(None);
        }
    }
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.is_file()
        && resident_content_availability(platform::availability(path, &meta), explicit))
    .then_some(meta))
}

pub(super) struct Extracted {
    pub body: String,
    pub pages: Vec<PageSpan>,
}
#[derive(Clone, Copy)]
pub(super) struct PageSpan {
    pub number: u32,
    pub start: usize,
    pub end: usize,
}

pub(super) fn parse_pages(bytes: &[u8]) -> Result<Extracted> {
    #[derive(Deserialize)]
    struct Page {
        page: u32,
        text: String,
    }
    let input: Vec<Page> = serde_json::from_slice(bytes)?;
    ensure!(
        !input.is_empty() && input.len() <= 350,
        "invalid PDF page count"
    );
    let mut output = Extracted {
        body: String::new(),
        pages: Vec::with_capacity(input.len()),
    };
    let mut previous = 0;
    for page in input {
        ensure!(
            page.page > previous && page.page <= 350 && !page.text.is_empty(),
            "invalid PDF page"
        );
        previous = page.page;
        let start = output.body.len();
        let remaining = (MAX_DOCUMENT as usize).saturating_sub(start + 1);
        if remaining == 0 {
            break;
        }
        let slice = if page.text.len() <= remaining {
            page.text.as_str()
        } else {
            let mut cut = remaining.min(page.text.len());
            while cut > 0 && !page.text.is_char_boundary(cut) {
                cut -= 1;
            }
            let prefix = page.text[..cut].trim_end();
            if prefix.is_empty() {
                break;
            }
            prefix
        };
        output.body.push_str(slice);
        output.pages.push(PageSpan {
            number: page.page,
            start,
            end: output.body.len(),
        });
        output.body.push('\n');
        if page.text.len() > remaining {
            break;
        }
    }
    Ok(output)
}

#[derive(Debug, Default, Serialize)]
pub struct ContentCategories {
    pub pdf: u64,
    pub docx: u64,
    pub text: u64,
    pub images: u64,
    pub code: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ContentSubfolder {
    pub path: String,
    pub name: String,
    pub count: u64,
    pub suggested_noise: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_reason: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct ContentPreview {
    pub total_files: u64,
    pub by_category: ContentCategories,
    pub top_subfolders: Vec<ContentSubfolder>,
}

const PREVIEW_SUBFOLDERS: usize = 8;
const NOISY_FOLDER_FILES: u64 = 2000;
const PROTECTED_KB_VOLUME: u64 = 5000;
const SEQUENTIAL_FRAME_THRESHOLD: u64 = 100;
const IMAGE_DUMP_THRESHOLD: u64 = 200;

#[derive(Default)]
struct FolderStats {
    count: u64,
    images: u64,
    sequential_frames: u64,
    ai_artifacts: u64,
}

fn is_ai_runtime_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "comfyui"
            | "huggingface"
            | "modelscope"
            | ".ollama"
            | "ollama"
            | ".omlx"
            | "omlx"
            | "stable-diffusion"
            | "stable-diffusion-webui"
            | "sd-webui"
            | "automatic1111"
            | "invokeai"
            | "lmstudio"
            | "lm-studio"
            | "webui-forge"
            | "koboldcpp"
            | "text-generation-webui"
            | "oobabooga"
            | "vllm"
            | "llama.cpp"
    )
}

fn is_ai_weight_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("safetensors")
                || ext.eq_ignore_ascii_case("gguf")
                || ext.eq_ignore_ascii_case("ckpt")
                || ext.eq_ignore_ascii_case("onnx")
                || ext.eq_ignore_ascii_case("pth")
                || ext.eq_ignore_ascii_case("mlmodel")
        })
}

fn is_sequential_frame(path: &Path, category: ContentCategory) -> bool {
    if category != ContentCategory::Image {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let trimmed = stem.trim_end_matches(['_', '-']);
    let trailing_digits = trimmed.bytes().rev().take_while(u8::is_ascii_digit).count();
    if trailing_digits >= 3 {
        return true;
    }
    if trailing_digits >= 1 {
        let prefix = trimmed[..trimmed.len() - trailing_digits].trim_end_matches(['_', '-', ' ']);
        if prefix.eq_ignore_ascii_case("frame")
            || prefix.eq_ignore_ascii_case("frames")
            || prefix.eq_ignore_ascii_case("seq")
        {
            return true;
        }
    }
    false
}

fn is_knowledge_base_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const KB_NAMES: &[&str] = &["obsidian", "notes", "vault", "wiki", "knowledge"];
    KB_NAMES.iter().any(|kw| {
        lower == *kw
            || lower.starts_with(&format!("{kw}-"))
            || lower.starts_with(&format!("{kw}_"))
            || lower.starts_with(&format!("{kw} "))
            || lower.ends_with(&format!("-{kw}"))
            || lower.ends_with(&format!("_{kw}"))
            || lower.ends_with(&format!(" {kw}"))
    })
}

fn classify_folder_noise(name: &str, stats: &FolderStats) -> Option<&'static str> {
    if is_knowledge_base_dir(name) {
        if crate::content_noise_dir(name) {
            return Some("noise_dir");
        }
        if stats.count >= PROTECTED_KB_VOLUME {
            return Some("high_volume");
        }
        return None;
    }
    if is_ai_runtime_dir_name(name) || stats.ai_artifacts > 0 {
        return Some("ai_runtime");
    }
    if crate::content_noise_dir(name) {
        return Some("noise_dir");
    }
    if stats.sequential_frames >= SEQUENTIAL_FRAME_THRESHOLD {
        return Some("sequential_frames");
    }
    if stats.count >= IMAGE_DUMP_THRESHOLD && stats.images * 5 >= stats.count * 4 {
        return Some("image_dump");
    }
    if stats.count >= NOISY_FOLDER_FILES {
        return Some("high_volume");
    }
    None
}

/// Estimate what a content scope would index from the filename catalog alone.
/// Read-only, and it never stats or opens any indexed file.
pub fn preview_content_scope(
    database: &Path,
    roots: Vec<PathBuf>,
    filter: Option<ContentFilter>,
) -> Result<ContentPreview> {
    let conn = open_read(&absolute(database)?)?;
    let snapshot = conn.unchecked_transaction()?;
    let saved = crate::saved_index_scope(&snapshot)?;
    let filter = filter
        .or_else(|| saved.as_ref().map(|scope| scope.content_filter.clone()))
        .unwrap_or_default();
    let mut roots = if roots.is_empty() {
        saved
            .and_then(|scope| scope.content_roots)
            .unwrap_or_default()
    } else {
        roots
            .iter()
            .map(|root| absolute(root).map(|p| crate::platform::filesystem_spelling(&p)))
            .collect::<Result<_>>()?
    };
    roots.retain(|root| !crate::is_volume_root(root));
    roots.sort();
    roots.dedup();
    let nested = |root: &PathBuf| {
        roots
            .iter()
            .any(|other| other != root && root.starts_with(other))
    };
    let roots: Vec<PathBuf> = roots.iter().filter(|root| !nested(root)).cloned().collect();
    let mut preview = ContentPreview::default();
    let mut folders: HashMap<PathBuf, FolderStats> = HashMap::new();
    let mut select = snapshot.prepare(
        "SELECT path FROM item WHERE path>=?1 AND path<?2 AND kind='file'
         AND availability IN ('local','provider_metadata_only')",
    )?;
    for root in &roots {
        let Some(text) = root.to_str() else {
            continue;
        };
        for (lo, hi) in crate::child_prefix_bounds(text) {
            let mut rows = select.query(params![lo, hi])?;
            while let Some(row) = rows.next()? {
                let path = Path::new(row.get_ref(0)?.as_str()?);
                if is_ai_weight_file(path)
                    && let Some(parent) = path.strip_prefix(root).ok().and_then(Path::parent)
                {
                    let mut folder = root.clone();
                    for part in parent.components().take(2) {
                        folder.push(part);
                        folders.entry(folder.clone()).or_default().ai_artifacts += 1;
                    }
                }
                if filter.excludes(path, &roots) {
                    continue;
                }
                let Some(category) = filter.category(path) else {
                    continue;
                };
                preview.total_files += 1;
                let counter = &mut preview.by_category;
                *match category {
                    ContentCategory::Pdf => &mut counter.pdf,
                    ContentCategory::Docx => &mut counter.docx,
                    ContentCategory::Text => &mut counter.text,
                    ContentCategory::Image => &mut counter.images,
                    ContentCategory::Code => &mut counter.code,
                } += 1;
                let is_image = category == ContentCategory::Image;
                let is_frame = is_sequential_frame(path, category);
                let Some(parent) = path.strip_prefix(root).ok().and_then(Path::parent) else {
                    continue;
                };
                let mut folder = root.clone();
                for part in parent.components().take(2) {
                    folder.push(part);
                    let stats = folders.entry(folder.clone()).or_default();
                    stats.count += 1;
                    if is_image {
                        stats.images += 1;
                    }
                    if is_frame {
                        stats.sequential_frames += 1;
                    }
                }
            }
        }
    }
    let mut folders: Vec<_> = folders
        .into_iter()
        .filter(|(_, stats)| stats.count > 0)
        .collect();
    folders.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(&b.0)));
    preview.top_subfolders = folders
        .into_iter()
        .take(PREVIEW_SUBFOLDERS)
        .filter_map(|(path, stats)| {
            let name = path.file_name()?.to_str()?.to_owned();
            let noise_reason = classify_folder_noise(&name, &stats).map(str::to_owned);
            let suggested_noise = noise_reason.is_some();
            Some(ContentSubfolder {
                path: path.into_os_string().into_string().ok()?,
                name,
                count: stats.count,
                suggested_noise,
                noise_reason,
            })
        })
        .collect();
    Ok(preview)
}

pub(super) fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
    )?
    .query_row([name], |r| r.get(0))
}

pub(super) fn pages(conn: &Connection, id: i64) -> rusqlite::Result<Vec<PageSpan>> {
    if !has_table(conn, "pdf_page")? {
        return Ok(Vec::new());
    }
    conn.prepare_cached(
        "SELECT page,start_byte,end_byte FROM pdf_page WHERE document_id=?1 ORDER BY page",
    )?
    .query_map([id], |r| {
        Ok(PageSpan {
            number: r.get(0)?,
            start: r.get::<_, u32>(1)? as usize,
            end: r.get::<_, u32>(2)? as usize,
        })
    })?
    .collect::<rusqlite::Result<_>>()
}

pub(super) fn pages_for_documents(
    conn: &Connection,
    doc_ids: &[i64],
) -> rusqlite::Result<HashMap<i64, Vec<PageSpan>>> {
    if doc_ids.is_empty() || !has_table(conn, "pdf_page")? {
        return Ok(HashMap::new());
    }
    let mut unique: Vec<i64> = doc_ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let mut grouped: HashMap<i64, Vec<PageSpan>> = HashMap::with_capacity(unique.len());
    const BATCH_LIMIT: usize = 500;
    for chunk in unique.chunks(BATCH_LIMIT) {
        let mut sql = String::from(
            "SELECT document_id, page, start_byte, end_byte FROM pdf_page WHERE document_id IN (",
        );
        for i in 0..chunk.len() {
            if i > 0 {
                sql.push(',');
            }
            sql.push('?');
        }
        sql.push_str(") ORDER BY document_id, page");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                PageSpan {
                    number: r.get(1)?,
                    start: r.get::<_, u32>(2)? as usize,
                    end: r.get::<_, u32>(3)? as usize,
                },
            ))
        })?;
        for row in rows {
            let (doc_id, span) = row?;
            grouped.entry(doc_id).or_default().push(span);
        }
    }
    Ok(grouped)
}

pub(super) fn matching_page_in_spans_with_buf<'a>(
    spans: &[PageSpan],
    body: &'a str,
    words: &[impl AsRef<str>],
    norm_buf: &mut String,
) -> Option<(u32, &'a str, usize)> {
    if spans.is_empty() {
        return None;
    }
    let anchor_idx = words.iter().position(|w| !w.as_ref().is_empty());
    let Some(anchor_idx) = anchor_idx else {
        for span in spans {
            if let Some(page) = body.get(span.start..span.end) {
                return Some((span.number, page, 0));
            }
        }
        return None;
    };
    let anchor = words[anchor_idx].as_ref();
    let mut cursor = 0usize;
    while cursor < body.len() {
        let match_start = crate::find_normalized_match_from(body, anchor, cursor, norm_buf)?;
        let idx = spans.partition_point(|s| s.end <= match_start);
        let &span = spans.get(idx)?;
        if match_start < span.start {
            cursor = span.start;
            continue;
        }
        let Some(page) = body.get(span.start..span.end) else {
            cursor = span.end.max(match_start.saturating_add(1));
            continue;
        };
        let rel = match_start - span.start;
        let anchor_in_page = if page.is_ascii() && anchor.is_ascii() {
            (rel + anchor.len() <= page.len()).then_some(rel)
        } else {
            crate::find_normalized_match_from(page, anchor, rel, norm_buf)
        };
        if let Some(anchor_pos) = anchor_in_page {
            let all_match = words.iter().enumerate().all(|(i, word)| {
                let w = word.as_ref();
                i == anchor_idx
                    || w.is_empty()
                    || crate::find_normalized_match_from(page, w, 0, norm_buf).is_some()
            });
            if all_match {
                let snippet_pos = if anchor_idx == 0 { anchor_pos } else { 0 };
                return Some((span.number, page, snippet_pos));
            }
        }
        cursor = span.end.max(match_start.saturating_add(1));
    }
    None
}

#[cfg(test)]
pub(super) fn matching_page_in_spans<'a>(
    spans: &[PageSpan],
    body: &'a str,
    words: &[impl AsRef<str>],
) -> Option<(u32, &'a str, usize)> {
    let mut norm_buf = String::new();
    matching_page_in_spans_with_buf(spans, body, words, &mut norm_buf)
}

#[allow(dead_code)]
pub(super) fn matching_page<'a>(
    conn: &Connection,
    id: i64,
    body: &'a str,
    words: &[impl AsRef<str>],
) -> rusqlite::Result<Option<(u32, &'a str)>> {
    let spans = pages(conn, id)?;
    let mut norm_buf = String::new();
    Ok(
        matching_page_in_spans_with_buf(&spans, body, words, &mut norm_buf)
            .map(|(number, page, _)| (number, page)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    fn retry_extractor(timeout: bool) {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-content-retry-{}-{}",
                std::process::id(),
                if timeout { "timeout" } else { "permission" }
            ));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let database = root.join("index.db");
        let helper = root.join("extractor");
        fs::write(
            &helper,
            "#!/bin/sh\ncat >/dev/null\nprintf 'recovered document'\n",
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(docs.join("sample.pdf"), b"%PDF-1.4\n").unwrap();
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                content_roots: Some(vec![]),
                pdf_helper: Some(helper.clone()),
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs], false).unwrap();
        if timeout {
            // Exercise the real extractor deadline without a 100% CPU busy loop or
            // immortal orphan if the outer test runner is externally SIGKILLed.
            fs::write(&helper, "#!/bin/sh\ncat >/dev/null\nexec sleep 30\n").unwrap();
        } else {
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let failed = index_content(&database, 1).unwrap();
        assert_eq!(failed.pending, 1);
        assert_eq!(failed.indexed, 0);
        assert_eq!(failed.skipped, 1);
        let reader = open_read(&database).unwrap();
        let stamped: i64 = reader
            .query_row(
                "SELECT count(*) FROM content_job WHERE stamp IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stamped, 0);
        drop(reader);
        fs::write(
            &helper,
            "#!/bin/sh\ncat >/dev/null\nprintf 'recovered document'\n",
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        let recovered = index_content(&database, 1).unwrap();
        assert_eq!(recovered.indexed, 1);
        assert_eq!(recovered.pending, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn permission_denied_metadata_remains_pending() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-content-metadata-retry-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("sample.txt"), "recovered document").unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        fs::set_permissions(&docs, fs::Permissions::from_mode(0o000)).unwrap();
        let failed = index_content(&database, 1);
        fs::set_permissions(&docs, fs::Permissions::from_mode(0o755)).unwrap();
        let failed = failed.unwrap();
        assert_eq!(failed.pending, 1);
        assert_eq!(failed.skipped, 1);
        let recovered = index_content(&database, 1).unwrap();
        assert_eq!(recovered.indexed, 1);
        assert_eq!(recovered.pending, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saved_ocr_helper_paths_are_ignored_and_not_reserialized() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-ocr-trust-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("sample.png"), b"image fixture").unwrap();
        let helper = root.join("LumenImageOcrExtractor");
        fs::write(
            &helper,
            "#!/bin/sh\ncat >/dev/null\nprintf 'untrusted OCR'\n",
        )
        .unwrap();
        #[cfg(unix)]
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        let database = root.join("index.db");
        crate::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let report =
            apply_content_scope_with_image_ocr(&database, vec![docs.clone()], false, true).unwrap();
        assert_eq!(report["content"]["pending"], 1);
        let writer = Connection::open(&database).unwrap();
        writer
            .execute(
                "UPDATE info SET value=json_set(value,'$.image_ocr_helper',?1) WHERE key='scope'",
                [helper.to_str().unwrap()],
            )
            .unwrap();
        #[cfg(not(windows))]
        {
            let error = index_content(&database, 1)
                .err()
                .expect("a standalone engine cannot run OCR");
            assert!(
                error
                    .to_string()
                    .contains("requires the bundled LumenImageOcrExtractor")
            );
            let report =
                apply_content_scope_with_image_ocr(&database, vec![docs], false, true).unwrap();
            assert_eq!(report["content"]["pending"], 1);
        }
        #[cfg(windows)]
        {
            let indexed_ok = index_content(&database, 1).is_ok();
            let count: i64 = writer
                .query_row("SELECT count(*) FROM document", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 0);
            let report =
                apply_content_scope_with_image_ocr(&database, vec![docs], false, true).unwrap();
            assert_eq!(report["content"]["pending"], if indexed_ok { 0 } else { 1 });
        }
        let (raw, _) = saved_scope(&writer).unwrap();
        assert!(!raw.contains("image_ocr_helper"));
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn permission_denied_extraction_remains_pending() {
        retry_extractor(false);
    }

    #[cfg(unix)]
    #[test]
    fn pdf_timeout_extraction_remains_pending() {
        crate::index::with_test_pdf_timeout(std::time::Duration::from_millis(1500), || {
            retry_extractor(true);
        });
    }

    fn job_paths(database: &Path) -> Vec<String> {
        let reader = open_read(database).unwrap();
        let mut paths: Vec<String> = reader
            .prepare(
                "SELECT i.path FROM content_job j JOIN item i ON i.id=j.item_id ORDER BY i.path",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let root = fs::canonicalize(std::env::temp_dir()).unwrap();
        for path in &mut paths {
            *path = Path::new(path.as_str())
                .strip_prefix(&root)
                .unwrap()
                .components()
                .skip(2)
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
        }
        paths
    }

    fn set_mtime(path: &Path, seconds: u64) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn content_filter_skips_noise_and_code_but_keeps_their_names() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-filter-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        for (name, body) in [
            ("notes.txt", "prose"),
            ("report.log", "log line"),
            ("sheets/table.csv", "a,b"),
            ("nested/deep.md", "deep"),
            ("dist/bundle.txt", "generated"),
            ("build/out.md", "generated"),
            ("Logs/run.txt", "generated"),
            ("page.ocr.txt", "ocr dump"),
            ("chat.transcript.md", "transcript"),
            ("app.min.js", "minified"),
            ("main.rs", "fn main() {}"),
            ("data.json", "{}"),
            ("tool.py", "print()"),
        ] {
            let path = docs.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        assert_eq!(
            job_paths(&database),
            [
                "nested/deep.md",
                "notes.txt",
                "report.log",
                "sheets/table.csv"
            ]
        );
        // Filename search still covers every skipped file.
        let names: i64 = open_read(&database)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM item WHERE display IN ('bundle.txt','out.md','run.txt','page.ocr.txt','main.rs','app.min.js')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(names, 6);

        let code = ContentFilter {
            enable_code: true,
            ..ContentFilter::default()
        };
        apply_content_scope_with_filter(&database, vec![docs.clone()], false, false, Some(code))
            .unwrap();
        assert_eq!(
            job_paths(&database),
            [
                "data.json",
                "main.rs",
                "nested/deep.md",
                "notes.txt",
                "report.log",
                "sheets/table.csv",
                "tool.py"
            ]
        );
        // Without a filter argument the saved filter is kept.
        let kept = apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        assert_eq!(kept["scope"]["content_filter"]["enable_code"], true);

        let custom = ContentFilter {
            allow_extensions: vec![".PY".into()],
            deny_extensions: vec!["log".into()],
            deny_folders: vec!["Nested".into(), docs.join("sheets").display().to_string()],
            ..ContentFilter::default()
        };
        apply_content_scope_with_filter(&database, vec![docs.clone()], false, false, Some(custom))
            .unwrap();
        assert_eq!(job_paths(&database), ["notes.txt", "tool.py"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn index_content_extracts_newest_documents_first_in_parallel_batches() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-newest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for (index, name) in ["old.txt", "middle.md", "new.txt", "newest.md"]
            .into_iter()
            .enumerate()
        {
            let path = docs.join(name);
            fs::write(&path, format!("body of {name}")).unwrap();
            set_mtime(&path, 1_600_000_000 + index as u64 * 1000);
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        let indexed = |database: &Path| -> Vec<String> {
            open_read(database)
                .unwrap()
                .prepare(
                    "SELECT i.display FROM document d JOIN item i USING(id) ORDER BY i.mtime DESC",
                )
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let first = index_content(&database, 2).unwrap();
        assert_eq!((first.processed, first.indexed, first.pending), (2, 2, 2));
        assert_eq!(indexed(&database), ["newest.md", "new.txt"]);
        // The next run resumes after the cursor with the older documents.
        let rest = index_content(&database, 32).unwrap();
        assert_eq!((rest.indexed, rest.pending), (2, 0));
        assert_eq!(
            indexed(&database),
            ["newest.md", "new.txt", "middle.md", "old.txt"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_content_scope_reads_only_the_catalog() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-preview-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        for name in [
            "a/one.pdf",
            "a/two.docx",
            "a/b/three.md",
            "c/photo.png",
            "c/main.rs",
            "dist/skip.txt",
            "top.txt",
        ] {
            let mut path = docs.clone();
            for segment in name.split('/') {
                path.push(segment);
            }
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        // Inflate one folder in the catalog only; the preview never looks on disk.
        Connection::open(&database)
            .unwrap()
            .execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2000)
                 SELECT ?1||?2||'bulk'||?2||'f'||i||'.txt','f','file','local','f','f','f','f' FROM n",
                [docs.to_str().unwrap(), std::path::MAIN_SEPARATOR_STR],
            )
            .unwrap();
        fs::remove_dir_all(&docs).unwrap();
        let preview = preview_content_scope(&database, vec![docs.clone()], None).unwrap();
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["total_files"], 2005);
        assert_eq!(
            json["by_category"],
            serde_json::json!({"pdf":1,"docx":1,"text":2002,"images":1,"code":0})
        );
        let folders = &json["top_subfolders"];
        assert_eq!(folders[0]["name"], "bulk");
        assert_eq!(folders[0]["count"], 2000);
        assert_eq!(folders[0]["suggested_noise"], true);
        assert_eq!(folders[0]["path"], docs.join("bulk").to_str().unwrap());
        assert_eq!(folders[1]["name"], "a");
        assert_eq!(folders[1]["count"], 3);
        assert_eq!(folders[1]["suggested_noise"], false);
        assert!(
            folders
                .as_array()
                .unwrap()
                .iter()
                .any(|folder| folder["path"] == docs.join("a").join("b").to_str().unwrap())
        );
        let code = preview_content_scope(
            &database,
            vec![docs.clone()],
            Some(ContentFilter {
                enable_code: true,
                enable_images: false,
                ..ContentFilter::default()
            }),
        )
        .unwrap();
        assert_eq!((code.by_category.code, code.by_category.images), (1, 0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_content_scope_classifies_noise_reasons_and_protects_knowledge_bases() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-content-noise-reasons-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("seed.md"), "seed").unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();

        let conn = Connection::open(&database).unwrap();
        let base = docs.to_str().unwrap();
        let sep = std::path::MAIN_SEPARATOR_STR;
        // 1. ai_runtime: folder containing .safetensors weights + indexable files
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             VALUES (?1||?2||'my_sd'||?2||'checkpoints'||?2||'flux.safetensors','flux.safetensors','file','local','flux','f','f','f')",
            [base, sep],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<30)
             SELECT ?1||?2||'my_sd'||?2||'prompt_'||i||'.txt','p','file','local','p','p','p','p' FROM n",
            [base, sep],
        )
        .unwrap();
        // 2. sequential_frames: 110 frame_0001.png .. frame_0110.png
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<110)
             SELECT ?1||?2||'renders'||?2||'frame_'||printf('%04d', i)||'.png','f','file','local','f','f','f','f' FROM n",
            [base, sep],
        )
        .unwrap();
        // 3. image_dump: 220 non-sequential images (>= 80% images)
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<220)
             SELECT ?1||?2||'screenshots'||?2||'shot_'||i||'_final.png','s','file','local','s','s','s','s' FROM n",
            [base, sep],
        )
        .unwrap();
        // 4. Protected knowledge-base folder with 2500 notes (< 5000)
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2500)
             SELECT ?1||?2||'Obsidian'||?2||'note_'||i||'.md','n','file','local','n','n','n','n' FROM n",
            [base, sep],
        )
        .unwrap();
        // 5. Huge knowledge-base folder with 5000 notes (>= 5000 -> high_volume)
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
             SELECT ?1||?2||'wiki'||?2||'page_'||i||'.md','w','file','local','w','w','w','w' FROM n",
            [base, sep],
        )
        .unwrap();
        // 6. Regular high-volume folder (2100 files -> high_volume)
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2100)
             SELECT ?1||?2||'exports'||?2||'item_'||i||'.txt','e','file','local','e','e','e','e' FROM n",
            [base, sep],
        )
        .unwrap();
        drop(conn);
        fs::remove_dir_all(&docs).unwrap();

        let preview = preview_content_scope(&database, vec![docs.clone()], None).unwrap();
        let find = |name: &str| {
            preview
                .top_subfolders
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("missing subfolder {name}: {:?}", preview.top_subfolders))
        };

        let obsidian = find("Obsidian");
        assert!(!obsidian.suggested_noise);
        assert_eq!(obsidian.noise_reason, None);

        let wiki = find("wiki");
        assert!(wiki.suggested_noise);
        assert_eq!(wiki.noise_reason.as_deref(), Some("high_volume"));

        let exports = find("exports");
        assert!(exports.suggested_noise);
        assert_eq!(exports.noise_reason.as_deref(), Some("high_volume"));

        let screenshots = find("screenshots");
        assert!(screenshots.suggested_noise);
        assert_eq!(screenshots.noise_reason.as_deref(), Some("image_dump"));

        let renders = find("renders");
        assert!(renders.suggested_noise);
        assert_eq!(renders.noise_reason.as_deref(), Some("sequential_frames"));

        let my_sd = find("my_sd");
        assert!(my_sd.suggested_noise);
        assert_eq!(my_sd.noise_reason.as_deref(), Some("ai_runtime"));

        // Direct noise_dir classification + dynamic worker range check.
        assert_eq!(
            classify_folder_noise(
                "dist",
                &FolderStats {
                    count: 5,
                    ..FolderStats::default()
                }
            ),
            Some("noise_dir")
        );
        assert!((4..=16).contains(&parallel_workers_for(8, false, false)));
        assert_eq!(parallel_workers_for(8, true, false), 2);
        assert_eq!(parallel_workers_for(8, false, true), 1);
        assert!((1..=16).contains(&parallel_workers()));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn indexes_legacy_office_rtf_and_subtitle_documents_with_version_tags() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-legacy-ext-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        let cloud_dir = docs
            .join("Library")
            .join("CloudStorage")
            .join("OneDrive-Test");
        fs::create_dir_all(&cloud_dir).unwrap();
        fs::write(
            docs.join("contract.doc"),
            crate::legacy_office::tests::build_synthetic_doc(false),
        )
        .unwrap();
        fs::write(
            docs.join("ledger.xls"),
            crate::legacy_office::tests::build_synthetic_xls(false),
        )
        .unwrap();
        // Hydrated cloud file (SF_DATALESS == 0, availability == "provider_metadata_only")
        fs::write(
            cloud_dir.join("deck.ppt"),
            crate::legacy_office::tests::build_synthetic_ppt(),
        )
        .unwrap();
        fs::write(
            docs.join("memo.rtf"),
            br"{\rtf1\ansi\ansicpg936\uc1{\fonttbl{\f0 Song;}} \'d6\'d0\'ce\'c4RTF\par body}",
        )
        .unwrap();
        fs::write(
            docs.join("talk.vtt"),
            "WEBVTT\n\n00:00:05.000 --> 00:00:08.000\n<b>会议纪要要点</b>\n",
        )
        .unwrap();
        fs::write(
            docs.join("clip.srt"),
            "1\n00:01:02,000 --> 00:01:05,000\n字幕搜索测试\n",
        )
        .unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();
        let batch = index_content(&database, 16).unwrap();
        assert_eq!((batch.indexed, batch.pending), (6, 0));

        let conn = open_read(&database).unwrap();
        let stamps: Vec<(String, String)> = conn
            .prepare(
                "SELECT i.display, ds.stamp FROM item i JOIN document_state ds ON i.id=ds.id ORDER BY i.display",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(stamps.len(), 6);
        assert!(stamps[0].0 == "clip.srt" && stamps[0].1.ends_with(":subtitle-v1"));
        assert!(stamps[1].0 == "contract.doc" && stamps[1].1.ends_with(":doc-v1"));
        assert!(stamps[2].0 == "deck.ppt" && stamps[2].1.ends_with(":ppt-v1"));
        assert!(stamps[3].0 == "ledger.xls" && stamps[3].1.ends_with(":xls-v1"));
        assert!(stamps[4].0 == "memo.rtf" && stamps[4].1.ends_with(":rtf-v1"));
        assert!(stamps[5].0 == "talk.vtt" && stamps[5].1.ends_with(":subtitle-v1"));

        for (query, expected_suffix) in [
            ("中文合同条款", "contract.doc"),
            ("财务报表", "ledger.xls"),
            ("年度架构评审", "deck.ppt"),
            ("中文RTF", "memo.rtf"),
            ("会议纪要要点", "talk.vtt"),
            ("字幕搜索测试", "clip.srt"),
        ] {
            let hits = crate::search(&conn, query, crate::Mode::Text, 5, None).unwrap();
            assert_eq!(hits.len(), 1, "query={query} hits={hits:?}");
            assert!(
                hits[0].path.ends_with(expected_suffix),
                "query={query} path={}",
                hits[0].path
            );
        }

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_cursor_is_atomic_with_immediate_tx_and_preserves_resume_on_budget_exhaustion() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lumen-content-cursor-atomic-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let first_txt = docs.join("first.txt");
        let second_txt = docs.join("second.txt");
        fs::write(&first_txt, "first body").unwrap();
        fs::write(&second_txt, "second body").unwrap();
        set_mtime(&first_txt, 1_700_000_200);
        set_mtime(&second_txt, 1_700_000_100);

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();

        let read_cursor = |db: &Path| -> Option<String> {
            open_read(db)
                .unwrap()
                .query_row(
                    "SELECT value FROM info WHERE key='content_cursor'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .unwrap()
        };

        // 1. flush_group with mismatched scope leaves content_cursor untouched and aborts cleanly.
        let (mut conn, _lease) = open_write(&database, false).unwrap();
        let (scope_identity, scope) = saved_scope(&conn).unwrap();
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        let mut jobs: Vec<Job> = conn
            .prepare("SELECT i.id,i.path,i.mtime,ds.stamp FROM content_job j JOIN item i ON i.id=j.item_id LEFT JOIN document_state ds ON ds.id=i.id ORDER BY i.mtime DESC, j.item_id")
            .unwrap()
            .query_map([], |r| {
                Ok(Job {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    mtime: r.get(2)?,
                    cached_stamp: r.get(3)?,
                })
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(jobs.len(), 2);

        let wrong_scope_budget = Budget {
            scope: "mismatched-scope",
            limit: 10,
            started: std::time::Instant::now(),
            stop: None,
        };
        let mut batch = ContentBatch::default();
        assert!(
            !flush_group(
                &mut conn,
                &coverage,
                &wrong_scope_budget,
                &mut jobs,
                &mut batch
            )
            .unwrap()
        );
        assert_eq!(read_cursor(&database), None);
        assert_eq!(batch.indexed, 0);

        // 2. flush_group when budget is exhausted under matching scope saves resume cursor before first unattempted job.
        let exhausted_budget = Budget {
            scope: &scope_identity,
            limit: 1,
            started: std::time::Instant::now(),
            stop: None,
        };
        let mut exhausted_batch = ContentBatch {
            processed: 1,
            ..ContentBatch::default()
        };
        let (first_id, first_mtime) = (jobs[0].id, jobs[0].mtime);
        assert!(
            !flush_group(
                &mut conn,
                &coverage,
                &exhausted_budget,
                &mut jobs,
                &mut exhausted_batch
            )
            .unwrap()
        );
        assert_eq!(
            read_cursor(&database).as_deref(),
            Some(format!("{first_mtime}:{}", first_id.saturating_sub(1)).as_str())
        );

        // Reset cursor and verify single-item extraction error leaves cursor untouched.
        conn.execute("DELETE FROM info WHERE key='content_cursor'", [])
            .unwrap();
        drop(conn);
        drop(_lease);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let pdf_path = docs.join("slow.pdf");
            fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
            set_mtime(&pdf_path, 1_700_000_300);

            let started = root.join("helper.started");
            let proceed = root.join("helper.proceed");
            let helper = root.join("helper.sh");
            fs::write(
                &helper,
                format!(
                    "#!/bin/sh\ncat >/dev/null\n: > \"{}\"\ni=0\nwhile [ ! -f \"{}\" ] && [ \"$i\" -lt 3000 ]; do i=$((i+1)); sleep 0.01; done\nprintf 'pdf body'\n",
                    started.display(),
                    proceed.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();

            crate::index::scan(
                &database,
                &Scope {
                    roots: vec![docs.clone()],
                    documents: true,
                    content_roots: Some(vec![docs.clone()]),
                    pdf_helper: Some(helper.clone()),
                    ..Scope::default()
                },
            )
            .unwrap();
            apply_content_scope(&database, vec![docs.clone()], false).unwrap();

            let db_for_thread = database.clone();
            let started_for_thread = started.clone();
            let proceed_for_thread = proceed.clone();
            let scope_mutator = std::thread::spawn(move || {
                while !started_for_thread.exists() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Connection::open(&db_for_thread)
                    .unwrap()
                    .execute(
                        "UPDATE info SET value=json_set(value,'$.deny',json_array('/tmp/changed')) WHERE key='scope'",
                        [],
                    )
                    .unwrap();
                fs::write(&proceed_for_thread, b"go").unwrap();
            });

            let result = index_content(&database, 1).unwrap();
            scope_mutator.join().unwrap();
            assert_eq!(result.indexed, 0);
            assert_eq!(
                read_cursor(&database),
                None,
                "single-item scope mismatch must never advance content_cursor"
            );
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stream_content_emits_zero_batch_when_nothing_pending() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-stream-zero-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs], false).unwrap();

        let stop = AtomicBool::new(false);
        let mut lines = Vec::new();
        stream_content(&database, 64, &stop, |batch| {
            lines.push(serde_json::to_string(batch)?);
            Ok(())
        })
        .unwrap();

        assert_eq!(lines.len(), 1);
        let parsed: ContentBatch = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(
            (
                parsed.processed,
                parsed.indexed,
                parsed.pending,
                parsed.skipped
            ),
            (0, 0, 0, 0)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stream_content_streams_json_batches_newest_first_and_stops_cleanly() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-stream-multi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for (idx, name) in ["d1.txt", "d2.txt", "d3.txt", "d4.txt", "d5.txt"]
            .into_iter()
            .enumerate()
        {
            let path = docs.join(name);
            fs::write(&path, format!("stream body {name}")).unwrap();
            set_mtime(&path, 1_700_000_000 + idx as u64 * 100);
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs], false).unwrap();

        // Stop cleanly after the first streamed batch.
        let stop = AtomicBool::new(false);
        let mut first_pass_lines = Vec::new();
        ContentBatch::stream(&database, 2, &stop, |batch| {
            first_pass_lines.push(serde_json::to_string(batch)?);
            stop.store(true, Ordering::Release);
            Ok(())
        })
        .unwrap();
        assert_eq!(first_pass_lines.len(), 1);
        let first: serde_json::Value = serde_json::from_str(&first_pass_lines[0]).unwrap();
        assert_eq!(first["processed"], 2);
        assert_eq!(first["indexed"], 2);
        assert_eq!(first["pending"], 3);
        assert_eq!(first["skipped"], 0);

        // Resume streaming with stop=false until pending drains to 0.
        stop.store(false, Ordering::Release);
        let mut resumed_lines = Vec::new();
        stream_content(&database, 2, &stop, |batch| {
            resumed_lines.push(serde_json::to_string(batch)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(resumed_lines.len(), 2);
        let b1: ContentBatch = serde_json::from_str(&resumed_lines[0]).unwrap();
        let b2: ContentBatch = serde_json::from_str(&resumed_lines[1]).unwrap();
        assert_eq!(
            (b1.processed, b1.indexed, b1.pending, b1.skipped),
            (2, 2, 1, 0)
        );
        assert_eq!(
            (b2.processed, b2.indexed, b2.pending, b2.skipped),
            (1, 1, 0, 0)
        );

        let indexed: Vec<String> = open_read(&database)
            .unwrap()
            .prepare("SELECT i.display FROM document d JOIN item i USING(id) ORDER BY i.mtime DESC")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(indexed, ["d5.txt", "d4.txt", "d3.txt", "d2.txt", "d1.txt"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn content_poison_pill_timeout_and_denied_report_skipped_and_index_healthy_docs() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-poison-pill-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let timeout_pdf = docs.join("01-timeout.pdf");
        let denied_doc = docs.join("02-denied.txt");
        let healthy_doc = docs.join("03-healthy.md");
        fs::write(&timeout_pdf, "%PDF-1.4\n").unwrap();
        fs::write(&denied_doc, "denied poison pill document").unwrap();
        fs::write(&healthy_doc, "healthy document after poison pills").unwrap();
        // Jobs run newest first: both poison pills are newer than the healthy file.
        set_mtime(&timeout_pdf, 1_700_000_600);
        set_mtime(&denied_doc, 1_700_000_540);
        set_mtime(&healthy_doc, 1_700_000_480);

        let helper = root.join("pdf-timeout-helper");
        let fast_fail_marker = root.join("pdf-timeout-fast-fail");
        let marker_quoted = fast_fail_marker.to_str().unwrap().replace('\'', "'\\''");
        let pdf_quoted = timeout_pdf.to_str().unwrap().replace('\'', "'\\''");
        fs::write(
            &helper,
            format!(
                "#!/bin/sh\ncat >/dev/null\nif [ -e '{marker_quoted}' ]; then\n  printf '\\n' >> '{pdf_quoted}'\n  exit 1\nfi\nexec sleep 30\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();

        let database = root.join("index.sqlite");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                content_roots: Some(vec![docs.clone()]),
                pdf_helper: Some(helper.clone()),
                ..Scope::default()
            },
        )
        .unwrap();
        fs::set_permissions(&denied_doc, fs::Permissions::from_mode(0o000)).unwrap();

        with_test_batch_time_budget(Duration::from_millis(200), || {
            crate::index::with_test_pdf_timeout(Duration::from_millis(300), || {
                let first = index_content(&database, 64).unwrap();
                assert_eq!(first.processed, 0);
                assert_eq!(first.indexed, 0);
                assert!(
                    first.skipped >= 1,
                    "expected skipped >= 1, got skipped={} pending={}",
                    first.skipped,
                    first.pending
                );
                assert_eq!(first.pending, 3);

                let second = index_content(&database, 1).unwrap();
                assert_eq!(second.processed, 1);
                assert_eq!(second.indexed, 1);
                assert_eq!(second.skipped, 1);
                assert_eq!(second.pending, 2);

                let mut session = crate::SearchSession::open(&database).unwrap();
                let hits = session
                    .search("healthy document after poison pills", crate::Mode::Text, 10)
                    .unwrap();
                assert_eq!(
                    hits.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
                    ["03-healthy.md"]
                );

                // First call above already proved real timeout + SIGKILL + pending rollback;
                // fast-fail the redundant wrap-around call on `01-timeout.pdf` so the final
                // denied-only batch check verifies skipped reporting cleanly.
                fs::write(&fast_fail_marker, "").unwrap();
                let denied_only = index_content(&database, 1).unwrap();
                assert_eq!(denied_only.processed, 0);
                assert!(
                    denied_only.skipped >= 1,
                    "expected skipped >= 1, got skipped={} pending={}",
                    denied_only.skipped,
                    denied_only.pending
                );
            });
        });

        fs::set_permissions(&denied_doc, fs::Permissions::from_mode(0o600)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn stream_content_skips_denied_poison_pill_without_spinning_forever() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-stream-skip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let denied = docs.join("denied.txt");
        let healthy = docs.join("healthy.txt");
        fs::write(&denied, "secret body").unwrap();
        fs::write(&healthy, "healthy body").unwrap();
        set_mtime(&denied, 1_700_000_500);
        set_mtime(&healthy, 1_700_000_100);

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs], false).unwrap();
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();

        let stop = AtomicBool::new(false);
        let mut batches = Vec::<ContentBatch>::new();
        stream_content(&database, 64, &stop, |batch| {
            batches.push(serde_json::from_str(&serde_json::to_string(batch)?)?);
            Ok(())
        })
        .unwrap();
        // Batch 1 indexes healthy.txt while skipping denied.txt; batch 2 attempts
        // denied.txt alone, reports processed=0/skipped=1/pending=1, and exits cleanly.
        assert_eq!(batches.len(), 2);
        assert_eq!(
            (
                batches[0].processed,
                batches[0].indexed,
                batches[0].pending,
                batches[0].skipped
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(
            (
                batches[1].processed,
                batches[1].indexed,
                batches[1].pending,
                batches[1].skipped
            ),
            (0, 0, 1, 1)
        );

        fs::set_permissions(&denied, fs::Permissions::from_mode(0o644)).unwrap();
        batches.clear();
        stream_content(&database, 64, &stop, |batch| {
            batches.push(serde_json::from_str(&serde_json::to_string(batch)?)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(
            (
                batches[0].processed,
                batches[0].indexed,
                batches[0].pending,
                batches[0].skipped
            ),
            (1, 1, 0, 0)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stream_content_reuses_joined_document_state_stamp_for_unchanged_jobs() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-unchanged-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let file = docs.join("stable.txt");
        fs::write(&file, "stable indexed text").unwrap();

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs], false).unwrap();
        let first = index_content(&database, 8).unwrap();
        assert_eq!((first.processed, first.indexed, first.pending), (1, 1, 0));

        // Clear only content_job.stamp while preserving document_state.stamp.
        Connection::open(&database)
            .unwrap()
            .execute("UPDATE content_job SET stamp=NULL", [])
            .unwrap();

        let stop = AtomicBool::new(false);
        let mut batches = Vec::<ContentBatch>::new();
        stream_content(&database, 8, &stop, |batch| {
            batches.push(serde_json::from_str(&serde_json::to_string(batch)?)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(
            (
                batches[0].processed,
                batches[0].indexed,
                batches[0].pending,
                batches[0].skipped
            ),
            (1, 0, 0, 0)
        );
        let body: String = open_read(&database)
            .unwrap()
            .query_row("SELECT body FROM document", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "stable indexed text");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builtin_windows_pdf_indexes_pages_and_matches_text_search() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-content-builtin-pdf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let pdf_path = docs.join("report.pdf");

        let mut pdf = b"%PDF-1.4\n".to_vec();
        let objs: [(u32, &[u8]); 6] = [
            (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
            (3, b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>"),
            (4, b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
            (
                5,
                b"<< /Length 31 >>\nstream\nBT /F1 12 Tf (Intro alpha) Tj ET\nendstream",
            ),
            (
                6,
                b"<< /Length 44 >>\nstream\nBT /F1 12 Tf (Quarterly Revenue Report) Tj ET\nendstream",
            ),
        ];
        let mut offsets = [0usize; 7];
        for (id, body) in objs {
            offsets[id as usize] = pdf.len();
            pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_off = pdf.len();
        pdf.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for off in &offsets[1..] {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n")
                .as_bytes(),
        );
        fs::write(&pdf_path, &pdf).unwrap();

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();

        let (conn, _lease) = open_write(&database, false).unwrap();
        let (_, scope) = saved_scope(&conn).unwrap();
        let mut coverage = Coverage::new(database.clone(), &scope).unwrap();
        coverage.pdf = Some(crate::index::PdfExtractor::builtin_windows());
        assert!(eligible_kind(&coverage, &pdf_path) == Some(DocumentKind::Pdf));

        let extracted = crate::index::extract_pdf(pdf, coverage.pdf.as_ref().unwrap()).unwrap();
        assert_eq!(extracted.pages.len(), 2);
        let id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?1",
                [pdf_path.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        let normalized = crate::norm(&extracted.body);
        save_document_with_normalized(
            &conn,
            id,
            "0:0:1:2:3:lumen-pdf:builtin-v1",
            &extracted,
            &normalized,
        )
        .unwrap();
        drop((conn, _lease));

        let reader = open_read(&database).unwrap();
        let hits = crate::search(&reader, "Quarterly Revenue", crate::Mode::Text, 5, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].pdf_page, Some(2));
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    fn build_paged_body(pages: &[&str], separator: &str) -> (String, Vec<PageSpan>) {
        let mut body = String::new();
        let mut spans = Vec::with_capacity(pages.len());
        for (i, text) in pages.iter().enumerate() {
            let start = body.len();
            body.push_str(text);
            let end = body.len();
            spans.push(PageSpan {
                number: (i + 1) as u32,
                start,
                end,
            });
            body.push_str(separator);
        }
        (body, spans)
    }

    struct StmtCounterGuard {
        handle: *mut rusqlite::ffi::sqlite3,
    }

    impl Drop for StmtCounterGuard {
        fn drop(&mut self) {
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(self.handle, 0, None, std::ptr::null_mut());
            }
        }
    }

    unsafe extern "C" fn count_sqlite_stmt(
        _mask: std::ffi::c_uint,
        ctx: *mut std::ffi::c_void,
        _p: *mut std::ffi::c_void,
        _x: *mut std::ffi::c_void,
    ) -> std::ffi::c_int {
        let counter = unsafe { &*(ctx as *const std::sync::atomic::AtomicUsize) };
        counter.fetch_add(1, Ordering::Relaxed);
        0
    }

    fn count_queries<F, R>(conn: &Connection, f: F) -> (R, usize)
    where
        F: FnOnce() -> R,
    {
        let counter = std::sync::atomic::AtomicUsize::new(0);
        let handle = unsafe { conn.handle() };
        let _guard = StmtCounterGuard { handle };
        unsafe {
            rusqlite::ffi::sqlite3_trace_v2(
                handle,
                rusqlite::ffi::SQLITE_TRACE_STMT,
                Some(count_sqlite_stmt),
                (&raw const counter).cast_mut().cast(),
            );
        }
        let result = f();
        drop(_guard);
        (result, counter.load(Ordering::Relaxed))
    }

    #[test]
    fn pdf_matching_page_in_spans_covers_late_ascii_and_unicode_nfkc() {
        // 1. Late-page ASCII PDF (match on page 199 of 200).
        let filler = "The quick brown fox jumps over the lazy dog. ".repeat(12);
        let target_page =
            format!("{filler}Summary of QUARTERLY REVENUE projections for fiscal year 2026.");
        let mut ascii_pages: Vec<&str> = vec![filler.as_str(); 200];
        ascii_pages[198] = target_page.as_str();
        let (ascii_body, ascii_spans) = build_paged_body(&ascii_pages, "\n");
        let q = crate::norm("Quarterly Revenue");
        let (page_num, page_slice, match_pos) =
            matching_page_in_spans(&ascii_spans, &ascii_body, &[&q]).unwrap();
        assert_eq!(page_num, 199);
        assert_eq!(page_slice, target_page);
        assert_eq!(
            crate::short_snippet_at(page_slice, Some(match_pos)),
            crate::short_snippet(page_slice, &q)
        );

        // 2. Late-page Unicode NFKC PDF (ligature + fullwidth + combining accents on page 199).
        let uni_filler = "Résumé café naïve 日本語テスト データ分析 ".repeat(12);
        let uni_target =
            format!("{uni_filler}Overview: ﬁnancial Ｒｅｐｏｒｔ for Cafe\u{0301} operations.");
        let mut uni_pages: Vec<&str> = vec![uni_filler.as_str(); 200];
        uni_pages[198] = uni_target.as_str();
        let (uni_body, uni_spans) = build_paged_body(&uni_pages, "\n");
        let uni_q = crate::norm("financial report");
        let (uni_num, uni_slice, uni_pos) =
            matching_page_in_spans(&uni_spans, &uni_body, &[&uni_q]).unwrap();
        assert_eq!(uni_num, 199);
        assert_eq!(uni_slice, uni_target);
        assert_eq!(
            crate::short_snippet_at(uni_slice, Some(uni_pos)),
            crate::short_snippet(uni_slice, &uni_q)
        );
    }

    #[test]
    fn pdf_matching_page_in_spans_multi_word_boundary_and_edge_cases() {
        // Multi-word same-page matching and cross-page boundary exclusion.
        // Adjacent spans without separator ensure a match straddling span.end is excluded.
        let (body, spans) = build_paged_body(
            &[
                "only alpha here",
                "only beta here",
                "ends with alp",
                "ha and beta on next page",
                "both Alpha and Beta live on page five",
            ],
            "",
        );
        let w1 = crate::norm("alpha");
        let w2 = crate::norm("beta");
        let (num, slice, pos) = matching_page_in_spans(&spans, &body, &[&w1, &w2]).unwrap();
        assert_eq!(num, 5);
        assert_eq!(slice, "both Alpha and Beta live on page five");
        assert_eq!(&slice[pos..pos + 5], "Alpha");

        // When the only occurrence straddles a page boundary, no page matches.
        let (straddle_body, straddle_spans) =
            build_paged_body(&["first half alp", "ha second half"], "");
        assert!(matching_page_in_spans(&straddle_spans, &straddle_body, &[&w1]).is_none());

        // Empty words slice returns the first valid span at offset 0.
        let empty_words: [&str; 0] = [];
        let (num_empty, slice_empty, pos_empty) =
            matching_page_in_spans(&spans, &body, &empty_words).unwrap();
        assert_eq!(num_empty, 1);
        assert_eq!(slice_empty, "only alpha here");
        assert_eq!(pos_empty, 0);

        // Invalid byte spans (mid-UTF-8 char boundary, start > end, out-of-bounds) are skipped.
        let utf8_body = "éé alpha";
        let bad_and_good = vec![
            PageSpan {
                number: 1,
                start: 1,
                end: 4,
            },
            PageSpan {
                number: 2,
                start: 5,
                end: 3,
            },
            PageSpan {
                number: 3,
                start: 0,
                end: utf8_body.len(),
            },
            PageSpan {
                number: 4,
                start: 99,
                end: 120,
            },
        ];
        let (valid_num, valid_slice, valid_pos) =
            matching_page_in_spans(&bad_and_good, utf8_body, &[&w1]).unwrap();
        assert_eq!(valid_num, 3);
        assert_eq!(valid_slice, utf8_body);
        assert_eq!(&valid_slice[valid_pos..valid_pos + 5], "alpha");
    }

    #[test]
    fn pdf_batch_lookup_handles_multi_hit_and_missing_pdf_page_table() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-pdf-batch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..5 {
            fs::write(docs.join(format!("report-{i}.pdf")), b"%PDF-1.4\n").unwrap();
        }
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        apply_content_scope(&database, vec![docs.clone()], false).unwrap();

        let (conn, _lease) = open_write(&database, false).unwrap();
        let mut doc_ids = Vec::new();
        for i in 0..5 {
            let pdf_path = docs.join(format!("report-{i}.pdf"));
            let id: i64 = conn
                .query_row(
                    "SELECT id FROM item WHERE path=?1",
                    [pdf_path.to_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            doc_ids.push(id);
            let p1 = format!("Cover page {i} with alpha only");
            let p2 = format!("Appendix {i} with beta only");
            let p3 = format!("Conclusion {i}: alpha and beta appear together on page three");
            let (body, pages) = build_paged_body(&[&p1, &p2, &p3], "\n");
            let normalized = crate::norm(&body);
            let extracted = Extracted { body, pages };
            save_document_with_normalized(
                &conn,
                id,
                "0:0:1:2:3:lumen-pdf:builtin-v1",
                &extracted,
                &normalized,
            )
            .unwrap();
        }
        drop((conn, _lease));

        let reader = open_read(&database).unwrap();

        // Batch helper executes exactly 2 SQLite statements (1 has_table + 1 batch SELECT).
        let (grouped, batch_queries) =
            count_queries(&reader, || pages_for_documents(&reader, &doc_ids).unwrap());
        assert_eq!(grouped.len(), 5);
        assert_eq!(batch_queries, 2);

        // Unstructured single-term search resolves page 1 for all 5 PDFs.
        let hits = crate::search(&reader, "alpha", crate::Mode::Text, 10, None).unwrap();
        assert_eq!(hits.len(), 5);
        assert!(hits.iter().all(|h| h.pdf_page == Some(1)));

        // Structured multi-word search resolves page 3 (same-page match) for all 5 PDFs.
        let multi = crate::search(&reader, "alpha beta", crate::Mode::Text, 10, None).unwrap();
        assert_eq!(multi.len(), 5);
        assert!(multi.iter().all(|h| h.pdf_page == Some(3)));
        assert!(multi.iter().all(|h| {
            h.snippet
                .as_deref()
                .is_some_and(|s| s.contains("page three"))
        }));
        drop(reader);

        // Legacy database lacking pdf_page table still returns hits with pdf_page == None.
        let (conn, _lease) = open_write(&database, false).unwrap();
        conn.execute("DROP TABLE pdf_page", []).unwrap();
        drop((conn, _lease));

        let reader = open_read(&database).unwrap();
        let (empty_grouped, missing_queries) =
            count_queries(&reader, || pages_for_documents(&reader, &doc_ids).unwrap());
        assert!(empty_grouped.is_empty());
        assert_eq!(missing_queries, 1);

        let legacy_hits =
            crate::search(&reader, "alpha beta", crate::Mode::Text, 10, None).unwrap();
        assert_eq!(legacy_hits.len(), 5);
        assert!(legacy_hits.iter().all(|h| h.pdf_page.is_none()));
        assert!(legacy_hits.iter().all(|h| h.snippet.is_some()));

        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "controlled before/after performance benchmark; run with --release -- --ignored --nocapture"]
    fn pdf_matching_benchmark_baseline_vs_optimized() {
        const DOC_COUNT: usize = 50;
        const PAGE_COUNT: usize = 200;
        const TARGET_PAGE_IDX: usize = 198; // page 199 of 200
        const TARGET_PAGE_BYTES: usize = 7_500; // 200 * 7.5 KiB ~= 1.5 MiB per document

        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-pdf-bench-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let database = root.join("index.db");

        let conn = Connection::open(&database).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS pdf_page(\
             document_id INTEGER NOT NULL, page INTEGER NOT NULL, \
             start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, \
             PRIMARY KEY(document_id, page));",
        )
        .unwrap();

        let filler_unit = "Quarterly operational metrics and archival commentary text. ";
        let filler_page = filler_unit.repeat(TARGET_PAGE_BYTES / filler_unit.len());
        let target_page = format!(
            "{}Executive Summary: QUARTERLY REVENUE milestone achieved on page 199.",
            &filler_page[..filler_page.len().saturating_sub(80)]
        );
        let mut page_refs: Vec<&str> = vec![filler_page.as_str(); PAGE_COUNT];
        page_refs[TARGET_PAGE_IDX] = target_page.as_str();
        let (template_body, template_spans) = build_paged_body(&page_refs, "\n");
        assert!(
            template_body.len() >= 1_450_000,
            "expected ~1.5 MiB body, got {}",
            template_body.len()
        );

        let mut bodies: Vec<(i64, String)> = Vec::with_capacity(DOC_COUNT);
        let tx = conn.unchecked_transaction().unwrap();
        {
            let mut stmt = tx
                .prepare("INSERT INTO pdf_page(document_id,page,start_byte,end_byte) VALUES(?1,?2,?3,?4)")
                .unwrap();
            for i in 0..DOC_COUNT {
                let doc_id = (i + 1) as i64;
                for span in &template_spans {
                    stmt.execute(params![
                        doc_id,
                        span.number,
                        span.start as u32,
                        span.end as u32
                    ])
                    .unwrap();
                }
                bodies.push((doc_id, template_body.clone()));
            }
        }
        tx.commit().unwrap();

        let query = crate::norm("Quarterly Revenue");

        // Baseline: per-hit pages() + linear crate::norm(page) + short_snippet().
        let baseline_alloc_start = crate::test_alloc::alloc_count();
        let baseline_t0 = Instant::now();
        let (baseline_out, baseline_queries) = count_queries(&conn, || {
            let mut out = Vec::with_capacity(DOC_COUNT);
            for (doc_id, body) in &bodies {
                let mut matched = None;
                for span in pages(&conn, *doc_id).unwrap() {
                    if let Some(page) = body.get(span.start..span.end) {
                        let content = crate::norm(page);
                        if content.contains(&query) {
                            matched = Some((span.number, page));
                            break;
                        }
                    }
                }
                let snippet =
                    crate::short_snippet(matched.map_or(body.as_str(), |(_, p)| p), &query);
                out.push((matched.map(|(n, _)| n), snippet));
            }
            out
        });
        let baseline_ms = baseline_t0.elapsed().as_secs_f64() * 1000.0;
        let baseline_allocs = crate::test_alloc::alloc_count() - baseline_alloc_start;

        // Post-fix: single batch pages_for_documents() + offset-driven matching + short_snippet_at().
        let opt_alloc_start = crate::test_alloc::alloc_count();
        let opt_t0 = Instant::now();
        let (opt_out, opt_queries) = count_queries(&conn, || {
            let doc_ids: Vec<i64> = bodies.iter().map(|(id, _)| *id).collect();
            let spans_by_doc = pages_for_documents(&conn, &doc_ids).unwrap();
            let mut norm_buf = String::new();
            let mut out = Vec::with_capacity(DOC_COUNT);
            for (doc_id, body) in &bodies {
                let spans = spans_by_doc.get(doc_id).map_or(&[][..], Vec::as_slice);
                if let Some((num, page, match_pos)) =
                    matching_page_in_spans_with_buf(spans, body, &[&query], &mut norm_buf)
                {
                    out.push((Some(num), crate::short_snippet_at(page, Some(match_pos))));
                } else {
                    out.push((None, crate::short_snippet(body, &query)));
                }
            }
            out
        });
        let opt_ms = opt_t0.elapsed().as_secs_f64() * 1000.0;
        let opt_allocs = crate::test_alloc::alloc_count() - opt_alloc_start;

        eprintln!(
            "PDF matching benchmark (50 hits x {:.2} MiB, match on page 199/200):\n  \
             baseline:  {:8.2} ms | {:5} SQLite queries | {:7} allocations\n  \
             optimized: {:8.2} ms | {:5} SQLite queries | {:7} allocations\n  \
             speedup:   {:8.2}x",
            template_body.len() as f64 / (1024.0 * 1024.0),
            baseline_ms,
            baseline_queries,
            baseline_allocs,
            opt_ms,
            opt_queries,
            opt_allocs,
            baseline_ms / opt_ms.max(0.001),
        );

        assert_eq!(opt_out, baseline_out);
        assert!(opt_out.iter().all(|(p, _)| *p == Some(199)));
        assert_eq!(baseline_queries, DOC_COUNT * 2);
        assert_eq!(opt_queries, 2);
        assert!(opt_allocs < baseline_allocs);

        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn threaded_pipe_transport_enforces_deadlines_and_avoids_bidirectional_deadlock() {
        use std::sync::{Arc, Condvar, Mutex};

        // Bounded in-memory pipe that faithfully reproduces finite OS pipe buffer blocking
        // (e.g. 4 KiB Windows anonymous pipe buffer) across all platforms.
        struct BoundedPipe {
            state: Mutex<BoundedPipeState>,
            not_empty: Condvar,
            not_full: Condvar,
            cap: usize,
        }
        struct BoundedPipeState {
            buf: std::collections::VecDeque<u8>,
            closed_write: bool,
            closed_read: bool,
        }
        impl BoundedPipe {
            fn pair(cap: usize) -> (PipeWriter, PipeReader) {
                let inner = Arc::new(Self {
                    state: Mutex::new(BoundedPipeState {
                        buf: std::collections::VecDeque::with_capacity(cap),
                        closed_write: false,
                        closed_read: false,
                    }),
                    not_empty: Condvar::new(),
                    not_full: Condvar::new(),
                    cap,
                });
                (PipeWriter(Arc::clone(&inner)), PipeReader(inner))
            }
        }
        struct PipeWriter(Arc<BoundedPipe>);
        struct PipeReader(Arc<BoundedPipe>);
        impl Drop for PipeWriter {
            fn drop(&mut self) {
                let mut g = self.0.state.lock().unwrap();
                g.closed_write = true;
                self.0.not_empty.notify_all();
            }
        }
        impl Drop for PipeReader {
            fn drop(&mut self) {
                let mut g = self.0.state.lock().unwrap();
                g.closed_read = true;
                self.0.not_full.notify_all();
            }
        }
        impl io::Write for PipeWriter {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                let mut g = self.0.state.lock().unwrap();
                while g.buf.len() >= self.0.cap && !g.closed_read {
                    g = self.0.not_full.wait(g).unwrap();
                }
                if g.closed_read {
                    return Err(io::Error::new(ErrorKind::BrokenPipe, "pipe reader closed"));
                }
                let avail = (self.0.cap - g.buf.len()).min(data.len());
                g.buf.extend(&data[..avail]);
                self.0.not_empty.notify_all();
                Ok(avail)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl io::Read for PipeReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let mut g = self.0.state.lock().unwrap();
                while g.buf.is_empty() && !g.closed_write {
                    g = self.0.not_empty.wait(g).unwrap();
                }
                if g.buf.is_empty() {
                    return Ok(0);
                }
                let take = g.buf.len().min(out.len());
                for slot in &mut out[..take] {
                    *slot = g.buf.pop_front().unwrap();
                }
                self.0.not_full.notify_all();
                Ok(take)
            }
        }

        // 1. Bidirectional large-frame exchange (256 KiB payload + 256 KiB response over a 4 KiB
        //    bounded pipe where worker starts streaming response BEFORE finishing reading stdin).
        //    A synchronous write_all + read would deadlock immediately here.
        let (in_w, mut in_r) = BoundedPipe::pair(4096);
        let (mut out_w, out_r) = BoundedPipe::pair(4096);
        let payload: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
        let expected_resp = payload.clone();
        let worker_thread = std::thread::spawn(move || {
            use io::{Read, Write};
            out_w.write_all(BATCH_HANDSHAKE).unwrap();
            let mut len_buf = [0_u8; 4];
            in_r.read_exact(&mut len_buf).unwrap();
            let total = u32::from_be_bytes(len_buf) as usize;
            // Write response header and interleaved chunks while draining stdin so both pipes fill!
            let mut resp_hdr = [0_u8; 5];
            resp_hdr[0] = 0;
            resp_hdr[1..5].copy_from_slice(&(total as u32).to_be_bytes());
            out_w.write_all(&resp_hdr).unwrap();
            let mut remaining = total;
            let mut buf = [0_u8; 2048];
            while remaining > 0 {
                let want = remaining.min(buf.len());
                in_r.read_exact(&mut buf[..want]).unwrap();
                out_w.write_all(&buf[..want]).unwrap();
                remaining -= want;
            }
            // Wait for graceful shutdown frame (0u32).
            let mut end_buf = [0_u8; 4];
            assert!(read_exact_or_eof(&mut in_r, &mut end_buf).unwrap());
            assert_eq!(u32::from_be_bytes(end_buf), 0);
        });
        let mut transport = ThreadedPipeTransport::spawn(in_w, out_r, 1024 * 1024).unwrap();
        assert!(
            transport
                .wait_banner(Instant::now() + Duration::from_secs(2))
                .unwrap()
        );
        let (status, got) = transport
            .exchange_frame(&payload, Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert_eq!(status, 0);
        assert_eq!(got, expected_resp);
        transport.send_shutdown();
        worker_thread.join().unwrap();

        // 2. Startup handshake timeout when worker hangs without writing banner.
        let (in_w, _hold_in_r) = BoundedPipe::pair(4096);
        let (_hold_out_w, out_r) = BoundedPipe::pair(4096);
        let t_hs = ThreadedPipeTransport::spawn(in_w, out_r, 4096).unwrap();
        let t0 = Instant::now();
        let hs_err = t_hs
            .wait_banner(Instant::now() + Duration::from_millis(80))
            .unwrap_err();
        assert!(has_io_error(&hs_err, ErrorKind::TimedOut), "{hs_err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        drop((_hold_in_r, _hold_out_w, t_hs));

        // 3. Stalled large stdin write (worker never reads stdin after handshake) must time out
        //    at deadline instead of blocking forever on full pipe buffer.
        let (in_w, hold_in_r) = BoundedPipe::pair(1024);
        let (mut out_w, out_r) = BoundedPipe::pair(1024);
        {
            use io::Write;
            out_w.write_all(BATCH_HANDSHAKE).unwrap();
        }
        let t_stall = ThreadedPipeTransport::spawn(in_w, out_r, 4096).unwrap();
        assert!(
            t_stall
                .wait_banner(Instant::now() + Duration::from_secs(1))
                .unwrap()
        );
        let big_payload = vec![0x55_u8; 64 * 1024];
        let t1 = Instant::now();
        let stall_err = t_stall
            .exchange_frame(&big_payload, Instant::now() + Duration::from_millis(80))
            .unwrap_err();
        assert!(
            has_io_error(&stall_err, ErrorKind::TimedOut),
            "expected TimedOut on stalled stdin write, got: {stall_err:#}"
        );
        assert!(t1.elapsed() < Duration::from_secs(2));
        // Simulating worker kill drops the child's pipe ends so writer/reader threads exit cleanly.
        drop((hold_in_r, out_w, t_stall));

        // 4. Stalled stdout response (worker reads request then hangs) must time out promptly.
        let (in_w, mut in_r) = BoundedPipe::pair(4096);
        let (mut out_w, out_r) = BoundedPipe::pair(4096);
        {
            use io::Write;
            out_w.write_all(BATCH_HANDSHAKE).unwrap();
        }
        let t_read_hang = ThreadedPipeTransport::spawn(in_w, out_r, 4096).unwrap();
        assert!(
            t_read_hang
                .wait_banner(Instant::now() + Duration::from_secs(1))
                .unwrap()
        );
        let drain_req = std::thread::spawn(move || {
            use io::Read;
            let mut hdr = [0_u8; 4];
            let _ = in_r.read_exact(&mut hdr);
            let n = u32::from_be_bytes(hdr) as usize;
            let mut body = vec![0_u8; n];
            let _ = in_r.read_exact(&mut body);
            in_r
        });
        let read_err = t_read_hang
            .exchange_frame(b"slow-pdf", Instant::now() + Duration::from_millis(80))
            .unwrap_err();
        assert!(
            has_io_error(&read_err, ErrorKind::TimedOut),
            "expected TimedOut on stalled stdout read, got: {read_err:#}"
        );
        let hold_r = drain_req.join().unwrap();
        drop((hold_r, out_w, t_read_hang));
    }
}
