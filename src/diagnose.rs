//! Single-path diagnostics. The selected file contributes metadata, never bytes.
use crate::{
    PdfHelperPolicy, Scope, absolute, document_stamp_sql,
    index::{
        DocumentKind, INDEX_SIDECARS, in_explicit_content_root, is_index_path,
        resident_content_availability,
    },
    open_read, read_document_stamp, saved_index_scope, semantic, with_suffix,
};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
};

#[cfg(target_os = "macos")]
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
};

#[cfg(not(target_os = "macos"))]
fn can_enumerate_dir(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink()
        || !meta.is_dir()
        || crate::platform::availability(path, &meta) == "placeholder"
    {
        return false;
    }
    let Ok(mut entries) = std::fs::read_dir(path) else {
        return false;
    };
    entries.next().is_none_or(|entry| entry.is_ok())
}

#[cfg(target_os = "macos")]
fn can_read_resident_document(path: &Path, stamp: Option<&str>) -> bool {
    crate::watch::can_read_document(path, stamp)
}

#[cfg(not(target_os = "macos"))]
fn can_read_resident_document(path: &Path, stamp: Option<&str>) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file()
        || !resident_content_availability(crate::platform::availability(path, &metadata), true)
        || !stamp.is_none_or(|expected| {
            crate::index::stamp_matches(expected, &crate::index::stamp(&metadata))
        })
    {
        return false;
    }
    crate::index::check_document_access(path, &metadata).unwrap_or(false)
}

fn validate_hit_input(path: &Path, kind: &str, availability: &str) -> Option<PathBuf> {
    if path.as_os_str().is_empty()
        || !path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || !matches!(kind, "file" | "directory")
        || !matches!(
            availability,
            "local" | "provider_metadata_only" | "placeholder"
        )
    {
        return None;
    }
    absolute(path).ok()
}

fn symlink_target_excluded(target: &Path, directory: bool, scope: &Scope) -> bool {
    scope
        .deny
        .iter()
        .any(|rule| crate::platform::denied_by(target, rule))
        || scope.is_sensitive_excluded(target)
        || scope.is_traversal_ancestor(target)
        || scope
            .filename_filter
            .excludes(target, directory, &scope.roots)
}

fn verify_live_entry(
    paths: &mut MetadataBatch,
    path: &Path,
    kind: &str,
    availability: &str,
    scope: &Scope,
) -> Option<Selected> {
    let file = paths.selected_metadata(path, kind == "directory").ok()?;
    // Require the same path spelling, so a replacement or alias cannot
    // direct the action at a different entry allowed by the filesystem.
    if file.path != path || file.availability != availability {
        return None;
    }
    if file
        .symlink_target
        .as_deref()
        .is_some_and(|target| symlink_target_excluded(target, kind == "directory", scope))
    {
        return None;
    }
    Some(file)
}

fn stamp_matches_live(file: &Selected, stamp: &str) -> bool {
    file.stamp
        .as_deref()
        .is_some_and(|live| crate::index::stamp_matches(stamp, live))
}

/// Guard the startup snapshot against out-of-band access changes, including
/// privacy-policy revocation which may not produce any filesystem event.
pub fn verify_cached_access(hits: &mut Vec<crate::Hit>) {
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        hits.clear();
        return;
    };
    let mut paths = MetadataBatch::default();
    let default_scope = Scope::default();
    hits.retain(|hit| {
        let Some(path) = validate_hit_input(Path::new(&hit.path), &hit.kind, &hit.availability)
        else {
            return false;
        };
        let Some(parent) = path.parent() else {
            return false;
        };
        let Some(live) = verify_live_entry(
            &mut paths,
            &path,
            &hit.kind,
            &hit.availability,
            &default_scope,
        ) else {
            return false;
        };
        if !paths.can_enumerate_ancestors(parent) {
            return false;
        }
        if hit.kind == "directory"
            && live.symlink_target.is_none()
            && live.availability != "placeholder"
            && !paths.can_enumerate_ancestors(&path)
        {
            return false;
        }
        if hit.snippet.is_some() || hit.document_stamp.is_some() {
            return hit.document_stamp.as_deref().is_some_and(|expected| {
                hit.kind == "file"
                    && resident_content_availability(live.availability, true)
                    && stamp_matches_live(&live, expected)
                    && can_read_resident_document(&path, Some(expected))
            });
        }
        true
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Indexed,
    NotIndexed,
    Stale,
    Unverified,
    IndexUnavailable,
    ScopeUnknown,
    Excluded,
    OutsideScope,
    Missing,
    Unreadable,
    Symlink,
    NotFile,
    CloudAncestor,
    CloudNameOnly,
    TextDisabled,
    OutsideContentScope,
    Unsupported,
    PdfHelperUnconfigured,
    PendingGemma,
    GemmaLimited,
    GemmaSkipped,
    Unknown,
}

#[derive(Serialize)]
pub struct Diagnosis {
    pub name: Reason,
    pub text: Reason,
    pub semantic: Reason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<&'static str>,
}

impl Diagnosis {
    fn blocked(reason: Reason) -> Self {
        Self {
            name: reason,
            text: reason,
            semantic: reason,
            availability: None,
        }
    }
}

#[derive(Clone, Copy)]
enum SemanticTarget<'a> {
    Gemma,
    Model(&'a str, usize),
    PendingOnly,
}

fn resolve_target_path(path: &Path) -> Result<PathBuf, Reason> {
    // A lexical '..' can refer somewhere else when its preceding component is
    // a symlink. Do not reinterpret such a path as the selected file.
    if path.as_os_str().is_empty() || path.components().any(|c| c == Component::ParentDir) {
        return Err(Reason::Unknown);
    }
    let abs = absolute(path).map_err(|_| Reason::Unknown)?;
    Ok(crate::platform::filesystem_spelling(&abs))
}

fn resolve_database_path(database: &Path) -> Result<PathBuf, Reason> {
    let abs = absolute(database).map_err(|_| Reason::IndexUnavailable)?;
    Ok(crate::platform::filesystem_spelling(&abs))
}

pub fn diagnose(database: &Path, path: &Path) -> Diagnosis {
    diagnose_for_target(database, path, SemanticTarget::Gemma)
}

pub fn diagnose_with_model(database: &Path, path: &Path, model_id: &str, dims: usize) -> Diagnosis {
    diagnose_for_target(database, path, SemanticTarget::Model(model_id, dims))
}

fn diagnose_for_target(database: &Path, path: &Path, target: SemanticTarget<'_>) -> Diagnosis {
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        return Diagnosis::blocked(Reason::Unknown);
    };
    let Ok(path) = resolve_target_path(path) else {
        return Diagnosis::blocked(Reason::Unknown);
    };
    if crate::external::is_external(&path) {
        return crate::external::diagnose(database, &path)
            .unwrap_or_else(|| Diagnosis::blocked(Reason::IndexUnavailable));
    }
    diagnose_resolved_catalog(database, &path, target)
}

pub fn diagnose_local_openai(
    database: &Path,
    path: &Path,
    config: &crate::LocalOpenAiConfig,
) -> anyhow::Result<Diagnosis> {
    // Validate loopback boundary and model name before touching the catalog.
    let worker = crate::local_openai::LocalOpenAiWorker::new(config)?;
    anyhow::ensure!(
        !worker.model().is_empty(),
        "local OpenAI embedding model must not be empty"
    );
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        return Ok(Diagnosis::blocked(Reason::Unknown));
    };
    let Ok(path) = resolve_target_path(path) else {
        return Ok(Diagnosis::blocked(Reason::Unknown));
    };
    if crate::external::is_external(&path) {
        return Ok(crate::external::diagnose(database, &path)
            .unwrap_or_else(|| Diagnosis::blocked(Reason::IndexUnavailable)));
    }
    let Ok(database) = resolve_database_path(database) else {
        return Ok(Diagnosis::blocked(Reason::IndexUnavailable));
    };
    let Ok(conn) = open_read(&database) else {
        return Ok(Diagnosis::blocked(Reason::IndexUnavailable));
    };
    let Ok(snapshot) = conn.unchecked_transaction() else {
        return Ok(Diagnosis::blocked(Reason::IndexUnavailable));
    };
    let resolved = semantic::resolve_local_openai_target(&snapshot, config)?;
    let target = match resolved.as_ref() {
        Some((model_id, dims)) => SemanticTarget::Model(model_id, *dims),
        None => SemanticTarget::PendingOnly,
    };
    Ok(inspect_with_target(&snapshot, &database, &path, target))
}

pub(super) fn diagnose_catalog(database: &Path, path: &Path) -> Diagnosis {
    diagnose_catalog_with_target(database, path, SemanticTarget::Gemma)
}

fn diagnose_catalog_with_target(
    database: &Path,
    path: &Path,
    target: SemanticTarget<'_>,
) -> Diagnosis {
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        return Diagnosis::blocked(Reason::Unknown);
    };
    let Ok(path) = resolve_target_path(path) else {
        return Diagnosis::blocked(Reason::Unknown);
    };
    diagnose_resolved_catalog(database, &path, target)
}

fn diagnose_resolved_catalog(
    database: &Path,
    path: &Path,
    target: SemanticTarget<'_>,
) -> Diagnosis {
    let Ok(database) = resolve_database_path(database) else {
        return Diagnosis::blocked(Reason::IndexUnavailable);
    };
    let Ok(conn) = open_read(&database) else {
        return Diagnosis::blocked(Reason::IndexUnavailable);
    };
    let Ok(snapshot) = conn.unchecked_transaction() else {
        return Diagnosis::blocked(Reason::IndexUnavailable);
    };
    inspect_with_target(&snapshot, &database, path, target)
}

/// Check one previously presented hit against the committed catalog and the
/// current filesystem. The lookup uses the exact saved path and reads no bytes.
pub fn validate_hit(
    database: &Path,
    path: &Path,
    kind: &str,
    availability: &str,
    stamp: Option<&str>,
    matched_by: Option<&str>,
) -> bool {
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        return false;
    };
    if crate::external::is_external(path) {
        let Some(path) = path.to_str() else {
            return false;
        };
        let mut visible = [false];
        crate::external::validate_batch(
            database,
            &[(path, kind, availability, stamp, matched_by)],
            &mut visible,
            &mut MetadataBatch::default(),
        );
        return visible[0];
    }
    validate_catalog_hit(database, path, kind, availability, stamp, matched_by)
}

fn validate_catalog_hit(
    database: &Path,
    path: &Path,
    kind: &str,
    availability: &str,
    stamp: Option<&str>,
    matched_by: Option<&str>,
) -> bool {
    let result = (|| -> crate::Result<bool> {
        let database = crate::platform::filesystem_spelling(&absolute(database)?);
        let conn = open_read(&database)?;
        read_snapshot(&conn, |snapshot| {
            Ok(
                CatalogValidator::new(snapshot, &database).is_some_and(|validator| {
                    validator.check(
                        &mut MetadataBatch::default(),
                        path,
                        kind,
                        availability,
                        stamp,
                        matched_by,
                    )
                }),
            )
        })
    })();
    result.unwrap_or(false)
}

pub(super) type HitInput<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, Option<&'a str>);

/// Validate an ordered batch using the session's existing catalog connection.
/// The metadata checks never read the selected files' contents.
pub(super) fn validate_session_hits(
    conn: &Connection,
    database: &Path,
    hits: &[HitInput<'_>],
) -> Vec<bool> {
    let mut visible = vec![false; hits.len()];
    #[cfg(target_os = "macos")]
    let Ok(_io) = crate::platform::NoMaterialization::enter() else {
        return visible;
    };
    let mut paths = MetadataBatch::default();
    let _ = read_snapshot(conn, |snapshot| {
        if let Some(validator) = CatalogValidator::new(snapshot, database) {
            for (&(path, kind, availability, stamp, matched_by), visible) in
                hits.iter().zip(&mut visible)
            {
                let path = Path::new(path);
                if !crate::external::is_external(path) {
                    *visible =
                        validator.check(&mut paths, path, kind, availability, stamp, matched_by);
                }
            }
        }
        Ok(())
    });
    crate::external::validate_batch(database, hits, &mut visible, &mut paths);
    visible
}

/// Use one WAL snapshot for the version check, scope rules, and hit reads.
/// A caller's transaction (including an already pinned snapshot) stays open.
pub(super) fn read_snapshot<T>(
    conn: &Connection,
    read: impl FnOnce(&Connection) -> crate::Result<T>,
) -> crate::Result<T> {
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let snapshot = tx.as_deref().unwrap_or(conn);
    // BEGIN is deferred: take a real read of main before any cache lookup so
    // PRAGMA data_version describes the WAL snapshot pinned by this SELECT.
    snapshot
        .prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")?
        .exists([])?;
    read(snapshot)
}

#[cfg(test)]
pub(super) mod snapshot_tests {
    use rusqlite::{Connection, ffi};
    use std::{cell::RefCell, path::Path};

    thread_local! {
        static WRITER: RefCell<Option<Connection>> = const { RefCell::new(None) };
    }

    // Commit between statements of the actual search, without sleeps or a
    // search-side hook. SQLite calls this on the reader's thread, but the
    // writes use a separate connection to an unrelated table.
    pub fn start_benign_writes(reader: &Connection, database: &Path) {
        let writer = Connection::open(database).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE benign_writes(n INTEGER); INSERT INTO benign_writes VALUES (0)",
            )
            .unwrap();
        WRITER.with_borrow_mut(|slot| assert!(slot.replace(writer).is_none()));
        unsafe {
            ffi::sqlite3_trace_v2(
                reader.handle(),
                ffi::SQLITE_TRACE_PROFILE,
                Some(after_read),
                std::ptr::null_mut(),
            );
        }
    }

    unsafe extern "C" fn after_read(
        _: std::ffi::c_uint,
        _: *mut std::ffi::c_void,
        stmt: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
    ) -> std::ffi::c_int {
        // PROFILE provides a live statement on the registered reader. Only
        // interleave writes while that connection holds a read transaction.
        let db = unsafe { ffi::sqlite3_db_handle(stmt.cast()) };
        if unsafe { ffi::sqlite3_txn_state(db, c"main".as_ptr()) } == ffi::SQLITE_TXN_READ {
            WRITER.with_borrow(|writer| {
                if let Some(writer) = writer {
                    let _ = writer.execute("UPDATE benign_writes SET n=n+1", []);
                }
            });
        }
        0
    }

    pub fn stop_benign_writes(reader: &Connection) -> i64 {
        unsafe { ffi::sqlite3_trace_v2(reader.handle(), 0, None, std::ptr::null_mut()) };
        let writer = WRITER.with_borrow_mut(|slot| slot.take().unwrap());
        writer
            .query_row("SELECT n FROM benign_writes", [], |r| r.get(0))
            .unwrap()
    }
}

pub(super) struct CatalogValidator<'a> {
    conn: &'a Connection,
    scope: Scope,
    database: &'a Path,
    sidecars: [PathBuf; INDEX_SIDECARS.len()],
}

impl<'a> CatalogValidator<'a> {
    pub(super) fn new(conn: &'a Connection, database: &'a Path) -> Option<Self> {
        Some(Self {
            conn,
            scope: saved_index_scope(conn).ok()??,
            database,
            sidecars: INDEX_SIDECARS.map(|suffix| with_suffix(database, suffix)),
        })
    }

    pub(super) fn check(
        &self,
        paths: &mut MetadataBatch,
        path: &Path,
        kind: &str,
        availability: &str,
        stamp: Option<&str>,
        matched_by: Option<&str>,
    ) -> bool {
        self.check_row(paths, path, kind, availability, stamp, matched_by)
            .unwrap_or(false)
    }

    fn check_row(
        &self,
        paths: &mut MetadataBatch,
        path: &Path,
        kind: &str,
        availability: &str,
        stamp: Option<&str>,
        matched_by: Option<&str>,
    ) -> crate::Result<bool> {
        let Self {
            conn,
            scope,
            database,
            sidecars,
        } = self;
        let Some(path) = validate_hit_input(path, kind, availability) else {
            return Ok(false);
        };
        if !scope.roots.iter().any(|root| path.starts_with(root))
            || !scope.allows(&path)
            || scope.is_traversal_ancestor(&path)
            || is_index_path(&path, database, sidecars)
        {
            return Ok(false);
        }
        let Some(text) = path.to_str() else {
            return Ok(false);
        };
        let id: Option<i64> = conn
            .prepare_cached(
                "SELECT id FROM item WHERE path=?1 AND kind=?2 AND availability=?3
             AND availability<>'unverified'",
            )?
            .query_row([text, kind, availability], |row| row.get(0))
            .optional()?;
        let Some(id) = id else {
            return Ok(false);
        };
        let Some(file) = verify_live_entry(paths, &path, kind, availability, scope) else {
            return Ok(false);
        };
        let Some(stamp) = stamp else {
            return Ok(true);
        };
        if !stamp_matches_live(&file, stamp) {
            return Ok(false);
        }
        if matched_by == Some("image_embedding") {
            return Ok(kind == "file" && crate::image_search::stored_match(conn, id, &path, stamp)?);
        }
        // OCR and image embeddings share the live stamp. Even if only one
        // remains, an untyped cached image hit could have come from the other.
        let image = DocumentKind::for_path(&path) == Some(DocumentKind::Image);
        let explicit = in_explicit_content_root(scope, &path);
        if !scope.documents
            || (image && (!scope.image_ocr || matched_by.is_none()))
            || (scope.content_roots.is_some() && !explicit)
            || !resident_content_availability(file.availability, explicit)
        {
            return Ok(false);
        }
        let (column, join) = document_stamp_sql(conn)?;
        let stored = conn
            .query_row(
                &format!("SELECT {column} AS document_stamp FROM document d {join} WHERE d.id=?1"),
                [id],
                read_document_stamp,
            )
            .optional()?
            .flatten();
        Ok(stored
            .as_deref()
            .is_some_and(|stored| crate::index::stamp_matches(stored, stamp)))
    }
}

fn inspect_with_target(
    conn: &Connection,
    database: &Path,
    path: &Path,
    target: SemanticTarget<'_>,
) -> Diagnosis {
    let Ok(Some(scope)) = saved_index_scope(conn) else {
        return Diagnosis::blocked(Reason::ScopeUnknown);
    };
    let sidecars = INDEX_SIDECARS.map(|suffix| with_suffix(database, suffix));
    let ruled_out = |path: &Path| {
        if scope.excludes(path)
            || scope
                .filename_filter
                .excludes_folder(path, false, &scope.roots)
            || crate::filter_policy::has_cachedir_tag_ancestor(path, &scope.roots)
            || is_index_path(path, database, &sidecars)
        {
            Some(Reason::Excluded)
        } else if !scope.roots.iter().any(|root| path.starts_with(root))
            || (!scope.allow.is_empty() && !scope.allow.iter().any(|allow| path.starts_with(allow)))
        {
            Some(Reason::OutsideScope)
        } else {
            None
        }
    };
    if let Some(reason) = ruled_out(path) {
        return Diagnosis::blocked(reason);
    }
    let file = match selected_metadata(path, false) {
        Ok(file) => file,
        Err(reason) => return Diagnosis::blocked(reason),
    };
    if let Some(reason) = ruled_out(&file.path) {
        return Diagnosis::blocked(reason);
    }
    if scope
        .filename_filter
        .excludes(&file.path, false, &scope.roots)
    {
        return Diagnosis::blocked(Reason::Excluded);
    }
    if file
        .symlink_target
        .as_deref()
        .is_some_and(|target| symlink_target_excluded(target, false, &scope))
    {
        return Diagnosis::blocked(Reason::Excluded);
    }
    inspect_file_with_target(conn, &scope, &file, target)
}

#[cfg(all(test, target_os = "macos"))]
fn inspect_file(conn: &Connection, scope: &Scope, file: &Selected) -> Diagnosis {
    inspect_file_with_target(conn, scope, file, SemanticTarget::Gemma)
}

fn inspect_file_with_target(
    conn: &Connection,
    scope: &Scope,
    file: &Selected,
    target: SemanticTarget<'_>,
) -> Diagnosis {
    let Some(path) = file.path.to_str() else {
        return Diagnosis::blocked(Reason::Unsupported);
    };
    let item = conn
        .query_row(
            "SELECT id,kind,availability FROM item WHERE path=?1",
            [path],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional();
    let Ok(item) = item else {
        return Diagnosis::blocked(Reason::Unknown);
    };
    let name = match item.as_ref() {
        // Placeholder entries are checked by stat alone without opening an fd.
        // A missing exact cache row cannot disambiguate an alternate spelling.
        None if file.availability == "placeholder" => Reason::Unknown,
        None => Reason::NotIndexed,
        Some((_, _, availability)) if availability == "unverified" => Reason::Unverified,
        Some((_, kind, _)) if kind != "file" => Reason::Stale,
        Some(_) => Reason::Indexed,
    };
    let id = item.map(|row| row.0);
    let text = text_state(conn, scope, file, name, id);
    let semantic = match (text, id) {
        (Reason::Indexed, Some(id)) => match target {
            SemanticTarget::Gemma => semantic::diagnose_gemma(conn, id).unwrap_or(Reason::Unknown),
            SemanticTarget::Model(model_id, dims) => {
                semantic::diagnose_model(conn, id, model_id, dims).unwrap_or(Reason::Unknown)
            }
            SemanticTarget::PendingOnly => Reason::PendingGemma,
        },
        _ => text,
    };
    Diagnosis {
        name,
        text,
        semantic,
        availability: Some(file.availability),
    }
}

fn text_state(
    conn: &Connection,
    scope: &Scope,
    file: &Selected,
    name: Reason,
    id: Option<i64>,
) -> Reason {
    let explicit = in_explicit_content_root(scope, &file.path);
    if !resident_content_availability(file.availability, scope.documents && explicit) {
        return Reason::CloudNameOnly;
    }
    if file.symlink_target.is_some() {
        return Reason::Symlink;
    }
    if !scope.documents {
        return Reason::TextDisabled;
    }
    if scope.content_roots.is_some() && !explicit {
        return Reason::OutsideContentScope;
    }
    let Some(kind) = DocumentKind::for_path(&file.path) else {
        return Reason::Unsupported;
    };
    match kind {
        DocumentKind::Image if !scope.image_ocr => return Reason::Unsupported,
        DocumentKind::Pdf
            if scope.pdf_helper.is_none()
                && scope.pdf_helper_policy != Some(PdfHelperPolicy::Bundled) =>
        {
            return Reason::PdfHelperUnconfigured;
        }
        DocumentKind::Text
        | DocumentKind::Docx
        | DocumentKind::Xlsx
        | DocumentKind::Pptx
        | DocumentKind::LegacyDoc
        | DocumentKind::LegacyXls
        | DocumentKind::LegacyPpt
        | DocumentKind::Rtf
        | DocumentKind::Subtitle
        | DocumentKind::Pdf
        | DocumentKind::Image => {}
    }
    if name != Reason::Indexed {
        return name;
    }
    let Some(id) = id else {
        return Reason::Unknown;
    };
    let Ok((stamp, join)) = document_stamp_sql(conn) else {
        return Reason::Unknown;
    };
    match conn
        .query_row(
            &format!("SELECT {stamp} AS document_stamp FROM document d {join} WHERE d.id=?1"),
            [id],
            read_document_stamp,
        )
        .optional()
    {
        Ok(None) => Reason::NotIndexed,
        Ok(Some(Some(stamp)))
            if file
                .stamp
                .as_deref()
                .is_some_and(|live| crate::index::stamp_matches(&stamp, live)) =>
        {
            Reason::Indexed
        }
        Ok(Some(Some(_))) => Reason::Stale,
        _ => Reason::Unknown,
    }
}

struct Selected {
    path: PathBuf,
    availability: &'static str,
    stamp: Option<String>,
    symlink_target: Option<PathBuf>,
}

pub(crate) fn local_stamp(path: &Path, directory: bool) -> Option<String> {
    #[cfg(target_os = "macos")]
    let _io = crate::platform::NoMaterialization::enter().ok()?;
    let file = selected_metadata(path, directory).ok()?;
    if file.path != path
        || file.symlink_target.is_some()
        || !matches!(file.availability, "local" | "provider_metadata_only")
    {
        return None;
    }
    file.stamp
}

fn selected_metadata(path: &Path, directory_hit: bool) -> Result<Selected, Reason> {
    MetadataBatch::default().selected_metadata(path, directory_hit)
}

/// Keep verified parent descriptors and failures for this request only.
/// Each selected leaf is still checked live.
#[derive(Default)]
pub(super) struct MetadataBatch {
    #[cfg(target_os = "macos")]
    directories: HashMap<PathBuf, Result<File, Reason>>,
    #[cfg(not(target_os = "macos"))]
    directories: HashMap<PathBuf, Result<(), Reason>>,
    enumerable: HashMap<PathBuf, bool>,
}

impl MetadataBatch {
    fn can_enumerate_ancestors(&mut self, dir: &Path) -> bool {
        if let Some(&ok) = self.enumerable.get(dir) {
            return ok;
        }
        let parent_ok = dir
            .parent()
            .is_none_or(|parent| self.can_enumerate_ancestors(parent));
        let ok = parent_ok && self.check_enumerable_dir(dir);
        self.enumerable.insert(dir.into(), ok);
        ok
    }
}

#[cfg(not(target_os = "macos"))]
fn io_reason_portable(error: std::io::Error) -> Reason {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Reason::Missing,
        std::io::ErrorKind::PermissionDenied => Reason::Unreadable,
        _ => Reason::Unknown,
    }
}

#[cfg(not(target_os = "macos"))]
impl MetadataBatch {
    fn ensure_directory(&mut self, dir: &Path) -> Result<(), Reason> {
        if let Some(&cached) = self.directories.get(dir) {
            return cached;
        }
        let result = (|| {
            if let Some(parent) = dir.parent()
                && !parent.as_os_str().is_empty()
            {
                self.ensure_directory(parent)?;
            }
            let meta = std::fs::symlink_metadata(dir).map_err(io_reason_portable)?;
            if meta.file_type().is_symlink() {
                return Err(Reason::Symlink);
            }
            if !meta.is_dir() {
                return Err(Reason::Missing);
            }
            if crate::platform::availability(dir, &meta) == "placeholder" {
                return Err(Reason::CloudAncestor);
            }
            Ok(())
        })();
        self.directories.insert(dir.into(), result);
        result
    }

    fn check_enumerable_dir(&mut self, dir: &Path) -> bool {
        self.ensure_directory(dir).is_ok() && can_enumerate_dir(dir)
    }

    fn selected_metadata(&mut self, path: &Path, directory: bool) -> Result<Selected, Reason> {
        if path.as_os_str().is_empty() || path.components().any(|c| c == Component::ParentDir) {
            return Err(Reason::Unknown);
        }
        let parent = path.parent().ok_or(Reason::NotFile)?;
        self.ensure_directory(parent)?;
        let meta = std::fs::symlink_metadata(path).map_err(io_reason_portable)?;
        if meta.file_type().is_symlink() {
            let Some(resolved) = crate::index::resolve_one_level_symlink(path) else {
                return Err(Reason::Symlink);
            };
            if resolved.metadata.is_dir() != directory {
                return Err(Reason::NotFile);
            }
            let link_availability = crate::platform::availability(path, &meta);
            let availability = crate::index::symlink_availability(link_availability, &resolved);
            let abs_path = absolute(path).map_err(|_| Reason::Unknown)?;
            return Ok(Selected {
                path: abs_path,
                availability,
                stamp: None,
                symlink_target: Some(resolved.target),
            });
        }
        if directory {
            if !meta.is_dir() {
                return Err(Reason::NotFile);
            }
        } else if !meta.is_file() {
            return Err(Reason::NotFile);
        }
        let availability = crate::platform::availability(path, &meta);
        let abs_path = absolute(path).map_err(|_| Reason::Unknown)?;
        let stamp = (availability != "placeholder").then(|| crate::index::stamp(&meta));
        Ok(Selected {
            path: abs_path,
            availability,
            stamp,
            symlink_target: None,
        })
    }
}

#[cfg(target_os = "macos")]
fn metadata_availability(path: &Path, flags: u32, leaf: bool) -> Result<&'static str, Reason> {
    let dataless = crate::platform::dataless_flags(flags);
    if dataless && !leaf {
        return Err(Reason::CloudAncestor);
    }
    Ok(crate::platform::classify(path, dataless))
}

#[cfg(target_os = "macos")]
const METADATA_ONLY: i32 =
    libc::O_EVTONLY | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_CLOEXEC;

#[cfg(target_os = "macos")]
fn io_reason(error: io::Error) -> Reason {
    match error.raw_os_error() {
        Some(libc::ENOENT | libc::ENOTDIR) => Reason::Missing,
        Some(libc::EACCES | libc::EPERM) => Reason::Unreadable,
        Some(libc::ELOOP) => Reason::Symlink,
        _ => Reason::Unknown,
    }
}

#[cfg(target_os = "macos")]
impl MetadataBatch {
    fn directory(&mut self, path: &Path) -> Result<&File, Reason> {
        if !self.directories.contains_key(path) {
            let opened = self.open_directory(path);
            self.directories.insert(path.into(), opened);
        }
        self.directories[path].as_ref().map_err(|&reason| reason)
    }

    fn open_directory(&mut self, path: &Path) -> Result<File, Reason> {
        if path == Path::new("/") {
            return OpenOptions::new()
                .read(true)
                .custom_flags(METADATA_ONLY | libc::O_DIRECTORY)
                .open(path)
                .map_err(io_reason);
        }
        let parent = self.directory(path.parent().ok_or(Reason::Unknown)?)?;
        let (name, raw) = stat_component(parent, path)?;
        let file_type = raw.st_mode & libc::S_IFMT;
        if file_type == libc::S_IFLNK {
            return Err(Reason::Symlink);
        }
        if file_type != libc::S_IFDIR {
            return Err(Reason::Missing);
        }
        metadata_availability(path, raw.st_flags, false)?;
        let (file, metadata) = open_component(parent, &name, &raw, true)?;
        if crate::platform::availability(path, &metadata) == "placeholder" {
            return Err(Reason::CloudAncestor);
        }
        Ok(file)
    }

    fn selected_metadata(&mut self, path: &Path, directory: bool) -> Result<Selected, Reason> {
        use crate::platform::descriptor_path;
        let parent = self.directory(path.parent().ok_or(Reason::NotFile)?)?;
        let (name, raw) = stat_component(parent, path)?;
        let file_type = raw.st_mode & libc::S_IFMT;
        if file_type == libc::S_IFLNK {
            return selected_symlink_metadata(parent, &name, &raw, directory);
        }
        let expected = if directory {
            libc::S_IFDIR
        } else {
            libc::S_IFREG
        };
        if file_type != expected {
            return Err(Reason::NotFile);
        }
        let availability = metadata_availability(path, raw.st_flags, true)?;
        if availability == "placeholder" {
            // Do not open cloud-only leaves, even for events merely to get their spelling.
            let path = descriptor_path(parent)
                .ok_or(Reason::Unknown)?
                .join(path.file_name().ok_or(Reason::NotFile)?);
            return Ok(Selected {
                path,
                availability,
                stamp: None,
                symlink_target: None,
            });
        }
        let (file, metadata) = open_component(parent, &name, &raw, directory)?;
        let path = descriptor_path(&file).ok_or(Reason::Unknown)?;
        let availability = crate::platform::availability(&path, &metadata);
        Ok(Selected {
            path,
            availability,
            stamp: (availability != "placeholder").then(|| crate::index::stamp(&metadata)),
            symlink_target: None,
        })
    }

    fn check_enumerable_dir(&mut self, dir: &Path) -> bool {
        let Some(parent_path) = dir.parent() else {
            return crate::watch::can_enumerate(dir);
        };
        let Ok(expected) = self
            .directory(dir)
            .and_then(|file| file.metadata().map_err(io_reason))
        else {
            return false;
        };
        let Ok(parent) = self.directory(parent_path) else {
            return false;
        };
        let Some(name) = dir
            .file_name()
            .and_then(|n| CString::new(n.as_bytes()).ok())
        else {
            return false;
        };
        let flags = libc::O_RDONLY
            | libc::O_DIRECTORY
            | libc::O_NOFOLLOW_ANY
            | libc::O_NONBLOCK
            | libc::O_CLOEXEC;
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return false;
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let Ok(meta) = file.metadata() else {
            return false;
        };
        if !meta.is_dir()
            || meta.dev() != expected.dev()
            || meta.ino() != expected.ino()
            || crate::platform::availability(dir, &meta) == "placeholder"
        {
            return false;
        }
        is_readable_dir(file)
    }
}

#[cfg(target_os = "macos")]
fn is_readable_dir(file: File) -> bool {
    let fd = file.into_raw_fd();
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        unsafe { libc::close(fd) };
        return false;
    }
    unsafe {
        *libc::__error() = 0;
        let entry = libc::readdir(dir);
        let error = *libc::__error();
        libc::closedir(dir);
        !(entry.is_null() && error != 0)
    }
}

#[cfg(target_os = "macos")]
fn readlink_component(parent: &File, name: &CString) -> Result<PathBuf, Reason> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let mut buf = vec![0u8; libc::PATH_MAX as usize + 1];
    loop {
        let n = unsafe {
            libc::readlinkat(
                parent.as_raw_fd(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        if n < 0 {
            return Err(io_reason(io::Error::last_os_error()));
        }
        let n = n as usize;
        if n < buf.len() {
            buf.truncate(n);
            return Ok(PathBuf::from(OsString::from_vec(buf)));
        }
        if buf.len() >= 64 * 1024 {
            return Err(Reason::Unknown);
        }
        buf.resize(buf.len() * 2, 0);
    }
}

#[cfg(target_os = "macos")]
fn selected_symlink_metadata(
    parent: &File,
    name: &CString,
    raw: &libc::stat,
    directory: bool,
) -> Result<Selected, Reason> {
    use crate::platform::descriptor_path;
    let flags = libc::O_SYMLINK | libc::O_EVTONLY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io_reason(io::Error::last_os_error()));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(io_reason)?;
    if !metadata.file_type().is_symlink() {
        return Err(Reason::Unknown);
    }
    if metadata.dev() != raw.st_dev as u64 || metadata.ino() != raw.st_ino {
        return Err(Reason::Unknown);
    }
    let raw_target = readlink_component(parent, name)?;
    // Re-stat via parent fd after readlinkat so a symlink swap cannot read
    // a replacement link's target.
    let mut after = MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            after.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io_reason(io::Error::last_os_error()));
    }
    let after = unsafe { after.assume_init() };
    if (after.st_mode & libc::S_IFMT) != libc::S_IFLNK
        || after.st_dev != raw.st_dev
        || after.st_ino != raw.st_ino
    {
        return Err(Reason::Unknown);
    }
    let canonical = descriptor_path(&file).ok_or(Reason::Unknown)?;
    let Some(resolved) = crate::index::resolve_symlink_target(&canonical, &raw_target) else {
        return Err(Reason::Symlink);
    };
    if resolved.metadata.is_dir() != directory {
        return Err(Reason::NotFile);
    }
    let link_availability =
        crate::platform::classify(&canonical, crate::platform::dataless_flags(raw.st_flags));
    let availability = crate::index::symlink_availability(link_availability, &resolved);
    Ok(Selected {
        path: canonical,
        availability,
        stamp: None,
        symlink_target: Some(resolved.target),
    })
}

#[cfg(target_os = "macos")]
fn stat_component(directory: &File, path: &Path) -> Result<(CString, libc::stat), Reason> {
    let name = path.file_name().ok_or(Reason::NotFile)?;
    let name = CString::new(name.as_bytes()).map_err(|_| Reason::Unknown)?;
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    // The parent is an already validated descriptor. lstat the one named
    // component so even special files are rejected before opening an fd.
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            name.as_ptr(),
            raw.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io_reason(io::Error::last_os_error()));
    }
    let raw = unsafe { raw.assume_init() };
    Ok((name, raw))
}

#[cfg(target_os = "macos")]
fn open_component(
    directory: &File,
    name: &CString,
    raw: &libc::stat,
    is_directory: bool,
) -> Result<(File, std::fs::Metadata), Reason> {
    let flags = METADATA_ONLY | if is_directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io_reason(io::Error::last_os_error()));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(io_reason)?;
    if metadata.file_type().is_symlink() {
        return Err(Reason::Symlink);
    }
    if metadata.dev() != raw.st_dev as u64 || metadata.ino() != raw.st_ino {
        return Err(Reason::Unknown);
    }
    Ok((file, metadata))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn catalog_validation_survives_concurrent_benign_commits() {
        let root = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-diagnose-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let path = root.join("docs/file.txt");
        std::fs::write(&path, "document").unwrap();
        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![root.join("docs")],
                ..Scope::default()
            },
        )
        .unwrap();
        let reader = open_read(&database).unwrap();
        let writer = Connection::open(&database).unwrap();
        let validate = |snapshot: &Connection| {
            CatalogValidator::new(snapshot, &database).unwrap().check(
                &mut MetadataBatch::default(),
                &path,
                "file",
                "local",
                None,
                None,
            )
        };
        let transaction = reader.unchecked_transaction().unwrap();
        let result = read_snapshot(&transaction, |snapshot| {
            assert!(validate(snapshot));
            for _ in 0..8 {
                writer.execute("UPDATE item SET display=display || 'x'", [])?;
                assert!(validate(snapshot));
            }
            Ok(true)
        })
        .unwrap();
        assert!(result);
        assert!(!reader.is_autocommit());
        transaction.commit().unwrap();
        assert!(validate_catalog_hit(
            &database, &path, "file", "local", None, None
        ));
        drop(reader);
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_reuses_verified_parents_but_checks_each_leaf_and_drops_the_cache() {
        use std::{fs, os::unix::fs::symlink};

        let _io = crate::platform::NoMaterialization::enter().unwrap();
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-parent-cache-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let parent = root.join("docs");
        let first = parent.join("first.txt");
        let second = parent.join("second.txt");
        let nested = parent.join("subdir/third.txt");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        for path in [&first, &second, &nested] {
            fs::write(path, "fixture").unwrap();
        }

        let mut batch = MetadataBatch::default();
        assert_eq!(batch.selected_metadata(&first, false).unwrap().path, first);
        let cached_fd = batch.directories[&parent].as_ref().unwrap().as_raw_fd();
        let prefixes = batch.directories.len();
        assert_eq!(
            batch.selected_metadata(&second, false).unwrap().path,
            second
        );
        assert_eq!(batch.directories.len(), prefixes);
        assert_eq!(
            batch.selected_metadata(&nested, false).unwrap().path,
            nested
        );
        assert_eq!(batch.directories.len(), prefixes + 1);
        assert_eq!(
            batch.directories[&parent].as_ref().unwrap().as_raw_fd(),
            cached_fd
        );

        fs::remove_file(&second).unwrap();
        symlink(&first, &second).unwrap();
        let linked = batch.selected_metadata(&second, false).unwrap();
        assert_eq!(linked.path, second);
        assert_eq!(linked.symlink_target.as_deref(), Some(first.as_path()));
        assert!(linked.stamp.is_none());
        let chained = parent.join("chained.txt");
        symlink(&second, &chained).unwrap();
        assert!(matches!(
            batch.selected_metadata(&chained, false),
            Err(Reason::Symlink)
        ));
        drop(batch);
        let replacement = root.join("moved");
        fs::rename(&parent, &replacement).unwrap();
        symlink(&replacement, &parent).unwrap();
        assert!(matches!(
            selected_metadata(&first, false),
            Err(Reason::Symlink)
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn synthetic_dataless_flag_preserves_name_and_blocks_cloud_children() {
        let conn = Connection::open_in_memory().unwrap();
        let path = Path::new("/synthetic/online-only.md");
        conn.execute_batch(
            "CREATE TABLE item(id INTEGER PRIMARY KEY,path TEXT,kind TEXT,availability TEXT);
              INSERT INTO item VALUES(1,'/synthetic/online-only.md','file','placeholder');",
        )
        .unwrap();
        let scope = Scope {
            roots: vec!["/synthetic".into()],
            documents: true,
            ..Scope::default()
        };
        let flags = 0x4000_0000;
        assert_eq!(
            metadata_availability(path, flags, false),
            Err(Reason::CloudAncestor)
        );
        let file = Selected {
            path: path.into(),
            availability: metadata_availability(path, flags, true).unwrap(),
            stamp: None,
            symlink_target: None,
        };
        let diagnosis = inspect_file(&conn, &scope, &file);
        assert_eq!(diagnosis.name, Reason::Indexed);
        assert_eq!(diagnosis.text, Reason::CloudNameOnly);
        assert_eq!(diagnosis.semantic, Reason::CloudNameOnly);
        assert_eq!(diagnosis.availability, Some("placeholder"));
    }

    #[test]
    fn diagnose_recognizes_legacy_office_rtf_and_subtitle_kinds() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE item(id INTEGER PRIMARY KEY,path TEXT,kind TEXT,availability TEXT);
             CREATE TABLE document(id INTEGER PRIMARY KEY,body TEXT,normalized TEXT);
             CREATE TABLE document_state(id INTEGER PRIMARY KEY,stamp TEXT);",
        )
        .unwrap();
        let scope = Scope {
            roots: vec!["/docs".into()],
            documents: true,
            ..Scope::default()
        };
        for (id, ext) in [
            (1, "doc"),
            (2, "xls"),
            (3, "ppt"),
            (4, "rtf"),
            (5, "srt"),
            (6, "vtt"),
        ] {
            let path = PathBuf::from(format!("/docs/sample.{ext}"));
            conn.execute(
                "INSERT INTO item VALUES(?1,?2,'file','local')",
                rusqlite::params![id, path.to_str().unwrap()],
            )
            .unwrap();
            let file = Selected {
                path,
                availability: "local",
                stamp: Some("1:2:3:4:5".into()),
                symlink_target: None,
            };
            let diagnosis = inspect_file(&conn, &scope, &file);
            assert_eq!(diagnosis.name, Reason::Indexed, "{ext}");
            assert_eq!(diagnosis.text, Reason::NotIndexed, "{ext}");
        }
    }

    #[test]
    fn catalog_validator_rejects_hidden_and_system_traversal_ancestors() {
        let root = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-validator-ancestor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let codex = root.join(".codex");
        let skills = codex.join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        let skill = skills.join("SKILL.md");
        std::fs::write(&skill, "skill").unwrap();

        let database = root.join("index.db");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                content_roots: Some(vec![skills.clone()]),
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let conn = Connection::open(&database).unwrap();
        // Force-insert a stale traversal ancestor row to prove CatalogValidator fails closed.
        conn.execute(
            "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path)
             VALUES(?1,'.codex','directory','local','.codex','','',?1)",
            [codex.to_str().unwrap()],
        )
        .unwrap();
        let validator = CatalogValidator::new(&conn, &database).unwrap();
        let mut batch = MetadataBatch::default();
        assert!(!validator.check(&mut batch, &codex, "directory", "local", None, None));
        assert!(validator.check(&mut batch, &skill, "file", "local", None, None));
        drop(conn);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn selected_symlink_metadata_uses_pinned_parent_readlinkat_and_detects_swaps() {
        use std::os::unix::fs::symlink;

        let _io = crate::platform::NoMaterialization::enter().unwrap();
        let root = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-readlinkat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("dir");
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("target.txt");
        std::fs::write(&target, "target").unwrap();
        let link = dir.join("link.txt");
        symlink(Path::new("sub/target.txt"), &link).unwrap();

        let mut batch = MetadataBatch::default();
        let parent = batch.directory(&dir).unwrap();
        let (name, raw) = stat_component(parent, &link).unwrap();
        let selected = selected_symlink_metadata(parent, &name, &raw, false).unwrap();
        assert_eq!(selected.path, link);
        assert_eq!(selected.symlink_target.as_deref(), Some(target.as_path()));

        // Mismatched inode/device in raw stat must fail closed.
        let mut forged = raw;
        forged.st_ino = forged.st_ino.wrapping_add(1);
        assert!(matches!(
            selected_symlink_metadata(parent, &name, &forged, false),
            Err(Reason::Unknown)
        ));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn verify_cached_access_enforces_symlink_exclusions_and_batch_parent_reuse() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-verify-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("docs");
        let ssh = root.join(".ssh");
        let codex = root.join(".codex");
        let private = root.join("private");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::create_dir_all(codex.join("skills")).unwrap();
        std::fs::create_dir_all(&private).unwrap();

        let safe = docs.join("safe.txt");
        let ssh_key = ssh.join("id_rsa");
        let private_note = private.join("secret.txt");
        std::fs::write(&safe, "safe").unwrap();
        std::fs::write(&ssh_key, "SECRET").unwrap();
        std::fs::write(&private_note, "private").unwrap();

        let ssh_link = docs.join("ssh-alias");
        let codex_link = docs.join("codex-dir");
        symlink(&ssh_key, &ssh_link).unwrap();
        symlink(&codex, &codex_link).unwrap();

        let make_hit = |path: &Path, kind: &str, snippet: Option<&str>| crate::Hit {
            path: path.to_string_lossy().into_owned(),
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .into(),
            kind: kind.into(),
            availability: "local".into(),
            matched_by: "name".into(),
            snippet: snippet.map(str::to_owned),
            document_stamp: None,
            pdf_page: None,
            score: None,
            mtime: None,
            size_bytes: None,
        };

        let mut hits = vec![
            make_hit(&safe, "file", None),
            make_hit(&ssh_link, "file", None),
            make_hit(&codex_link, "directory", None),
            make_hit(&docs, "directory", Some("forged snippet")),
        ];
        verify_cached_access(&mut hits);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, safe.to_string_lossy());

        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o100)).unwrap();
            let mut batch = MetadataBatch::default();
            let mut private_hits = vec![make_hit(&private_note, "file", None)];
            verify_cached_access(&mut private_hits);
            assert!(private_hits.is_empty());
            assert!(!batch.can_enumerate_ancestors(&private));
            assert_eq!(batch.enumerable.get(&private), Some(&false));
            std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn selected_metadata_and_local_stamp_cover_resident_and_missing_paths() {
        let root = std::env::temp_dir().join(format!("lumen-diag-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let note = docs.join("note.txt");
        std::fs::write(&note, "hello portable diagnose").unwrap();
        let abs_docs = absolute(&docs).unwrap();
        let abs_note = absolute(&note).unwrap();
        let database = root.join("index.sqlite");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![abs_docs.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        assert!(local_stamp(&abs_docs, true).is_some());
        assert!(local_stamp(&abs_note, false).is_some());
        assert!(local_stamp(&abs_docs.join("missing.txt"), false).is_none());

        let diag = diagnose(&database, &abs_note);
        assert_eq!(diag.name, Reason::Indexed);
        assert_eq!(diag.text, Reason::Indexed);
        assert_eq!(diag.availability, Some("local"));

        let missing = diagnose(&database, &abs_docs.join("missing.txt"));
        assert_eq!(missing.name, Reason::Missing);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn verify_cached_access_keeps_live_hits_and_drops_deleted_or_stale_hits() {
        let root =
            std::env::temp_dir().join(format!("lumen-diag-verify-cached-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let live_doc = docs.join("match-live.txt");
        let deleted_doc = docs.join("match-deleted.txt");
        let stale_doc = docs.join("stale-doc.txt");
        std::fs::write(&live_doc, "portable cached access needle").unwrap();
        std::fs::write(&deleted_doc, "portable cached access needle").unwrap();
        std::fs::write(&stale_doc, "stale cached needle").unwrap();
        let abs_docs = absolute(&docs).unwrap();
        let abs_deleted = absolute(&deleted_doc).unwrap();
        let abs_stale = crate::platform::filesystem_spelling(&absolute(&stale_doc).unwrap());
        let abs_live = crate::platform::filesystem_spelling(&absolute(&live_doc).unwrap());
        let database = root.join("index.sqlite");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![abs_docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let mut session = crate::SearchSession::open(&database).unwrap();
        let mut name_hits = session.search("match", crate::Mode::Name, 10).unwrap();
        let mut text_hits = session.search("needle", crate::Mode::Text, 10).unwrap();
        drop(session);

        assert_eq!(name_hits.len(), 2);
        assert_eq!(text_hits.len(), 3);

        std::fs::remove_file(&abs_deleted).unwrap();
        std::fs::write(
            &abs_stale,
            "modified content with different length and stamp",
        )
        .unwrap();

        verify_cached_access(&mut name_hits);
        assert_eq!(name_hits.len(), 1);
        assert_eq!(name_hits[0].path, abs_live.to_string_lossy());

        verify_cached_access(&mut text_hits);
        assert_eq!(text_hits.len(), 1);
        assert_eq!(text_hits[0].path, abs_live.to_string_lossy());
        assert_ne!(text_hits[0].path, abs_stale.to_string_lossy());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    fn windows_short_path(path: &Path) -> Option<PathBuf> {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetShortPathNameW(
                lpsz_long_path: *const u16,
                lpsz_short_path: *mut u16,
                cch_buffer: u32,
            ) -> u32;
        }

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u16; needed as usize];
        let written = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), needed) };
        if written == 0 || written >= needed {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..written as usize])))
    }

    #[cfg(windows)]
    #[test]
    fn diagnose_normalizes_windows_short_8_3_paths_against_indexed_scope() {
        let root = std::env::temp_dir().join(format!("lumen-diag-short-83-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("Long Documents Folder");
        std::fs::create_dir_all(&docs).unwrap();
        let note = docs.join("Long Note File.txt");
        std::fs::write(&note, "short 8.3 path regression").unwrap();

        let Some(short_note) = windows_short_path(&note) else {
            std::fs::remove_dir_all(&root).unwrap();
            return;
        };
        let canonical_note = crate::platform::filesystem_spelling(&absolute(&note).unwrap());
        if short_note
            .to_string_lossy()
            .eq_ignore_ascii_case(&canonical_note.to_string_lossy())
        {
            // Volume has 8.3 short names disabled; nothing distinct to test.
            std::fs::remove_dir_all(&root).unwrap();
            return;
        }

        let database = root.join("index.sqlite");
        crate::index::scan(
            &database,
            &Scope {
                roots: vec![docs.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let diag = diagnose(&database, &short_note);
        assert_ne!(diag.name, Reason::Excluded);
        assert_eq!(diag.name, Reason::Indexed);
        assert_eq!(diag.text, Reason::Indexed);
        assert_eq!(diag.availability, Some("local"));

        let model_diag = diagnose_with_model(&database, &short_note, "test-model", 8);
        assert_ne!(model_diag.name, Reason::Excluded);
        assert_eq!(model_diag.name, Reason::Indexed);
        assert_eq!(model_diag.text, Reason::Indexed);
        assert_eq!(model_diag.semantic, Reason::PendingGemma);
        assert_eq!(model_diag.availability, Some("local"));

        std::fs::remove_dir_all(&root).unwrap();
    }
}
