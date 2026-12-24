use super::{
    MAX_DOCUMENT, PdfHelperPolicy, ScanPhase, ScanProgressReporter, ScanStats, Scope, absolute,
    docx, legacy_office, norm, open_write, platform, with_suffix,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn is_executable_file(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        metadata.is_file() && metadata.mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

const APP_PDF_HELPER: &str = "LumenPdfExtractor";
#[cfg(not(windows))]
const APP_IMAGE_OCR_HELPER: &str = "LumenImageOcrExtractor";
// Bump this only when PDF extraction changes the indexed text format. Binary
// rebuilds, code signatures and app installs are compatible with this ID.
#[cfg_attr(windows, allow(dead_code))]
const APP_PDF_FORMAT: &str = "lumen-pdf:pdfkit-text-v2";

fn is_app_pdf_helper(path: &Path) -> bool {
    is_app_resource_helper(path, APP_PDF_HELPER)
}

fn is_app_resource_helper(path: &Path, helper: &str) -> bool {
    let Some(resources) = path.parent() else {
        return false;
    };
    let Some(contents) = resources.parent() else {
        return false;
    };
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(helper))
        && resources
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Resources"))
        && contents
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Contents"))
        && contents
            .parent()
            .and_then(Path::extension)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

#[cfg(not(windows))]
pub(super) struct ImageOcrExtractor {
    executable: PathBuf,
    binary_stamp: String,
}

#[cfg(not(windows))]
impl ImageOcrExtractor {
    pub(super) fn bundled() -> Result<Self> {
        let engine = fs::canonicalize(std::env::current_exe()?)?;
        let executable = engine.with_file_name(APP_IMAGE_OCR_HELPER);
        ensure!(
            is_app_resource_helper(&executable, APP_IMAGE_OCR_HELPER),
            "image OCR requires the bundled LumenImageOcrExtractor; run content from Lumen.app"
        );
        let binary_stamp = Self::binary_stamp(&executable)?;
        Ok(Self {
            executable,
            binary_stamp,
        })
    }

    fn binary_stamp(path: &Path) -> Result<String> {
        let metadata = fs::symlink_metadata(path)
            .context("read the current app's bundled image OCR extractor")?;
        ensure!(
            is_executable_file(&metadata),
            "the current app's image OCR extractor must be an executable regular file"
        );
        Ok(stamp(&metadata))
    }

    pub(super) fn extract(
        &self,
        path: &Path,
        meta: &fs::Metadata,
    ) -> Result<crate::content::Extracted> {
        let bytes = read_resident_document(path, meta, crate::image_decode::MAX_FILE_BYTES)?;
        ensure!(
            self.binary_stamp == Self::binary_stamp(&self.executable)?,
            "bundled image OCR extractor changed while running; restart from the current app"
        );
        // A cold Vision model load can outlast the PDFKit extraction budget.
        let text = run_extractor(
            &mut Command::new(&self.executable),
            bytes,
            MAX_DOCUMENT,
            Duration::from_secs(30),
        )?;
        Ok(crate::content::Extracted {
            body: String::from_utf8(text)?,
            pages: Vec::new(),
        })
    }
}

#[cfg(windows)]
pub(super) struct ImageOcrExtractor;

#[cfg(windows)]
impl ImageOcrExtractor {
    pub(super) fn bundled() -> Result<Self> {
        ensure!(
            !crate::ocr_windows::available_languages().is_empty(),
            "image OCR requires a Windows OCR language pack"
        );
        Ok(Self)
    }

    pub(super) fn extract(
        &self,
        path: &Path,
        meta: &fs::Metadata,
    ) -> Result<crate::content::Extracted> {
        let bytes = read_resident_document(path, meta, crate::image_decode::MAX_FILE_BYTES)?;
        let body = crate::ocr_windows::extract_text_from_bytes(&bytes)?;
        Ok(crate::content::Extracted {
            body,
            pages: Vec::new(),
        })
    }
}

#[derive(PartialEq, Eq)]
enum PdfBackend {
    #[cfg_attr(windows, allow(dead_code))]
    Bundled {
        executable: PathBuf,
        binary_stamp: String,
    },
    Manual {
        executable: PathBuf,
    },
    #[cfg(any(windows, test))]
    BuiltinWindows,
}

#[derive(PartialEq, Eq)]
pub(super) struct PdfExtractor {
    backend: PdfBackend,
    format: String,
}

impl PdfExtractor {
    #[cfg_attr(windows, allow(dead_code))]
    fn bundled() -> Result<Self> {
        let engine = fs::canonicalize(std::env::current_exe()?)?;
        let executable = engine.with_file_name(APP_PDF_HELPER);
        ensure!(
            is_app_pdf_helper(&executable),
            "--bundled-pdf-helper must be run from the app's Contents/Resources"
        );
        let binary_stamp = Self::bundled_binary_stamp(&executable)?;
        Ok(Self {
            backend: PdfBackend::Bundled {
                executable,
                binary_stamp,
            },
            format: APP_PDF_FORMAT.into(),
        })
    }

    fn manual(path: &Path) -> Self {
        let metadata = fs::metadata(path).ok();
        Self {
            backend: PdfBackend::Manual {
                executable: path.to_owned(),
            },
            format: format!("{path:?}:{:?}", metadata.as_ref().map(stamp)),
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn builtin_windows() -> Self {
        Self {
            backend: PdfBackend::BuiltinWindows,
            format: "lumen-pdf:builtin-v1".into(),
        }
    }

    fn bundled_binary_stamp(path: &Path) -> Result<String> {
        let metadata =
            fs::symlink_metadata(path).context("read the current app's bundled PDF extractor")?;
        ensure!(
            is_executable_file(&metadata),
            "the current app's PDF extractor must be an executable regular file"
        );
        Ok(stamp(&metadata))
    }

    fn verify(&self) -> Result<()> {
        if let PdfBackend::Bundled {
            executable,
            binary_stamp,
        } = &self.backend
        {
            ensure!(
                *binary_stamp == Self::bundled_binary_stamp(executable)?,
                "bundled PDF extractor changed while running; restart from the current app"
            );
        }
        Ok(())
    }

    fn can_restamp_legacy(&self, previous: &str, document_stamp: &str) -> bool {
        matches!(self.backend, PdfBackend::Bundled { .. })
            && split_document_version(previous).is_some_and(|(prev_stamp, ext)| {
                stamp_matches(prev_stamp, document_stamp) && ext.starts_with('"')
            })
    }
}

pub(super) const INDEX_SIDECARS: [&str; 5] =
    ["-wal", "-shm", "-journal", "-watch-lock", "-external"];

pub(super) fn opaque_package(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "app",
        "framework",
        "bundle",
        "xcodeproj",
        "xcworkspace",
        "photoslibrary",
        "musiclibrary",
        "fcpbundle",
        "imovielibrary",
        "playground",
        "xcarchive",
        "dsym",
        "lproj",
        "kext",
        "plugin",
        "appex",
        "xpc",
    ];
    path.extension().is_some_and(|extension| {
        EXTENSIONS
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
}

pub(super) fn is_index_path(path: &Path, database: &Path, sidecars: &[PathBuf]) -> bool {
    path == database || sidecars.iter().any(|sidecar| path.starts_with(sidecar))
}

pub(super) fn in_explicit_content_root(scope: &Scope, path: &Path) -> bool {
    scope.content_roots.as_ref().is_some_and(|roots| {
        roots
            .iter()
            .any(|root| path != root && path.starts_with(root))
    })
}

pub(super) fn resident_content_availability(availability: &str, _explicit_scope: bool) -> bool {
    matches!(availability, "local" | "provider_metadata_only")
}

pub(crate) struct ResolvedSymlink {
    pub(crate) target: PathBuf,
    pub(crate) metadata: fs::Metadata,
}

/// Resolve a single symlink hop given an already-read raw link target.
/// Returns `None` for dangling links, multi-hop chains, or special files.
pub(crate) fn resolve_symlink_target(path: &Path, raw_target: &Path) -> Option<ResolvedSymlink> {
    let joined = if raw_target.is_absolute() {
        raw_target.to_path_buf()
    } else {
        path.parent()?.join(raw_target)
    };
    let target = absolute(&joined).ok()?;
    #[cfg(windows)]
    let target = platform::filesystem_spelling(&target);
    let metadata = fs::symlink_metadata(&target).ok()?;
    if metadata.file_type().is_symlink()
        || !(metadata.is_file() || metadata.is_dir())
        || platform::is_disallowed_reparse_entry(&target, &metadata)
    {
        return None;
    }
    Some(ResolvedSymlink { target, metadata })
}

/// Resolve a single symlink hop without following chained symlinks.
/// Returns `None` for dangling links, multi-hop chains, or special files.
pub(crate) fn resolve_one_level_symlink(path: &Path) -> Option<ResolvedSymlink> {
    let link_meta = fs::symlink_metadata(path).ok()?;
    if !platform::is_allowed_symlink(path, &link_meta) {
        return None;
    }
    let raw_target = fs::read_link(path).ok()?;
    resolve_symlink_target(path, &raw_target)
}

pub(crate) fn symlink_availability(
    link_availability: &'static str,
    resolved: &ResolvedSymlink,
) -> &'static str {
    let target_availability = platform::availability(&resolved.target, &resolved.metadata);
    if link_availability == "placeholder" || target_availability == "placeholder" {
        "placeholder"
    } else if link_availability == "provider_metadata_only"
        || target_availability == "provider_metadata_only"
    {
        "provider_metadata_only"
    } else {
        "local"
    }
}

pub(super) struct Coverage {
    pub scope: Scope,
    database: PathBuf,
    sidecars: [PathBuf; INDEX_SIDECARS.len()],
    pub(super) pdf: Option<PdfExtractor>,
    external: Option<crate::external::Boundary>,
}

impl Coverage {
    pub fn new(database: PathBuf, scope: &Scope) -> Result<Self> {
        let paths = |p: &[PathBuf]| -> Result<Vec<PathBuf>> {
            p.iter()
                .map(|p| absolute(p).map(|p| platform::filesystem_spelling(&p)))
                .collect()
        };
        let roots = paths(&scope.roots())?;
        let allow = paths(&scope.allow)?;
        let contains_volume = roots.iter().any(|p| crate::is_volume_root(p))
            && (allow.is_empty() || allow.iter().any(|p| crate::is_volume_root(p)));
        let mut content_roots = scope.content_roots.as_deref().map(paths).transpose()?;
        if let Some(roots) = &mut content_roots {
            ensure!(
                !roots.iter().any(|root| crate::is_volume_root(root)),
                "choose a document folder below the volume root"
            );
            roots.sort();
            roots.dedup();
        } else {
            ensure!(
                !scope.documents || !contains_volume,
                "document indexing requires an explicit folder; pass --content-root"
            );
        }
        ensure!(
            !scope.image_ocr
                || (scope.documents && content_roots.as_ref().is_some_and(|r| !r.is_empty())),
            "image OCR requires an explicit content folder"
        );
        let managed = scope.pdf_helper_policy == Some(PdfHelperPolicy::Bundled);
        ensure!(
            !managed || scope.documents,
            "--bundled-pdf-helper requires document indexing in the requested or saved scope"
        );
        ensure!(
            !managed || scope.pdf_helper.is_none(),
            "bundled and manual PDF helpers are mutually exclusive"
        );
        let scope = Scope {
            roots,
            allow,
            deny: paths(&scope.deny)?,
            documents: scope.documents,
            content_roots,
            pdf_helper: scope.pdf_helper.as_deref().map(absolute).transpose()?,
            pdf_helper_policy: scope
                .pdf_helper_policy
                .or_else(|| scope.pdf_helper.as_ref().map(|_| PdfHelperPolicy::Manual)),
            image_ocr: scope.image_ocr,
            image_ocr_helper: None,
            content_filter: scope.content_filter.clone(),
            filename_filter: scope.filename_filter.normalized(),
        };
        let database = platform::filesystem_spelling(&database);
        let sidecars = INDEX_SIDECARS.map(|suffix| with_suffix(&database, suffix));
        let pdf = if managed {
            #[cfg(windows)]
            {
                Some(PdfExtractor::builtin_windows())
            }
            #[cfg(not(windows))]
            {
                Some(PdfExtractor::bundled()?)
            }
        } else {
            #[cfg(windows)]
            {
                scope
                    .pdf_helper
                    .as_deref()
                    .map(PdfExtractor::manual)
                    .or_else(|| scope.documents.then(PdfExtractor::builtin_windows))
            }
            #[cfg(not(windows))]
            {
                scope.pdf_helper.as_deref().map(PdfExtractor::manual)
            }
        };
        Ok(Self {
            scope,
            database,
            sidecars,
            pdf,
            external: None,
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn refreshed(&self) -> Result<Self> {
        let refreshed = Self::new(self.database.clone(), &self.scope)?;
        if self.scope.pdf_helper_policy == Some(PdfHelperPolicy::Bundled) {
            ensure!(
                self.pdf == refreshed.pdf,
                "bundled PDF extractor changed during watch; restart from the current app"
            );
        }
        Ok(refreshed)
    }

    // Traversal may pass through these paths without publishing rows for them.
    pub(super) fn visible_entry_path(&self, path: &Path) -> bool {
        !crate::is_volume_root(path) && !self.scope.is_traversal_ancestor(path)
    }

    pub(super) fn contains(&self, path: &Path) -> bool {
        self.visible_entry_path(path)
            && self.scope.roots.iter().any(|root| path.starts_with(root))
            && self.allows(path)
    }

    pub(super) fn permits_content(&self, path: &Path) -> bool {
        self.scope.documents
            && self.contains(path)
            && (self.scope.content_roots.is_none() || in_explicit_content_root(&self.scope, path))
    }

    pub fn allows(&self, path: &Path) -> bool {
        self.scope.allows(path)
            && !is_index_path(path, &self.database, &self.sidecars)
            && self
                .scope
                .roots
                .iter()
                .filter(|root| path.starts_with(root))
                .max_by_key(|root| root.components().count())
                .is_none_or(|root| {
                    !path
                        .ancestors()
                        .skip(1)
                        .take_while(|parent| parent.starts_with(root))
                        .any(opaque_package)
                })
            && self.external.as_ref().map_or_else(
                || !crate::external::is_external(path),
                |boundary| boundary.allows(path),
            )
    }
}

/// Persistent key indicating a Windows initial or multi-volume index build is in progress.
/// Cleared atomically in the final `scan -> watch_win_usn_v2 -> clear building` commit transaction.
pub(crate) const INITIAL_BUILD_KEY: &str = "watch_win_initial_build_v1";

/// Returns `true` when the SQLite index has a committed `scope`, a committed `scan`,
/// and no incomplete Windows initial-build marker (`watch_win_initial_build_v1`).
pub(crate) fn index_is_complete_conn(conn: &Connection) -> Result<bool> {
    let (has_scan, has_scope, building): (bool, bool, bool) = conn.query_row(
        "SELECT
            EXISTS(SELECT 1 FROM info WHERE key='scan'),
            EXISTS(SELECT 1 FROM info WHERE key='scope'),
            EXISTS(SELECT 1 FROM info WHERE key=?1)",
        [INITIAL_BUILD_KEY],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(has_scan && has_scope && !building)
}

/// Checks whether `database` exists and contains a complete committed index (not merely a created
/// SQLite file or an interrupted build).
pub fn index_is_complete(database: &Path) -> bool {
    if !database.exists() {
        return false;
    }
    crate::open_read(database)
        .and_then(|conn| index_is_complete_conn(&conn))
        .unwrap_or(false)
}

/// One candidate path yielded in batches by a Windows NTFS MFT enumerator.
/// Contains only OS attribute flags—real size, mtime, cloud availability, reparse safety,
/// and ACLs are always verified by the shared core (`Coverage`/`check_ancestors`/`visit_entry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftCandidateEntry {
    pub path: PathBuf,
    pub file_attributes: u32,
    pub is_directory: bool,
    pub is_cloud_placeholder: bool,
    pub is_reparse_point: bool,
}

/// Per-volume MFT enumeration request passed from the shared core to the Windows provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftVolumeRequest {
    pub drive: u8,
    pub roots: Vec<PathBuf>,
    pub expected_journal_id: Option<u64>,
    pub high_usn: Option<i64>,
}

/// Summary returned when MFT enumeration completes cleanly for a volume.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MftEnumSummary {
    pub enumerated: u64,
    pub skipped_cyclic_or_deep: u64,
    pub peak_working_set_bytes: u64,
    pub journal_id: u64,
    pub baseline_usn: i64,
}

/// Outcome of a single volume MFT enumeration attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MftEnumOutcome {
    Completed(MftEnumSummary),
    Fallback { reason: String },
    Cancelled,
}

/// Windows-side NTFS MFT volume probe and streaming batch enumerator interface.
/// The shared core owns all SQLite ingestion, exclusion rules, and USN checkpoint commits;
/// the Windows implementation only probes MFT access and streams candidate paths.
pub trait MftVolumeProvider: Send + Sync {
    /// Read-only probe deciding whether MFT should be used for `req` (never triggers UAC
    /// or creates/modifies USN journals). Returns `Err(reason)` to seamlessly fall back to
    /// standard parallel directory scanning.
    fn probe_volume(&self, req: &MftVolumeRequest) -> std::result::Result<(), String>;

    /// Streams MFT candidate paths under `req.roots` in bounded batches (typically `<= 1024`).
    /// Include each subdirectory. The core reads its immediate file entries in bulk,
    /// including hard links whose representative MFT name was outside the scope.
    fn enumerate_volume_batches(
        &self,
        req: &MftVolumeRequest,
        cancel: &AtomicBool,
        on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> Result<()>,
    ) -> Result<MftEnumOutcome>;
}

/// Local-only per-volume initial-build / recovery telemetry (zero sensitive user paths).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VolumeInitialScanTelemetry {
    pub drive: String,
    pub requested_engine: String,
    pub effective_engine: String,
    pub fallback_reason: Option<String>,
    pub phase: String,
    pub elapsed_ms: u64,
    pub enumerated: u64,
    pub indexed: u64,
    pub skipped: u64,
    pub unreadable: u64,
    pub peak_working_set_bytes: u64,
    pub baseline_usn: Option<u64>,
    pub committed_usn: Option<u64>,
    pub replayed_changes: u64,
    pub full_scan_count: u64,
    pub recovery_reason: Option<String>,
}

/// Runtime initial-index strategy injected by the Windows host without introducing a reverse
/// dependency from `lumen` onto `lumen-win`.
#[derive(Clone, Default)]
pub struct WindowsInitialIndexPolicy {
    pub mft_enabled: bool,
    pub provider: Option<Arc<dyn MftVolumeProvider>>,
    pub on_telemetry: Option<Arc<dyn Fn(Vec<VolumeInitialScanTelemetry>) + Send + Sync>>,
}

impl std::fmt::Debug for WindowsInitialIndexPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsInitialIndexPolicy")
            .field("mft_enabled", &self.mft_enabled)
            .field("has_provider", &self.provider.is_some())
            .field("has_telemetry_cb", &self.on_telemetry.is_some())
            .finish()
    }
}

impl WindowsInitialIndexPolicy {
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn emit_telemetry(&self, telemetry: Vec<VolumeInitialScanTelemetry>) {
        if let Some(cb) = &self.on_telemetry {
            cb(telemetry);
        }
    }
}

pub fn scan(database: &Path, scope: &Scope) -> Result<ScanStats> {
    scan_with_progress(database, scope, None)
}

pub fn scan_with_progress(
    database: &Path,
    scope: &Scope,
    progress: Option<&ScanProgressReporter>,
) -> Result<ScanStats> {
    scan_with_control(database, scope, progress, None)
}

pub fn scan_with_control(
    database: &Path,
    scope: &Scope,
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
) -> Result<ScanStats> {
    scan_with_policy(
        database,
        scope,
        progress,
        stop,
        &WindowsInitialIndexPolicy::default(),
    )
}

pub fn scan_with_policy(
    database: &Path,
    scope: &Scope,
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
    policy: &WindowsInitialIndexPolicy,
) -> Result<ScanStats> {
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    if stop.is_some_and(crate::WatchStop::is_stopped) {
        bail!("scan cancelled");
    }
    crate::external::check_primary_scope(scope)?;
    let file = absolute(database)?;
    let coverage = Coverage::new(file.clone(), scope)?;
    crate::external::check_primary_scope(&coverage.scope)?;
    let (mut conn, _lease) =
        open_write(&file, true).with_context(|| format!("open index {}", file.display()))?;
    restrict_scope(&mut conn, &coverage)?;
    #[cfg(windows)]
    {
        let (stats, _, _) = crate::watch::execute_windows_scan_with_policy(
            &mut conn, &coverage, progress, stop, policy,
        )?;
        Ok(stats)
    }
    #[cfg(not(windows))]
    {
        let _ = policy;
        #[cfg(target_os = "macos")]
        let checkpoint = crate::watch::checkpoint_before_scan(&conn, &coverage)?;
        let stats = reconcile_with_stop(&mut conn, &coverage, true, progress, stop)?;
        #[cfg(target_os = "macos")]
        checkpoint(&conn)?;
        Ok(stats)
    }
}

fn external_volume_default_denies(root: &Path, is_windows: bool) -> Vec<PathBuf> {
    let names: &[&str] = if is_windows {
        &[
            "Windows",
            "Recovery",
            "PerfLogs",
            "$Recycle.Bin",
            "System Volume Information",
        ]
    } else {
        &[
            "System",
            "Applications",
            "Library",
            "private",
            "dev",
            "bin",
            "sbin",
            "usr",
            "etc",
            "var",
            "Network",
            "Volumes",
            "cores",
            "Users/Shared",
            "Backups.backupdb",
        ]
    };
    names.iter().map(|name| root.join(name)).collect()
}

pub(super) fn scan_external(
    catalog: &Path,
    conn: &mut Connection,
    boundary: crate::external::Boundary,
    mut deny: Vec<PathBuf>,
    progress: Option<&ScanProgressReporter>,
) -> Result<ScanStats> {
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    ensure!(
        boundary.device().is_some(),
        "external volume device is unverified"
    );
    let root = boundary.root().to_owned();
    deny.extend(external_volume_default_denies(&root, cfg!(windows)));
    let scope = Scope {
        roots: vec![root.clone()],
        deny,
        ..Scope::default()
    };
    let mut coverage = Coverage::new(catalog.to_owned(), &scope)?;
    coverage.external = Some(boundary);
    restrict_scope(conn, &coverage)?;
    reconcile(conn, &coverage, true, progress)
}

/// Load only the complete scope. Legacy "scan" reports recorded roots but omitted
/// deny rules and document options, so they cannot safely authorize a new scan.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn startup_scope(conn: &Connection, requested: &Scope) -> Result<Scope> {
    if requested.unspecified() {
        let stored: Option<String> = conn
            .query_row("SELECT value FROM info WHERE key='scope'", [], |r| r.get(0))
            .optional()?;
        if let Some(stored) = stored {
            let mut saved: Scope =
                serde_json::from_str(&stored).context("read saved watch scope")?;
            if saved.content_roots.is_none()
                && saved.documents
                && (saved.allow.is_empty() || saved.allow.iter().any(|p| crate::is_volume_root(p)))
                && saved.roots.iter().any(|p| crate::is_volume_root(p))
            {
                saved.documents = false;
                saved.content_roots = Some(Vec::new());
                saved.pdf_helper = None;
                saved.pdf_helper_policy = None;
                saved.image_ocr = false;
            }
            if requested.pdf_helper_policy == Some(PdfHelperPolicy::Bundled)
                && saved.documents
                && saved.pdf_helper_policy != Some(PdfHelperPolicy::Manual)
            {
                saved.pdf_helper = None;
                saved.pdf_helper_policy = Some(PdfHelperPolicy::Bundled);
            } else if saved.pdf_helper_policy == Some(PdfHelperPolicy::Bundled)
                || (saved.pdf_helper_policy.is_none()
                    && saved.pdf_helper.as_deref().is_some_and(is_app_pdf_helper))
            {
                bail!(
                    "saved scope uses an app PDF extractor; use --bundled-pdf-helper from the current app or supply an explicit --pdf-helper with its scope"
                );
            }
            return Ok(saved);
        }
        let legacy: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM info WHERE key='scan')",
            [],
            |r| r.get(0),
        )?;
        if legacy {
            bail!(
                "this index predates saved scope settings; pass the original --root/--allow/--deny/--documents options (use --root / for the startup volume)"
            );
        }
        bail!(
            "no saved scope; pass --root or --allow to start an index (use --root / for the startup volume)"
        );
    }
    Ok(requested.clone())
}

fn special_content_roots_changed(prior: &Scope, current: &Scope) -> bool {
    prior.content_roots != current.content_roots
        && prior
            .content_roots
            .iter()
            .flatten()
            .chain(current.content_roots.iter().flatten())
            .any(|path| {
                super::has_dot_component(path)
                    || super::system_path(path)
                    || super::scope_ancestor(path)
            })
}

/// Apply a newly narrowed scope before reading the filesystem. Clients which
/// already hold displayed hits can drop them when they submit the new scope.
pub(super) fn restrict_scope(conn: &mut Connection, coverage: &Coverage) -> Result<()> {
    let requested = serde_json::to_string(&coverage.scope)?;
    let tx = begin(conn)?;
    let prior: Option<String> = tx
        .query_row("SELECT value FROM info WHERE key='scope'", [], |r| r.get(0))
        .optional()?;
    // Seed newly eligible resident provider rows even when reopening an
    // unchanged scope saved by an older engine.
    const NAME_POLICY: &str = "scope_policy_v7";
    const CONTENT_POLICY: &str = "cloud_content_policy_v1";
    let (names_reconciled, content_reconciled) = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM info WHERE key=?1), EXISTS(SELECT 1 FROM info WHERE key=?2)",
        [NAME_POLICY, CONTENT_POLICY],
        |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
    )?;
    if names_reconciled && content_reconciled && prior.as_deref() == Some(&requested) {
        return Ok(());
    }
    let has_items: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM item)", [], |r| r.get(0))?;
    let prior = prior
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Scope>(raw).ok());
    let same_names = names_reconciled
        && prior.as_ref().is_some_and(|scope| {
            scope.roots == coverage.scope.roots
                && scope.allow == coverage.scope.allow
                && scope.deny == coverage.scope.deny
                && scope.filename_filter == coverage.scope.filename_filter
                && !special_content_roots_changed(scope, &coverage.scope)
        });
    if !same_names {
        let mut items = tx.prepare("SELECT id,path,kind,availability FROM item ORDER BY path")?;
        let mut rows = items.query([])?;
        let mut exclude = tx.prepare("INSERT INTO stale VALUES(?)")?;
        let mut cachedir_excluded: HashSet<PathBuf> = HashSet::new();
        while let Some(row) = rows.next()? {
            let path = Path::new(row.get_ref(1)?.as_str()?);
            let directory = row.get_ref(2)?.as_str()? == "directory";
            let availability = row.get_ref(3)?.as_str()?;
            let in_cachedir_ancestor = !cachedir_excluded.is_empty()
                && path
                    .ancestors()
                    .skip(1)
                    .any(|ancestor| cachedir_excluded.contains(ancestor));
            let is_cachedir = if in_cachedir_ancestor {
                true
            } else if directory
                && availability != "placeholder"
                && !coverage.scope.roots.iter().any(|root| root == path)
                && crate::filter_policy::is_cachedir_tag_dir(path)
            {
                cachedir_excluded.insert(path.to_path_buf());
                true
            } else {
                false
            };
            if is_cachedir
                || coverage
                    .scope
                    .filename_filter
                    .excludes(path, directory, &coverage.scope.roots)
                || !coverage.contains(path)
            {
                exclude.execute([row.get::<_, i64>(0)?])?;
            }
        }
    }
    let purged = purge(&tx)?;
    if !coverage.scope.documents {
        tx.execute_batch(
            "INSERT INTO content_fts(content_fts) VALUES('delete-all');
             DELETE FROM content_cjk_bigram;
             DELETE FROM document;
             DELETE FROM document_state;
             DELETE FROM content_job;",
        )?;
    } else if coverage.scope.content_roots.is_some()
        || prior.is_some_and(|scope| scope.content_roots.is_some() || scope.image_ocr)
    {
        crate::content::restrict_and_seed(&tx, coverage)?;
    }
    if !same_names {
        tx.execute("DELETE FROM info WHERE key='walk_sample'", [])?;
        write_info(&tx, NAME_POLICY, &true)?;
    }
    write_info(&tx, "scope", &coverage.scope)?;
    // Image vectors follow the same content scope; drop those it no longer covers.
    crate::image_search::prune(&tx, &coverage.scope)?;
    if !content_reconciled {
        write_info(&tx, CONTENT_POLICY, &true)?;
    }
    tx.commit()?;
    if purged >= 10_000 {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        if let Some((total_bytes, free_bytes)) = database_page_bytes(conn)
            && should_auto_vacuum(total_bytes, free_bytes)
        {
            let _ = conn.execute_batch("VACUUM;");
        }
    }
    if !names_reconciled && has_items && coverage.external.is_none() {
        #[cfg(target_os = "macos")]
        let _io = platform::NoMaterialization::enter()?;
        let mut seed_roots = coverage.scope.default_seed_paths();
        seed_roots.extend(
            coverage
                .scope
                .content_roots
                .iter()
                .flatten()
                .filter(|root| {
                    (super::system_path(root)
                        || super::scope_ancestor(root)
                        || super::has_dot_component(root))
                        && coverage.contains(root)
                        && fs::symlink_metadata(root).is_ok()
                })
                .cloned(),
        );
        seed_roots.sort();
        seed_roots.dedup();
        if !seed_roots.is_empty() {
            scan_added_roots(conn, coverage, &seed_roots)?;
        }
    }
    Ok(())
}

fn database_page_bytes(conn: &Connection) -> Option<(u64, u64)> {
    let pragma_u64 = |name| {
        conn.pragma_query_value(None, name, |r| r.get::<_, i64>(0))
            .ok()
            .and_then(|value| u64::try_from(value).ok())
    };
    let page_size = pragma_u64("page_size")?;
    let page_count = pragma_u64("page_count")?;
    let freelist_count = pragma_u64("freelist_count")?;
    Some((
        page_count.saturating_mul(page_size),
        freelist_count.saturating_mul(page_size),
    ))
}

fn should_auto_vacuum(total_bytes: u64, free_bytes: u64) -> bool {
    total_bytes <= 4 * 1024 * 1024 * 1024
        && free_bytes >= 64 * 1024 * 1024
        && free_bytes.saturating_mul(100) >= total_bytes.saturating_mul(15)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct WalkSample {
    entries: u64,
    saved_at: u64,
}

fn epoch_seconds() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn reconciliation_overdue(conn: &Connection, limit: Duration) -> Result<bool> {
    let completed: Option<String> = conn
        .query_row(
            "SELECT value FROM info WHERE key='watch_reconciled_at'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let completed = match completed {
        Some(completed) => completed.parse::<u64>().ok(),
        None => {
            let sample: Option<String> = conn
                .query_row("SELECT value FROM info WHERE key='walk_sample'", [], |r| {
                    r.get(0)
                })
                .optional()?;
            sample
                .as_deref()
                .and_then(|sample| serde_json::from_str::<WalkSample>(sample).ok())
                .map(|sample| sample.saved_at)
        }
    };
    Ok(epoch_seconds()
        .zip(completed)
        .and_then(|(now, completed)| now.checked_sub(completed))
        .is_none_or(|age| age >= limit.as_secs()))
}

fn previous_walk_entries(tx: &Transaction<'_>) -> Result<Option<u64>> {
    const SAMPLE_AGE_LIMIT: u64 = 7 * 24 * 60 * 60;
    let saved: Option<String> = tx
        .query_row(
            "SELECT value FROM info WHERE key='walk_sample'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let sample = saved.and_then(|raw| serde_json::from_str::<WalkSample>(&raw).ok());
    Ok(sample.and_then(|sample| {
        let age = epoch_seconds()?.checked_sub(sample.saved_at)?;
        (age <= SAMPLE_AGE_LIMIT && sample.entries > 0).then_some(sample.entries)
    }))
}

pub(super) fn reconcile(
    conn: &mut Connection,
    coverage: &Coverage,
    manual: bool,
    progress: Option<&ScanProgressReporter>,
) -> Result<ScanStats> {
    reconcile_with_stop(conn, coverage, manual, progress, None)
}

fn reconcile_with_stop(
    conn: &mut Connection,
    coverage: &Coverage,
    manual: bool,
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
) -> Result<ScanStats> {
    Ok(reconcile_tracked_with_stop(conn, coverage, manual, progress, stop)?.0)
}

#[cfg(target_os = "macos")]
pub(super) fn reconcile_tracked(
    conn: &mut Connection,
    coverage: &Coverage,
    manual: bool,
    progress: Option<&ScanProgressReporter>,
) -> Result<(ScanStats, Vec<PathBuf>, bool)> {
    reconcile_tracked_with_stop(conn, coverage, manual, progress, None)
}

fn reconcile_tracked_with_stop(
    conn: &mut Connection,
    coverage: &Coverage,
    manual: bool,
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
) -> Result<(ScanStats, Vec<PathBuf>, bool)> {
    let started = Instant::now();
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    let tx = begin(conn)?;
    // An empty filename index has no old rows to look up or retire. Keep the
    // regular path for overlapping roots, document extraction and refreshes.
    let cold = !coverage.scope.documents
        && coverage.scope.roots.len() == 1
        && tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM item)", [], |row| {
            row.get::<_, bool>(0)
        })?;
    let has_docs_or_jobs = if cold {
        false
    } else {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM document) OR EXISTS(SELECT 1 FROM content_job)",
            [],
            |row| row.get::<_, bool>(0),
        )?
    };
    let existing = if cold {
        None
    } else {
        let mut stmt = tx.prepare("SELECT id,path,kind,availability,mtime FROM item")?;
        let mut rows = stmt.query([])?;
        let mut map = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let path: String = row.get(1)?;
            let kind_raw = row.get_ref(2)?.as_str()?;
            let avail_raw = row.get_ref(3)?.as_str()?;
            let mtime: i64 = row.get(4)?;
            map.insert(
                path,
                ExistingEntry {
                    id,
                    kind: ItemKind::from_str(kind_raw),
                    availability: Avail::from_str(avail_raw),
                    mtime,
                    seen: false,
                },
            );
        }
        Some(map)
    };
    let legacy_doc_stamps = if coverage.scope.documents && coverage.scope.content_roots.is_none() {
        let mut stmt =
            tx.prepare("SELECT i.path, ds.stamp FROM item i JOIN document_state ds ON i.id=ds.id")?;
        let mut rows = stmt.query([])?;
        let mut map = HashMap::new();
        while let Some(row) = rows.next()? {
            map.insert(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
        }
        Some(map)
    } else {
        None
    };
    if let Some(progress) = progress {
        let estimate = previous_walk_entries(&tx)?;
        progress.phase(ScanPhase::Scanning, 0, estimate);
    }
    tx.commit()?;
    let mut walk = Walk::new(conn, coverage);
    walk.cold = cold;
    walk.need_retire = coverage.scope.documents || has_docs_or_jobs;
    walk.existing = existing;
    walk.progress = progress;
    if stop.is_some_and(crate::WatchStop::is_stopped) {
        bail!("scan cancelled");
    }
    walk_reconcile_parallel(
        &mut walk,
        &coverage.scope.roots,
        legacy_doc_stamps.as_ref(),
        !manual,
        stop,
    )?;
    walk.flush()?;
    let entries = walk.entries;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if let Some(progress) = progress {
        progress.phase(ScanPhase::Finalizing, entries, Some(entries));
    }
    let failed = manual && walk.readable_roots == 0;
    if failed {
        // Preserve the previous data on a failed manual scan and avoid
        // returning paths or contents we could not verify.
        tx.execute("INSERT OR IGNORE INTO unverified SELECT id FROM item", [])?;
    } else if !cold {
        let mut stale_added = 0usize;
        if let Some(existing) = &walk.existing {
            let mut add_stale = tx.prepare_cached(
                "INSERT OR IGNORE INTO stale SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM unverified WHERE id=?1)",
            )?;
            for entry in existing.values() {
                if !entry.seen {
                    stale_added += add_stale.execute([entry.id])?;
                }
            }
        }
        if stale_added > 0 {
            purge(&tx)?;
        }
    }
    hide_unverified(&tx)?;
    if !failed
        && walk.readable_roots == coverage.scope.roots.len()
        && walk.stats.entries_unreadable == 0
        && let Some(saved_at) = epoch_seconds()
    {
        write_info(&tx, "walk_sample", &WalkSample { entries, saved_at })?;
    } else {
        tx.execute("DELETE FROM info WHERE key='walk_sample'", [])?;
    }
    let mut stats = walk.stats;
    stats.roots = coverage
        .scope
        .roots
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    stats.elapsed_ms = started.elapsed().as_millis();
    stats.entries_visited = entries;
    let prior_scan: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM info WHERE key='scan')",
        [],
        |r| r.get(0),
    )?;
    if !failed || prior_scan {
        write_info(&tx, "scan", &stats)?;
    }
    #[cfg(any(target_os = "macos", windows))]
    if !failed && let Some(now) = epoch_seconds() {
        write_info(&tx, "watch_reconciled_at", &now)?;
    }
    crate::name_fast::prune_item_delta(&tx)?;
    tx.commit()?;
    if failed {
        bail!(
            "none of the requested roots could be enumerated; unverified records were retained and hidden"
        );
    }
    // Build the optional ordering index after committing current visibility,
    // so upgrading a large database cannot delay publishing exclusions.
    if let Err(error) = conn.execute_batch(crate::name_fast::CREATE_NAME_ORDER) {
        eprintln!("lumen: could not build name ordering index: {error}");
    }
    let _ = conn.execute_batch(crate::CREATE_ITEM_UNVERIFIED);
    crate::name_fast::install_han_ending(conn);
    if let Some(progress) = progress {
        progress.phase(ScanPhase::Done, entries, Some(entries));
    }
    Ok((stats, walk.unreadable_paths, walk.unreadable_overflow))
}

/// Incrementally index newly reachable content roots without re-walking the
/// whole scope or purging existing items outside those roots.
pub(crate) fn scan_added_roots(
    conn: &mut Connection,
    coverage: &Coverage,
    added: &[PathBuf],
) -> Result<()> {
    if added.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    begin(conn)?.commit()?;
    let mut walk = Walk::new(conn, coverage);
    for root in added {
        if added.iter().any(|other| {
            other != root
                && root.starts_with(other)
                && !root
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| parent.starts_with(other))
                    .any(|parent| opaque_package(parent) || !coverage.allows(parent))
        }) {
            continue;
        }
        if let Err(error) = walk.visit(root, true, true) {
            let ignorable = error.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                )
            });
            if !ignorable {
                return Err(error);
            }
        }
    }
    walk.flush()?;
    if let Err(error) = conn.execute_batch(crate::name_fast::CREATE_NAME_ORDER) {
        eprintln!("lumen: could not build name ordering index: {error}");
    }
    let _ = conn.execute_batch(crate::CREATE_ITEM_UNVERIFIED);
    crate::name_fast::install_han_ending(conn);
    Ok(())
}

#[cfg(any(target_os = "macos", windows, test))]
pub(super) struct ApplyChangesOutcome {
    pub(super) stats: ScanStats,
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    pub(super) changed: bool,
    pub(super) unreadable_paths: Vec<PathBuf>,
    pub(super) unreadable_overflow: bool,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(super) readable_roots: usize,
}

#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn apply_changes(
    conn: &mut Connection,
    coverage: &Coverage,
    targets: std::collections::BTreeMap<PathBuf, bool>,
) -> Result<(ScanStats, bool)> {
    let outcome = apply_changes_tracked(conn, coverage, targets)?;
    Ok((outcome.stats, outcome.changed))
}

#[cfg(test)]
/// Reconciles ONLY the specified `target_roots` using the parallel walker and an
/// in-memory `existing` map scoped strictly to those roots, leaving items and
/// journal checkpoints on other volumes completely untouched.
pub(super) fn reconcile_roots_tracked(
    conn: &mut Connection,
    coverage: &Coverage,
    target_roots: &[PathBuf],
    progress: Option<&ScanProgressReporter>,
) -> Result<ApplyChangesOutcome> {
    reconcile_roots_tracked_with_stop(conn, coverage, target_roots, progress, None)
}

#[cfg(any(windows, test))]
pub(super) fn reconcile_roots_tracked_with_stop(
    conn: &mut Connection,
    coverage: &Coverage,
    target_roots: &[PathBuf],
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
) -> Result<ApplyChangesOutcome> {
    if stop.is_some_and(crate::WatchStop::is_stopped) {
        bail!("scan cancelled");
    }
    let tx = begin(conn)?;
    let has_docs_or_jobs: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM document) OR EXISTS(SELECT 1 FROM content_job)",
        [],
        |row| row.get(0),
    )?;
    let mut existing = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id,path,kind,availability,mtime FROM item
             WHERE path=?1 OR (path>=?2 AND path<?3)",
        )?;
        for root in target_roots {
            let Some(root_str) = root.to_str() else {
                continue;
            };
            for (lo, hi) in crate::child_prefix_bounds(root_str) {
                let mut rows = stmt.query(params![root_str, &lo, &hi])?;
                while let Some(row) = rows.next()? {
                    let id: i64 = row.get(0)?;
                    let path: String = row.get(1)?;
                    let kind_raw = row.get_ref(2)?.as_str()?;
                    let avail_raw = row.get_ref(3)?.as_str()?;
                    let mtime: i64 = row.get(4)?;
                    existing.insert(
                        path,
                        ExistingEntry {
                            id,
                            kind: ItemKind::from_str(kind_raw),
                            availability: Avail::from_str(avail_raw),
                            mtime,
                            seen: false,
                        },
                    );
                }
            }
        }
    }
    let legacy_doc_stamps = if coverage.scope.documents && coverage.scope.content_roots.is_none() {
        let mut stmt = tx.prepare(
            "SELECT i.path, ds.stamp FROM item i JOIN document_state ds ON i.id=ds.id
             WHERE i.path=?1 OR (i.path>=?2 AND i.path<?3)",
        )?;
        let mut map = HashMap::new();
        for root in target_roots {
            let Some(root_str) = root.to_str() else {
                continue;
            };
            for (lo, hi) in crate::child_prefix_bounds(root_str) {
                let mut rows = stmt.query(params![root_str, &lo, &hi])?;
                while let Some(row) = rows.next()? {
                    map.insert(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
                }
            }
        }
        Some(map)
    } else {
        None
    };
    let table_empty: bool =
        tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM item)", [], |r| r.get(0))?;
    tx.commit()?;

    let cold =
        existing.is_empty() && !coverage.scope.documents && target_roots.len() == 1 && table_empty;
    let mut walk = Walk::new(conn, coverage);
    walk.cold = cold;
    walk.need_retire = coverage.scope.documents || has_docs_or_jobs;
    walk.existing = (!cold).then_some(existing);
    walk.progress = progress;
    walk_reconcile_parallel(
        &mut walk,
        target_roots,
        legacy_doc_stamps.as_ref(),
        true,
        stop,
    )?;
    walk.flush()?;

    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let mut stale_added = 0usize;
    if let Some(existing) = &walk.existing {
        let mut add_stale = tx.prepare_cached(
            "INSERT OR IGNORE INTO stale SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM unverified WHERE id=?1)",
        )?;
        for entry in existing.values() {
            if !entry.seen {
                stale_added += add_stale.execute([entry.id])?;
            }
        }
    }
    let removed = if stale_added > 0 { purge(&tx)? } else { 0 };
    let hidden = hide_unverified(&tx)?;
    walk.stats.entries_visited = walk.entries;
    let changed = walk.changed || removed != 0 || hidden != 0;
    crate::name_fast::prune_item_delta(&tx)?;
    tx.commit()?;
    Ok(ApplyChangesOutcome {
        stats: walk.stats,
        changed,
        unreadable_paths: walk.unreadable_paths,
        unreadable_overflow: walk.unreadable_overflow,
        readable_roots: walk.readable_roots,
    })
}

#[cfg(any(windows, test))]
pub(crate) enum MftVolumeIngestOutcome {
    Completed {
        outcome: ApplyChangesOutcome,
        summary: MftEnumSummary,
    },
    Fallback {
        reason: String,
    },
    Cancelled,
}

#[cfg(any(windows, test))]
#[derive(Clone)]
enum MftAncestorVerdict {
    Allowed,
    Excluded,
    Unreadable(PathBuf),
}

#[cfg(any(windows, test))]
fn path_starts_with_root(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        if path.starts_with(root) {
            return true;
        }
        use std::path::{Component, Prefix};
        let mut actual = path.components();
        root.components().all(|expected| {
            actual.next().is_some_and(|part| {
                if let (Component::Prefix(a), Component::Prefix(b)) = (part, expected) {
                    // The MFT graph emits drive-letter paths. Keep the caller's
                    // prefix when rebasing and never fold UNC/device namespaces.
                    return matches!((a.kind(), b.kind()),
                        (Prefix::Disk(left) | Prefix::VerbatimDisk(left),
                         Prefix::Disk(right) | Prefix::VerbatimDisk(right))
                            if left.eq_ignore_ascii_case(&right));
                }
                part == expected
                    || part
                        .as_os_str()
                        .to_str()
                        .zip(expected.as_os_str().to_str())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            })
        })
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

#[cfg(any(windows, test))]
fn rebase_to_matching_root(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let matched = roots
        .iter()
        .filter(|root| path_starts_with_root(path, root))
        .max_by_key(|root| root.as_os_str().len())?;
    if path.starts_with(matched) {
        return Some(path.to_path_buf());
    }
    let mut rebased = matched.clone();
    for comp in path.components().skip(matched.components().count()) {
        rebased.push(comp.as_os_str());
    }
    Some(rebased)
}

#[cfg(any(windows, test))]
fn apply_mft_ancestor_verdict(
    verdict: &MftAncestorVerdict,
    path: &Path,
    stats: &mut ScanStats,
    pending: &mut Vec<Pending>,
) -> Option<bool> {
    match verdict {
        MftAncestorVerdict::Allowed => None,
        MftAncestorVerdict::Excluded => {
            stats.skipped += 1;
            Some(false)
        }
        MftAncestorVerdict::Unreadable(retry) => {
            stats.entries_unreadable += 1;
            push_gap(pending, path.to_path_buf(), retry.clone());
            Some(true)
        }
    }
}

#[cfg(any(windows, test))]
fn lookup_mft_ancestor_cache(
    dir: &Path,
    local_cache: &mut HashMap<PathBuf, MftAncestorVerdict>,
    shared_cache: &std::sync::RwLock<HashMap<PathBuf, MftAncestorVerdict>>,
) -> Option<MftAncestorVerdict> {
    if let Some(verdict) = local_cache.get(dir) {
        return Some(verdict.clone());
    }
    let found = shared_cache.read().unwrap().get(dir).cloned()?;
    if local_cache.len() >= WALK_CACHE_CAP * 4 {
        local_cache.clear();
    }
    local_cache.insert(dir.to_path_buf(), found.clone());
    Some(found)
}

#[cfg(any(windows, test))]
fn record_mft_ancestor_verdict(
    dir: PathBuf,
    verdict: MftAncestorVerdict,
    local_cache: &mut HashMap<PathBuf, MftAncestorVerdict>,
    shared_cache: &std::sync::RwLock<HashMap<PathBuf, MftAncestorVerdict>>,
) {
    if local_cache.len() >= WALK_CACHE_CAP * 4 {
        local_cache.clear();
    }
    local_cache.insert(dir.clone(), verdict.clone());
    let mut shared = shared_cache.write().unwrap();
    if shared.len() >= WALK_CACHE_CAP * 16 {
        shared.clear();
    }
    shared.insert(dir, verdict);
}

#[cfg(any(windows, test))]
fn check_mft_ancestors_cached(
    coverage: &Coverage,
    path: &Path,
    local_cache: &mut HashMap<PathBuf, MftAncestorVerdict>,
    shared_cache: &std::sync::RwLock<HashMap<PathBuf, MftAncestorVerdict>>,
    stats: &mut ScanStats,
    pending: &mut Vec<Pending>,
) -> Option<bool> {
    let parent = path.parent()?;
    if let Some(verdict) = lookup_mft_ancestor_cache(parent, local_cache, shared_cache) {
        return apply_mft_ancestor_verdict(&verdict, path, stats, pending);
    }

    let deepest_root = coverage
        .scope
        .roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
        .map(PathBuf::as_path);

    let mut uncached: Vec<&Path> = Vec::new();
    let mut hit_cached_allowed = false;
    for anc in parent.ancestors() {
        if let Some(verdict) = lookup_mft_ancestor_cache(anc, local_cache, shared_cache) {
            match verdict {
                MftAncestorVerdict::Allowed => {
                    hit_cached_allowed = true;
                    break;
                }
                other => {
                    record_mft_ancestor_verdict(
                        parent.to_path_buf(),
                        other.clone(),
                        local_cache,
                        shared_cache,
                    );
                    return apply_mft_ancestor_verdict(&other, path, stats, pending);
                }
            }
        }
        uncached.push(anc);
    }

    if !hit_cached_allowed
        && let Some(has_gap) = check_ancestors(coverage, path, false, stats, pending)
    {
        let verdict = if has_gap {
            let retry = if coverage.allows(parent) {
                parent.to_path_buf()
            } else {
                path.to_path_buf()
            };
            MftAncestorVerdict::Unreadable(retry)
        } else {
            MftAncestorVerdict::Excluded
        };
        record_mft_ancestor_verdict(parent.to_path_buf(), verdict, local_cache, shared_cache);
        return Some(has_gap);
    }

    while let Some(anc) = uncached.pop() {
        match fs::symlink_metadata(anc) {
            Ok(meta)
                if meta.is_dir()
                    && !platform::is_disallowed_reparse_entry(anc, &meta)
                    && platform::availability(anc, &meta) != "placeholder" => {}
            Ok(_) => {
                record_mft_ancestor_verdict(
                    anc.to_path_buf(),
                    MftAncestorVerdict::Excluded,
                    local_cache,
                    shared_cache,
                );
                stats.skipped += 1;
                return Some(false);
            }
            Err(err) => {
                if !confirmed_absent(&err) {
                    let retry = if coverage.allows(anc) {
                        anc.to_path_buf()
                    } else {
                        path.to_path_buf()
                    };
                    record_mft_ancestor_verdict(
                        anc.to_path_buf(),
                        MftAncestorVerdict::Unreadable(retry.clone()),
                        local_cache,
                        shared_cache,
                    );
                    stats.entries_unreadable += 1;
                    push_gap(pending, path.to_path_buf(), retry);
                    return Some(true);
                }
                record_mft_ancestor_verdict(
                    anc.to_path_buf(),
                    MftAncestorVerdict::Excluded,
                    local_cache,
                    shared_cache,
                );
                stats.skipped += 1;
                return Some(false);
            }
        }

        if let Some(root) = deepest_root
            && anc.starts_with(root)
        {
            if anc != root
                && (crate::filter_policy::is_cachedir_tag_dir(anc)
                    || opaque_package(anc)
                    || crate::is_python_venv_dir(anc)
                    || coverage
                        .scope
                        .filename_filter
                        .excludes(anc, true, &coverage.scope.roots)
                    || !coverage.allows(anc))
            {
                record_mft_ancestor_verdict(
                    anc.to_path_buf(),
                    MftAncestorVerdict::Excluded,
                    local_cache,
                    shared_cache,
                );
                stats.skipped += 1;
                return Some(false);
            }
            // Enforce directory list-access ACLs on every uncached ancestor directory inside
            // the root so MFT enumeration never leaks entries hidden behind a deny-list ACL.
            if let Err(err) = platform::check_directory_list_access(anc) {
                if !confirmed_absent(&err) {
                    let retry = if coverage.allows(anc) {
                        anc.to_path_buf()
                    } else {
                        path.to_path_buf()
                    };
                    record_mft_ancestor_verdict(
                        anc.to_path_buf(),
                        MftAncestorVerdict::Unreadable(retry.clone()),
                        local_cache,
                        shared_cache,
                    );
                    stats.entries_unreadable += 1;
                    push_gap(pending, path.to_path_buf(), retry);
                    return Some(true);
                }
                record_mft_ancestor_verdict(
                    anc.to_path_buf(),
                    MftAncestorVerdict::Excluded,
                    local_cache,
                    shared_cache,
                );
                stats.skipped += 1;
                return Some(false);
            }
        }

        record_mft_ancestor_verdict(
            anc.to_path_buf(),
            MftAncestorVerdict::Allowed,
            local_cache,
            shared_cache,
        );
    }

    None
}

#[cfg(any(windows, test))]
const MFT_WORKER_CHUNK_SIZE: usize = 32;

#[cfg(any(windows, test))]
enum MftWorkTask {
    RootChild {
        root_target: Arc<Path>,
        task: StackTask,
    },
    Candidate {
        path: PathBuf,
        is_directory: bool,
    },
}

#[cfg(any(windows, test))]
struct MftQueueState {
    chunks: VecDeque<Vec<MftWorkTask>>,
    producer_done: bool,
    aborted: bool,
}

#[cfg(any(windows, test))]
struct MftTaskQueue {
    state: Mutex<MftQueueState>,
    not_empty: Condvar,
    not_full: Condvar,
    max_chunks: usize,
}

#[cfg(any(windows, test))]
impl MftTaskQueue {
    fn new(initial_chunks: VecDeque<Vec<MftWorkTask>>, max_chunks: usize) -> Self {
        Self {
            state: Mutex::new(MftQueueState {
                chunks: initial_chunks,
                producer_done: false,
                aborted: false,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            max_chunks: max_chunks.max(4),
        }
    }

    fn push_chunk(&self, chunk: Vec<MftWorkTask>, cancel: &AtomicBool) -> bool {
        if chunk.is_empty() {
            return true;
        }
        let mut q = self.state.lock().unwrap();
        while q.chunks.len() >= self.max_chunks && !q.aborted && !cancel.load(Ordering::Acquire) {
            let (next_q, _) = self
                .not_full
                .wait_timeout(q, Duration::from_millis(50))
                .unwrap();
            q = next_q;
        }
        if q.aborted || cancel.load(Ordering::Acquire) {
            return false;
        }
        q.chunks.push_back(chunk);
        self.not_empty.notify_one();
        true
    }

    fn pop_chunk(&self, cancel: &AtomicBool) -> Option<Vec<MftWorkTask>> {
        let mut q = self.state.lock().unwrap();
        loop {
            if q.aborted || cancel.load(Ordering::Acquire) {
                return None;
            }
            if let Some(chunk) = q.chunks.pop_front() {
                self.not_full.notify_one();
                return Some(chunk);
            }
            if q.producer_done {
                return None;
            }
            let (next_q, _) = self
                .not_empty
                .wait_timeout(q, Duration::from_millis(50))
                .unwrap();
            q = next_q;
        }
    }

    fn finish_producer(&self) {
        let mut q = self.state.lock().unwrap();
        q.producer_done = true;
        self.not_empty.notify_all();
    }

    fn abort(&self) {
        let mut q = self.state.lock().unwrap();
        q.aborted = true;
        q.chunks.clear();
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }
}

/// Streams MFT candidates for one volume through a multi-threaded worker pool and the shared
/// core `Walk` SQLite writer (`Coverage`, memoized ancestor verification, `visit_entry`,
/// `WORKER_BATCH`/`WRITE_BATCH`/`Walk::flush`).
/// Does NOT write `info.scan` or clear `building`; caller commits atomically after USN handoff.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconcile_mft_roots_tracked(
    conn: &mut Connection,
    coverage: &Coverage,
    target_roots: &[PathBuf],
    drive: u8,
    provider: &dyn MftVolumeProvider,
    expected_journal_id: Option<u64>,
    baseline_usn: Option<i64>,
    progress: Option<&ScanProgressReporter>,
    stop: Option<&crate::WatchStop>,
) -> Result<MftVolumeIngestOutcome> {
    if stop.is_some_and(crate::WatchStop::is_stopped) {
        return Ok(MftVolumeIngestOutcome::Cancelled);
    }
    let req = MftVolumeRequest {
        drive,
        roots: target_roots.to_vec(),
        expected_journal_id,
        high_usn: baseline_usn,
    };
    if let Err(reason) = provider.probe_volume(&req) {
        return Ok(MftVolumeIngestOutcome::Fallback { reason });
    }

    let tx = begin(conn)?;
    let has_docs_or_jobs: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM document) OR EXISTS(SELECT 1 FROM content_job)",
        [],
        |row| row.get(0),
    )?;
    let legacy_doc_stamps = if coverage.scope.documents && coverage.scope.content_roots.is_none() {
        let mut stmt = tx.prepare(
            "SELECT i.path, ds.stamp FROM item i JOIN document_state ds ON i.id=ds.id
             WHERE i.path=?1 OR (i.path>=?2 AND path<?3)",
        )?;
        let mut map = HashMap::new();
        for root in target_roots {
            let Some(root_str) = root.to_str() else {
                continue;
            };
            for (lo, hi) in crate::child_prefix_bounds(root_str) {
                let mut rows = stmt.query(params![root_str, &lo, &hi])?;
                while let Some(row) = rows.next()? {
                    map.insert(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
                }
            }
        }
        Some(map)
    } else {
        None
    };
    // Reuse the incremental walk's SQLite observed IDs. Keeping all existing
    // path strings in RAM here would overlap the entire provider FRN graph.
    let table_empty: bool =
        tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM item)", [], |r| r.get(0))?;
    tx.commit()?;

    let mut walk = Walk::new(conn, coverage);
    walk.cold = !coverage.scope.documents && table_empty;
    if walk.cold {
        walk.has_image_embeddings = false;
    }
    walk.need_retire = coverage.scope.documents || has_docs_or_jobs;
    walk.progress = progress;

    // The MFT graph drives subdirectory traversal. Root FRNs (including a volume
    // root) need not be emitted, so verify each configured root once upfront to
    // seed `shared_ancestor_cache` and enqueue its immediate leaf entries for
    // parallel worker inspection.
    let local_cancel = AtomicBool::new(false);
    let cancel_flag = stop.map_or(&local_cancel, crate::WatchStop::atomic_flag);
    let mut visited_roots: HashSet<PathBuf> = HashSet::with_capacity(target_roots.len());
    let mut initial_ancestors: HashMap<PathBuf, MftAncestorVerdict> =
        HashMap::with_capacity(target_roots.len() * 4);
    let mut initial_chunks: VecDeque<Vec<MftWorkTask>> = VecDeque::new();
    let mut root_chunk: Vec<MftWorkTask> = Vec::with_capacity(MFT_WORKER_CHUNK_SIZE);

    for root in target_roots {
        if cancel_flag.load(Ordering::Acquire) {
            return Ok(MftVolumeIngestOutcome::Cancelled);
        }
        if !visited_roots.insert(root.clone()) || !coverage.allows(root) {
            continue;
        }
        if let Some(has_gap) =
            check_ancestors(coverage, root, true, &mut walk.stats, &mut walk.pending)
        {
            let verdict = if has_gap {
                MftAncestorVerdict::Unreadable(root.clone())
            } else {
                MftAncestorVerdict::Excluded
            };
            initial_ancestors.insert(root.clone(), verdict);
            if has_gap && walk.pending.len() >= WRITE_BATCH {
                walk.flush()?;
            }
            continue;
        }
        let prev_bulk = walk.stats.bulk_directories;
        let prev_fallback = walk.stats.fallback_directories;
        let outcome = walk.visit_one(root, (root.clone(), true, true, None), true)?;
        let verdict = if !outcome.pushed_gap
            && (walk.stats.bulk_directories > prev_bulk
                || walk.stats.fallback_directories > prev_fallback)
        {
            MftAncestorVerdict::Allowed
        } else if outcome.pushed_gap {
            MftAncestorVerdict::Unreadable(root.clone())
        } else {
            MftAncestorVerdict::Excluded
        };
        initial_ancestors.insert(root.clone(), verdict);

        let root_arc: Arc<Path> = Arc::from(root.as_path());
        for task in outcome.files.into_iter().chain(outcome.dirs) {
            if task.3.as_ref().is_some_and(|info| info.directory) {
                continue;
            }
            root_chunk.push(MftWorkTask::RootChild {
                root_target: Arc::clone(&root_arc),
                task,
            });
            if root_chunk.len() >= MFT_WORKER_CHUNK_SIZE {
                initial_chunks.push_back(std::mem::replace(
                    &mut root_chunk,
                    Vec::with_capacity(MFT_WORKER_CHUNK_SIZE),
                ));
            }
        }
    }
    if !root_chunk.is_empty() {
        initial_chunks.push_back(root_chunk);
    }

    let workers = walk_workers(true);
    let task_queue = MftTaskQueue::new(initial_chunks, workers * 8);
    let shared_ancestor_cache = std::sync::RwLock::new(initial_ancestors);
    #[cfg(any(unix, windows))]
    let seen_directories = Mutex::new(std::mem::take(&mut walk.seen_directories));
    let shared_entries = AtomicU64::new(walk.entries);
    let (msg_tx, msg_rx) = mpsc::sync_channel::<WorkerMsg>(workers * 4);
    let enum_outcome: Mutex<Option<Result<MftEnumOutcome>>> = Mutex::new(None);
    let mut writer_error: Option<anyhow::Error> = None;
    let doc_stamps_ref = legacy_doc_stamps.as_ref();

    std::thread::scope(|scope| {
        // Producer thread: streams MFT batches into bounded multi-worker chunks.
        {
            let task_queue = &task_queue;
            let visited_roots = &visited_roots;
            let enum_outcome = &enum_outcome;
            let req_ref = &req;
            scope.spawn(move || {
                platform::set_background_thread_priority();
                let mut staging = Vec::with_capacity(MFT_WORKER_CHUNK_SIZE);
                let res = provider.enumerate_volume_batches(req_ref, cancel_flag, &mut |batch| {
                    for candidate in batch {
                        if cancel_flag.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let Some(effective) =
                            rebase_to_matching_root(&candidate.path, target_roots)
                        else {
                            continue;
                        };
                        if visited_roots.contains(&effective) {
                            continue;
                        }
                        staging.push(MftWorkTask::Candidate {
                            path: effective,
                            is_directory: candidate.is_directory,
                        });
                        if staging.len() >= MFT_WORKER_CHUNK_SIZE {
                            let to_push = std::mem::replace(
                                &mut staging,
                                Vec::with_capacity(MFT_WORKER_CHUNK_SIZE),
                            );
                            if !task_queue.push_chunk(to_push, cancel_flag) {
                                return Ok(());
                            }
                        }
                    }
                    Ok(())
                });
                match &res {
                    Ok(MftEnumOutcome::Completed(_)) => {
                        if !staging.is_empty() {
                            let _ = task_queue.push_chunk(staging, cancel_flag);
                        }
                        task_queue.finish_producer();
                    }
                    _ => {
                        task_queue.abort();
                    }
                }
                *enum_outcome.lock().unwrap() = Some(res);
            });
        }

        // Parallel directory-listing & leaf-inspection worker pool.
        for _ in 0..workers {
            let task_queue = &task_queue;
            let shared_ancestor_cache = &shared_ancestor_cache;
            #[cfg(any(unix, windows))]
            let seen_directories = &seen_directories;
            let shared_entries = &shared_entries;
            let coverage = walk.coverage;
            let progress = walk.progress;
            let msg_tx = msg_tx.clone();
            scope.spawn(move || {
                platform::set_background_thread_priority();
                #[cfg(target_os = "macos")]
                let _io = match platform::NoMaterialization::enter() {
                    Ok(guard) => guard,
                    Err(err) => {
                        task_queue.abort();
                        let _ = msg_tx.send(WorkerMsg::Failed(err));
                        return;
                    }
                };
                let mut stats = ScanStats::default();
                let mut readable_roots = 0usize;
                let mut scratch = Vec::new();
                let mut local_batch = Vec::with_capacity(WORKER_BATCH);
                let mut local_ancestor_cache: HashMap<PathBuf, MftAncestorVerdict> = HashMap::new();
                let mut lazy_conn = None;
                let mut doc_env = DocumentReadEnv::Parallel {
                    database: &coverage.database,
                    doc_stamps: doc_stamps_ref,
                    lazy_conn: &mut lazy_conn,
                };
                #[cfg(any(unix, windows))]
                let mut deduper = DirDeduper::Shared(seen_directories);
                #[cfg(not(any(unix, windows)))]
                let mut deduper = DirDeduper(std::marker::PhantomData);

                let bump_progress = |shared_entries: &AtomicU64| {
                    let count = shared_entries.fetch_add(1, Ordering::Relaxed);
                    if let Some(progress) = progress
                        && (count <= 16 || count.is_multiple_of(64))
                    {
                        progress.entries(count);
                    }
                };

                while let Some(chunk) = task_queue.pop_chunk(cancel_flag) {
                    for work in chunk {
                        if cancel_flag.load(Ordering::Acquire) {
                            task_queue.abort();
                            return;
                        }
                        match work {
                            MftWorkTask::RootChild { root_target, task } => {
                                bump_progress(shared_entries);
                                let outcome = match visit_entry(
                                    coverage,
                                    &root_target,
                                    task.0,
                                    task.1,
                                    task.2,
                                    false,
                                    task.3,
                                    &mut doc_env,
                                    &mut deduper,
                                    &mut scratch,
                                    &mut stats,
                                    &mut readable_roots,
                                    &mut local_batch,
                                ) {
                                    Ok(out) => out,
                                    Err(err) => {
                                        task_queue.abort();
                                        let _ = msg_tx.send(WorkerMsg::Failed(err));
                                        return;
                                    }
                                };
                                if (outcome.flush_document || local_batch.len() >= WORKER_BATCH)
                                    && msg_tx
                                        .send(WorkerMsg::Batch(std::mem::replace(
                                            &mut local_batch,
                                            Vec::with_capacity(WORKER_BATCH),
                                        )))
                                        .is_err()
                                {
                                    task_queue.abort();
                                    return;
                                }
                            }
                            MftWorkTask::Candidate {
                                path: effective,
                                is_directory,
                            } => {
                                if !coverage.allows(&effective) {
                                    stats.skipped += 1;
                                    continue;
                                }
                                if let Some(has_gap) = check_mft_ancestors_cached(
                                    coverage,
                                    &effective,
                                    &mut local_ancestor_cache,
                                    shared_ancestor_cache,
                                    &mut stats,
                                    &mut local_batch,
                                ) {
                                    if has_gap
                                        && local_batch.len() >= WORKER_BATCH
                                        && msg_tx
                                            .send(WorkerMsg::Batch(std::mem::replace(
                                                &mut local_batch,
                                                Vec::with_capacity(WORKER_BATCH),
                                            )))
                                            .is_err()
                                    {
                                        task_queue.abort();
                                        return;
                                    }
                                    continue;
                                }
                                bump_progress(shared_entries);
                                let prev_bulk = stats.bulk_directories;
                                let prev_fallback = stats.fallback_directories;
                                let outcome = match visit_entry(
                                    coverage,
                                    Path::new(""),
                                    effective.clone(),
                                    false,
                                    is_directory,
                                    is_directory,
                                    None,
                                    &mut doc_env,
                                    &mut deduper,
                                    &mut scratch,
                                    &mut stats,
                                    &mut readable_roots,
                                    &mut local_batch,
                                ) {
                                    Ok(out) => out,
                                    Err(err) => {
                                        task_queue.abort();
                                        let _ = msg_tx.send(WorkerMsg::Failed(err));
                                        return;
                                    }
                                };
                                if is_directory {
                                    if !outcome.pushed_gap
                                        && (stats.bulk_directories > prev_bulk
                                            || stats.fallback_directories > prev_fallback)
                                    {
                                        record_mft_ancestor_verdict(
                                            effective,
                                            MftAncestorVerdict::Allowed,
                                            &mut local_ancestor_cache,
                                            shared_ancestor_cache,
                                        );
                                    } else if outcome.pushed_gap {
                                        record_mft_ancestor_verdict(
                                            effective.clone(),
                                            MftAncestorVerdict::Unreadable(effective),
                                            &mut local_ancestor_cache,
                                            shared_ancestor_cache,
                                        );
                                    }
                                }
                                if (outcome.flush_document || local_batch.len() >= WORKER_BATCH)
                                    && msg_tx
                                        .send(WorkerMsg::Batch(std::mem::replace(
                                            &mut local_batch,
                                            Vec::with_capacity(WORKER_BATCH),
                                        )))
                                        .is_err()
                                {
                                    task_queue.abort();
                                    return;
                                }
                                for leaf_task in outcome.files.into_iter().chain(outcome.dirs) {
                                    if cancel_flag.load(Ordering::Acquire) {
                                        task_queue.abort();
                                        return;
                                    }
                                    // The MFT graph supplies subdirectories directly; inspect
                                    // only immediate leaf entries (plus uncached fallback entries).
                                    if leaf_task.3.as_ref().is_some_and(|info| info.directory) {
                                        continue;
                                    }
                                    bump_progress(shared_entries);
                                    let leaf_outcome = match visit_entry(
                                        coverage,
                                        Path::new(""),
                                        leaf_task.0,
                                        leaf_task.1,
                                        leaf_task.2,
                                        false,
                                        leaf_task.3,
                                        &mut doc_env,
                                        &mut deduper,
                                        &mut scratch,
                                        &mut stats,
                                        &mut readable_roots,
                                        &mut local_batch,
                                    ) {
                                        Ok(out) => out,
                                        Err(err) => {
                                            task_queue.abort();
                                            let _ = msg_tx.send(WorkerMsg::Failed(err));
                                            return;
                                        }
                                    };
                                    if (leaf_outcome.flush_document
                                        || local_batch.len() >= WORKER_BATCH)
                                        && msg_tx
                                            .send(WorkerMsg::Batch(std::mem::replace(
                                                &mut local_batch,
                                                Vec::with_capacity(WORKER_BATCH),
                                            )))
                                            .is_err()
                                    {
                                        task_queue.abort();
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                if !local_batch.is_empty() && msg_tx.send(WorkerMsg::Batch(local_batch)).is_err() {
                    task_queue.abort();
                    return;
                }
                let _ = msg_tx.send(WorkerMsg::Done {
                    stats,
                    readable_roots,
                });
            });
        }
        drop(msg_tx);

        for msg in msg_rx {
            if cancel_flag.load(Ordering::Acquire) {
                task_queue.abort();
                break;
            }
            match msg {
                WorkerMsg::Batch(items) => {
                    for item in items {
                        let flush_doc = matches!(
                            item,
                            Pending::Item {
                                legacy: Some(_),
                                ..
                            }
                        );
                        walk.pending.push(item);
                        if (flush_doc || walk.pending.len() >= WRITE_BATCH)
                            && let Err(err) = walk.flush()
                        {
                            task_queue.abort();
                            writer_error = Some(err);
                            break;
                        }
                    }
                    if writer_error.is_some() {
                        break;
                    }
                }
                WorkerMsg::Done {
                    stats,
                    readable_roots,
                } => {
                    walk.stats.skipped += stats.skipped;
                    walk.stats.entries_unreadable += stats.entries_unreadable;
                    walk.stats.bulk_directories += stats.bulk_directories;
                    walk.stats.fallback_directories += stats.fallback_directories;
                    walk.stats.provider_metadata_only += stats.provider_metadata_only;
                    walk.stats.placeholders += stats.placeholders;
                    walk.stats.documents_not_read += stats.documents_not_read;
                    walk.readable_roots += readable_roots;
                }
                WorkerMsg::Failed(err) => {
                    task_queue.abort();
                    if writer_error.is_none() {
                        writer_error = Some(err);
                    }
                    break;
                }
            }
        }
    });

    walk.entries = shared_entries.load(Ordering::Relaxed);
    #[cfg(any(unix, windows))]
    {
        walk.seen_directories = seen_directories.into_inner().unwrap();
    }

    if let Some(err) = writer_error {
        return Err(err);
    }
    if cancel_flag.load(Ordering::Acquire) {
        return Ok(MftVolumeIngestOutcome::Cancelled);
    }

    let enum_res = enum_outcome
        .into_inner()
        .unwrap()
        .expect("MFT producer thread always records outcome")?;

    let summary = match enum_res {
        MftEnumOutcome::Completed(summary) => summary,
        MftEnumOutcome::Fallback { reason } => {
            return Ok(MftVolumeIngestOutcome::Fallback { reason });
        }
        MftEnumOutcome::Cancelled => return Ok(MftVolumeIngestOutcome::Cancelled),
    };

    walk.flush()?;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let removed = if walk.cold {
        0
    } else {
        for root in target_roots {
            mark_stale(&tx, root, true)?;
        }
        purge(&tx)?
    };
    let hidden = hide_unverified(&tx)?;
    walk.stats.entries_visited = walk.entries;
    let changed = walk.changed || removed != 0 || hidden != 0;
    crate::name_fast::prune_item_delta(&tx)?;
    tx.commit()?;

    Ok(MftVolumeIngestOutcome::Completed {
        outcome: ApplyChangesOutcome {
            stats: walk.stats,
            changed,
            unreadable_paths: walk.unreadable_paths,
            unreadable_overflow: walk.unreadable_overflow,
            readable_roots: walk.readable_roots,
        },
        summary,
    })
}

/// Atomically commits a completed Windows scan in ONE SQLite transaction in the strict order:
/// `scan` metadata -> `watch_win_usn_v2` volume checkpoints -> clear `watch_win_initial_build_v1`.
/// Writing checkpoints strictly AFTER `info.scan` guarantees the invalidation triggers in
/// `src/watch/windows.rs` never erase freshly verified checkpoints.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_scan_with_windows_checkpoints(
    conn: &mut Connection,
    coverage: &Coverage,
    stats: &ScanStats,
    total_entries: u64,
    readable_roots: usize,
    manual: bool,
    checkpoints: &std::collections::BTreeMap<u8, crate::watch::windows::VolumeCheckpoint>,
    progress: Option<&ScanProgressReporter>,
) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if let Some(progress) = progress {
        progress.phase(ScanPhase::Finalizing, total_entries, Some(total_entries));
    }
    let failed = manual && readable_roots == 0;
    if failed {
        tx.execute("INSERT OR IGNORE INTO unverified SELECT id FROM item", [])?;
    }
    hide_unverified(&tx)?;
    if !failed
        && readable_roots >= coverage.scope.roots.len()
        && stats.entries_unreadable == 0
        && let Some(saved_at) = epoch_seconds()
    {
        write_info(
            &tx,
            "walk_sample",
            &WalkSample {
                entries: total_entries,
                saved_at,
            },
        )?;
    } else {
        tx.execute("DELETE FROM info WHERE key='walk_sample'", [])?;
    }
    let prior_scan: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM info WHERE key='scan')",
        [],
        |r| r.get(0),
    )?;
    // 1. Write scan completion metadata (triggers delete stale checkpoints).
    if !failed || prior_scan {
        write_info(&tx, "scan", stats)?;
    }
    if !failed && let Some(now) = epoch_seconds() {
        write_info(&tx, "watch_reconciled_at", &now)?;
    }
    crate::name_fast::prune_item_delta(&tx)?;
    // 2. Write verified per-volume USN checkpoints AFTER `info.scan`.
    if !failed {
        crate::watch::windows::save_volume_checkpoints(&tx, &coverage.scope, checkpoints)?;
        // 3. Clear persistent `building` marker inside the exact same transaction.
        crate::watch::windows::clear_building_state(&tx)?;
    }
    tx.commit()?;
    if failed {
        bail!(
            "none of the requested roots could be enumerated; unverified records were retained and hidden"
        );
    }
    if let Err(error) = conn.execute_batch(crate::name_fast::CREATE_NAME_ORDER) {
        eprintln!("lumen: could not build name ordering index: {error}");
    }
    let _ = conn.execute_batch(crate::CREATE_ITEM_UNVERIFIED);
    crate::name_fast::install_han_ending(conn);
    if let Some(progress) = progress {
        progress.phase(ScanPhase::Done, total_entries, Some(total_entries));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn apply_changes_tracked(
    conn: &mut Connection,
    coverage: &Coverage,
    targets: std::collections::BTreeMap<PathBuf, bool>,
) -> Result<ApplyChangesOutcome> {
    #[cfg(target_os = "macos")]
    let _io = platform::NoMaterialization::enter()?;
    begin(conn)?.commit()?;
    let mut walk = Walk::new(conn, coverage);
    let mut checked = Vec::new();
    for (path, recurse) in &targets {
        if path
            .ancestors()
            .skip(1)
            .any(|parent| targets.get(parent) == Some(&true))
        {
            continue;
        }
        let is_root = coverage.scope.roots.iter().any(|r| r == path);
        let subtree = walk.visit(path, is_root, *recurse)?;
        if subtree {
            // An explicit nested root may be reachable only by starting at
            // that root. Include the event target: it may itself be opaque.
            for root in &coverage.scope.roots {
                if root != path
                    && root.starts_with(path)
                    && root
                        .ancestors()
                        .skip(1)
                        .take_while(|p| p.starts_with(path))
                        .any(|p| opaque_package(p) || !coverage.allows(p))
                {
                    walk.visit(root, true, true)?;
                }
            }
        }
        checked.push((path, subtree));
    }
    walk.flush()?;
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    for (path, subtree) in checked {
        mark_stale(&tx, path, subtree)?;
    }
    let removed = purge(&tx)?;
    let hidden = hide_unverified(&tx)?;
    walk.stats.entries_visited = walk.entries;
    let (stats, changed) = (walk.stats, walk.changed || removed != 0 || hidden != 0);
    crate::name_fast::prune_item_delta(&tx)?;
    tx.commit()?;
    Ok(ApplyChangesOutcome {
        stats,
        changed,
        unreadable_paths: walk.unreadable_paths,
        unreadable_overflow: walk.unreadable_overflow,
        readable_roots: walk.readable_roots,
    })
}

fn begin(conn: &mut Connection) -> Result<Transaction<'_>> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS observed(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS stale(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS unverified(id INTEGER PRIMARY KEY);",
    )?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("DELETE FROM observed; DELETE FROM stale; DELETE FROM unverified;")?;
    Ok(tx)
}

fn write_info(tx: &Transaction<'_>, key: &str, value: &impl serde::Serialize) -> Result<()> {
    tx.execute(
        "INSERT INTO info(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

#[cfg(any(target_os = "macos", windows, test))]
fn mark_stale(tx: &Transaction<'_>, path: &Path, subtree: bool) -> Result<()> {
    if let Some(path) = path.to_str() {
        if subtree {
            // With the default binary collation, child_prefix_bounds covers
            // exactly the descendants, excluding similarly prefixed siblings.
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO stale SELECT id FROM item
                 WHERE (path=?1 OR (path>=?2 AND path<?3)) AND id NOT IN (SELECT id FROM observed)
                 AND id NOT IN (SELECT id FROM unverified)",
            )?;
            for (lo, hi) in crate::child_prefix_bounds(path) {
                stmt.execute(params![path, lo, hi])?;
            }
        } else {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO stale SELECT id FROM item
                 WHERE path=? AND id NOT IN (SELECT id FROM observed)
                 AND id NOT IN (SELECT id FROM unverified)",
            )?
            .execute([path])?;
        }
    }
    Ok(())
}

fn hide_unverified(tx: &Transaction<'_>) -> Result<usize> {
    Ok(tx.execute(
        "UPDATE item SET availability='unverified' WHERE id IN (SELECT id FROM unverified)
         AND availability<>'unverified'",
        [],
    )?)
}

fn purge(tx: &Transaction<'_>) -> Result<usize> {
    tx.execute_batch(
        "DELETE FROM stale WHERE id IN (SELECT id FROM unverified) OR id IN (SELECT id FROM observed);
         INSERT INTO name_fts(name_fts, rowid, name, full, initials, searchable_path)
           SELECT 'delete', id, name, full, initials, searchable_path FROM item WHERE id IN (SELECT id FROM stale);
         INSERT INTO content_fts(content_fts, rowid, normalized)
           SELECT 'delete', id, normalized FROM document WHERE id IN (SELECT id FROM stale);
         DELETE FROM content_cjk_bigram WHERE doc_id IN (SELECT id FROM stale);
         DELETE FROM document WHERE id IN (SELECT id FROM stale);
         DELETE FROM document_state WHERE id IN (SELECT id FROM stale);",
    )?;
    Ok(tx.execute("DELETE FROM item WHERE id IN (SELECT id FROM stale)", [])?)
}

const WRITE_BATCH: usize = 5000;
const WORKER_BATCH: usize = 1024;
const WALK_CACHE_CAP: usize = 4096;
const MAX_TRACKED_UNREADABLE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Directory,
    File,
    Other,
}

impl ItemKind {
    fn from_str(raw: &str) -> Self {
        match raw {
            "directory" => Self::Directory,
            "file" => Self::File,
            _ => Self::Other,
        }
    }

    fn from_bool(directory: bool) -> Self {
        if directory {
            Self::Directory
        } else {
            Self::File
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Avail {
    Local,
    ProviderMetadataOnly,
    Placeholder,
    Unverified,
    Other,
}

impl Avail {
    fn from_str(raw: &str) -> Self {
        match raw {
            "local" => Self::Local,
            "provider_metadata_only" => Self::ProviderMetadataOnly,
            "placeholder" => Self::Placeholder,
            "unverified" => Self::Unverified,
            _ => Self::Other,
        }
    }
}

struct ExistingEntry {
    id: i64,
    kind: ItemKind,
    availability: Avail,
    mtime: i64,
    seen: bool,
}

enum Pending {
    Item {
        path: PathBuf,
        directory: bool,
        availability: &'static str,
        mtime: i64,
        size_bytes: i64,
        legacy: Option<Box<LegacyDocument>>,
        content: Option<crate::content::Observation>,
        image: Option<crate::image_search::Observation>,
    },
    Gap {
        path: PathBuf,
        retry: PathBuf,
    },
}

fn push_gap(pending: &mut Vec<Pending>, path: PathBuf, retry: PathBuf) {
    pending.push(Pending::Gap { path, retry });
}

fn record_unreadable_path(tracked: &mut Vec<PathBuf>, overflow: &mut bool, candidate: &Path) {
    if *overflow {
        return;
    }
    if tracked
        .iter()
        .any(|existing| candidate.starts_with(existing))
    {
        return;
    }
    tracked.retain(|existing| !existing.starts_with(candidate));
    if tracked.len() >= MAX_TRACKED_UNREADABLE {
        *overflow = true;
        return;
    }
    tracked.push(candidate.to_path_buf());
}

enum LegacyDocument {
    Current,
    Unreadable,
    Empty,
    Extracted {
        stamp: String,
        restamp: bool,
        text: crate::content::Extracted,
    },
}

struct Walk<'a> {
    conn: &'a Connection,
    pending: Vec<Pending>,
    scratch: Vec<u64>,
    coverage: &'a Coverage,
    stats: ScanStats,
    cold: bool,
    need_retire: bool,
    has_image_embeddings: bool,
    entries: u64,
    progress: Option<&'a ScanProgressReporter>,
    readable_roots: usize,
    changed: bool,
    #[cfg(any(unix, windows))]
    seen_directories: HashSet<DirKey>,
    existing: Option<HashMap<String, ExistingEntry>>,
    pinyin: HashMap<String, (String, String)>,
    parent_norm: HashMap<String, String>,
    unreadable_paths: Vec<PathBuf>,
    unreadable_overflow: bool,
}

#[cfg(unix)]
type DirKey = (u64, u64);
#[cfg(windows)]
type DirKey = (u64, u128);

/// Normalize `path_text` using a directory prefix cache whenever `path_text`
/// equals `<parent_prefix><display>` and `<parent_prefix>` ends with a path
/// separator (`/` or `\`). Guaranteed identical to `norm(path_text)` because
/// ASCII `/` and `\` are `CCC=0` NFKC boundaries.
fn normalize_path(
    parent_norm: &mut HashMap<String, String>,
    path_text: &str,
    display: &str,
    name_norm: &str,
) -> String {
    if let Some(prefix) = path_text.strip_suffix(display)
        && prefix.ends_with(['/', '\\'])
    {
        let parent = if let Some(cached) = parent_norm.get(prefix) {
            cached.as_str()
        } else {
            if parent_norm.len() >= WALK_CACHE_CAP {
                parent_norm.clear();
            }
            parent_norm
                .entry(prefix.to_owned())
                .or_insert_with(|| norm(prefix))
                .as_str()
        };
        let mut out = String::with_capacity(parent.len() + name_norm.len());
        out.push_str(parent);
        out.push_str(name_norm);
        return out;
    }
    norm(path_text)
}

fn prewarm_pinyin(
    pinyin: &mut HashMap<String, (String, String)>,
    existing: Option<&HashMap<String, ExistingEntry>>,
    cold: bool,
    pending: &[Pending],
) {
    let mut seen_displays = HashSet::new();
    let mut uncached = Vec::new();
    for entry in pending {
        let Pending::Item { path, .. } = entry else {
            continue;
        };
        let Some(path_text) = path.to_str() else {
            continue;
        };
        let display = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path_text);
        if display.is_ascii() || pinyin.contains_key(display) {
            continue;
        }
        if !cold && existing.is_some_and(|map| map.contains_key(path_text)) {
            continue;
        }
        if seen_displays.insert(display) {
            uncached.push(display);
        }
    }
    if uncached.is_empty() {
        return;
    }
    if pinyin.len() + uncached.len() > WALK_CACHE_CAP * 2 {
        pinyin.clear();
    }
    let batch = platform::pinyin_batch(&uncached);
    for (display, pair) in uncached.into_iter().zip(batch) {
        pinyin.insert(display.to_owned(), pair);
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_item_with_stmt(
    tx: &Connection,
    insert_stmt: &mut rusqlite::CachedStatement<'_>,
    fts_stmt: Option<&mut rusqlite::CachedStatement<'_>>,
    pinyin: &mut HashMap<String, (String, String)>,
    parent_norm: &mut HashMap<String, String>,
    changed_flag: &mut bool,
    path: &str,
    display: &str,
    kind: &str,
    availability: &str,
    mtime: i64,
) -> Result<Option<i64>> {
    let (full, initials) = if display.is_ascii() {
        ("", "")
    } else {
        if !pinyin.contains_key(display) {
            if pinyin.len() >= WALK_CACHE_CAP {
                pinyin.clear();
            }
            pinyin.insert(display.to_owned(), platform::pinyin(display));
        }
        let (full, initials) = &pinyin[display];
        (full.as_str(), initials.as_str())
    };
    let name = norm(display);
    let searchable_path = normalize_path(parent_norm, path, display, &name);
    let changed = insert_stmt.execute(params![
        path,
        display,
        kind,
        availability,
        name,
        full,
        initials,
        searchable_path,
        mtime
    ])?;
    if changed == 0 {
        return Ok(None);
    }
    *changed_flag = true;
    let id = tx.last_insert_rowid();
    if let Some(fts_stmt) = fts_stmt {
        fts_stmt.execute(params![id, name, full, initials, searchable_path])?;
    }
    Ok(Some(id))
}

fn apply_document_in_tx(
    tx: &Connection,
    stats: &mut ScanStats,
    changed: &mut bool,
    id: i64,
    document: &LegacyDocument,
) -> Result<()> {
    match document {
        LegacyDocument::Current => stats.documents += 1,
        LegacyDocument::Unreadable => unreachable!("staged as an access gap"),
        LegacyDocument::Empty => {
            *changed |= remove_document(tx, id)?;
            stats.documents_not_read += 1;
        }
        LegacyDocument::Extracted {
            stamp,
            restamp,
            text,
        } => {
            let unchanged_legacy = *restamp
                && tx
                    .prepare_cached("SELECT EXISTS(SELECT 1 FROM document WHERE id=? AND body=?)")?
                    .query_row(params![id, text.body], |r| r.get::<_, bool>(0))?;
            if unchanged_legacy {
                store_document_state(tx, id, stamp, &text.pages)?;
            } else {
                *changed |= save_document(tx, id, stamp, text)?;
            }
            stats.documents += 1;
        }
    }
    Ok(())
}

enum DocumentReadEnv<'a> {
    Conn(&'a Connection),
    Parallel {
        database: &'a Path,
        doc_stamps: Option<&'a HashMap<String, String>>,
        lazy_conn: &'a mut Option<Connection>,
    },
}

impl<'a> DocumentReadEnv<'a> {
    fn prepare_explicit(
        &mut self,
        coverage: &Coverage,
        path: &Path,
        meta: Option<&fs::Metadata>,
        kind: DocumentKind,
    ) -> Result<Option<crate::content::Observation>> {
        match self {
            Self::Conn(conn) => crate::content::prepare(conn, coverage, path, meta, kind),
            Self::Parallel {
                database,
                lazy_conn,
                ..
            } => {
                let conn = match lazy_conn {
                    Some(conn) => conn,
                    None => {
                        let opened = super::open_read(database)?;
                        lazy_conn.insert(opened)
                    }
                };
                crate::content::prepare(conn, coverage, path, meta, kind)
            }
        }
    }

    fn previous_doc_stamp(&self, path_text: &str) -> Result<Option<String>> {
        match self {
            Self::Conn(conn) => Ok(conn
                .prepare_cached(
                    "SELECT ds.stamp FROM item i JOIN document_state ds ON i.id=ds.id WHERE i.path=?",
                )?
                .query_row([path_text], |r| r.get(0))
                .optional()?),
            Self::Parallel { doc_stamps, .. } => {
                Ok(doc_stamps.and_then(|map| map.get(path_text).cloned()))
            }
        }
    }

    fn non_recursive_prior(&self, path_text: &str) -> Result<Option<(String, String)>> {
        match self {
            Self::Conn(conn) => Ok(conn
                .prepare_cached("SELECT kind,availability FROM item WHERE path=?")?
                .query_row([path_text], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?),
            Self::Parallel { .. } => unreachable!("parallel reconcile always sets recurse=true"),
        }
    }
}

#[cfg(any(unix, windows))]
enum DirDeduper<'a> {
    Local(&'a mut HashSet<DirKey>),
    Shared(&'a Mutex<HashSet<DirKey>>),
}

#[cfg(any(unix, windows))]
impl DirDeduper<'_> {
    fn insert(&mut self, key: DirKey) -> bool {
        match self {
            Self::Local(set) => set.insert(key),
            Self::Shared(mutex) => mutex.lock().unwrap().insert(key),
        }
    }
}

#[cfg(not(any(unix, windows)))]
struct DirDeduper<'a>(std::marker::PhantomData<&'a ()>);

type StackTask = (PathBuf, bool, bool, Option<platform::FastInfo>);

struct VisitOutcome {
    subtree: bool,
    pushed_gap: bool,
    flush_document: bool,
    dirs: Vec<StackTask>,
    files: Vec<StackTask>,
}

fn check_ancestors(
    coverage: &Coverage,
    target: &Path,
    is_root: bool,
    stats: &mut ScanStats,
    pending: &mut Vec<Pending>,
) -> Option<bool> {
    let deepest_root = (!is_root)
        .then(|| {
            coverage
                .scope
                .roots
                .iter()
                .filter(|root| target.starts_with(root))
                .max_by_key(|root| root.as_os_str().len())
                .map(PathBuf::as_path)
        })
        .flatten();
    let mut parents: Vec<_> = target.ancestors().skip(1).collect();
    while let Some(parent) = parents.pop() {
        match fs::symlink_metadata(parent) {
            Ok(meta)
                if meta.is_dir()
                    && !platform::is_disallowed_reparse_entry(parent, &meta)
                    && platform::availability(parent, &meta) != "placeholder" =>
            {
                if deepest_root.is_some_and(|root| parent != root && parent.starts_with(root))
                    && crate::filter_policy::is_cachedir_tag_dir(parent)
                {
                    return Some(false);
                }
            }
            Ok(_) => return Some(false),
            Err(error) => {
                if !confirmed_absent(&error) {
                    stats.entries_unreadable += 1;
                    let retry = if coverage.allows(parent) {
                        parent.to_path_buf()
                    } else {
                        target.to_owned()
                    };
                    push_gap(pending, target.to_owned(), retry);
                    return Some(true);
                } else if is_root {
                    stats.entries_unreadable += 1;
                }
                return Some(false);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn visit_entry(
    coverage: &Coverage,
    target: &Path,
    path: PathBuf,
    is_root: bool,
    recurse: bool,
    include_directories: bool,
    cached: Option<platform::FastInfo>,
    doc_env: &mut DocumentReadEnv<'_>,
    deduper: &mut DirDeduper<'_>,
    scratch: &mut Vec<u64>,
    stats: &mut ScanStats,
    readable_roots: &mut usize,
    pending: &mut Vec<Pending>,
) -> Result<VisitOutcome> {
    let mut out = VisitOutcome {
        subtree: false,
        pushed_gap: false,
        flush_document: false,
        dirs: Vec::new(),
        files: Vec::new(),
    };
    if !coverage.allows(&path) {
        stats.skipped += 1;
        return Ok(out);
    }
    let mut symlink_entry: Option<(fs::Metadata, ResolvedSymlink)> = None;
    let metadata = match cached {
        Some(platform::FastInfo {
            directory: false, ..
        }) => None,
        #[cfg(windows)]
        Some(platform::FastInfo {
            directory: true, ..
        }) if coverage.external.is_none() => None,
        _ => match fs::symlink_metadata(&path) {
            Ok(m)
                if (m.is_file() || m.is_dir())
                    && !platform::is_disallowed_reparse_entry(&path, &m) =>
            {
                Some(m)
            }
            Ok(m) if platform::is_allowed_symlink(&path, &m) && coverage.external.is_none() => {
                match resolve_one_level_symlink(&path) {
                    Some(resolved)
                        if !coverage
                            .scope
                            .deny
                            .iter()
                            .any(|rule| platform::denied_by(&resolved.target, rule))
                            && !coverage.scope.is_sensitive_excluded(&resolved.target)
                            && !coverage.scope.is_traversal_ancestor(&resolved.target)
                            && !coverage.scope.filename_filter.excludes(
                                &resolved.target,
                                resolved.metadata.is_dir(),
                                &coverage.scope.roots,
                            ) =>
                    {
                        symlink_entry = Some((m, resolved));
                        None
                    }
                    _ => {
                        stats.skipped += 1;
                        out.subtree |= path == target;
                        return Ok(out);
                    }
                }
            }
            Ok(_) => {
                stats.skipped += 1;
                out.subtree |= path == target;
                return Ok(out);
            }
            Err(error) => {
                if !confirmed_absent(&error) {
                    stats.entries_unreadable += 1;
                    push_gap(pending, path.clone(), path.clone());
                    out.pushed_gap = true;
                } else if is_root {
                    stats.entries_unreadable += 1;
                }
                out.subtree |= path == target;
                return Ok(out);
            }
        },
    };
    if let Some(boundary) = &coverage.external {
        let same_device = |entry_path: &Path, meta: &fs::Metadata| {
            metadata_dev(meta)
                .or_else(|| platform::volume_serial(entry_path))
                .zip(boundary.device())
                .is_some_and(|(a, b)| a == b)
        };
        let on_device = match (&metadata, &symlink_entry) {
            (Some(meta), _) => same_device(&path, meta),
            (None, Some((link_meta, resolved))) => {
                same_device(&path, link_meta) && same_device(&resolved.target, &resolved.metadata)
            }
            (None, None) => false,
        };
        if !on_device {
            stats.skipped += 1;
            return Ok(out);
        }
    }
    let is_symlink = symlink_entry.is_some();
    let (directory, availability) = match (&metadata, &symlink_entry) {
        (Some(meta), _) => (meta.is_dir(), platform::availability(&path, meta)),
        (None, Some((link_meta, resolved))) => (
            resolved.metadata.is_dir(),
            symlink_availability(platform::availability(&path, link_meta), resolved),
        ),
        (None, None) => {
            let fast = cached.as_ref().unwrap();
            (fast.directory, platform::classify(&path, fast.dataless))
        }
    };
    // An MFT parent listing supplies leaf names only. If the bulk API
    // lacked a type, use this same metadata lookup to leave real directories
    // to their own FRN, without another stat or a second traversal.
    if !include_directories && directory && !is_symlink {
        return Ok(out);
    }
    if coverage
        .scope
        .filename_filter
        .excludes(&path, directory, &coverage.scope.roots)
        || (directory
            && !is_root
            && !is_symlink
            && availability != "placeholder"
            && crate::filter_policy::is_cachedir_tag_dir(&path))
    {
        stats.skipped += 1;
        out.subtree = path == target;
        return Ok(out);
    }
    if availability == "placeholder" {
        stats.placeholders += 1;
    } else if availability == "provider_metadata_only" {
        stats.provider_metadata_only += 1;
    }
    let Some(path_text) = path.to_str() else {
        stats.skipped += 1;
        return Ok(out);
    };
    let opaque = directory
        && (opaque_package(&path)
            || (!is_root && availability != "placeholder" && crate::is_python_venv_dir(&path)));
    let mut descend =
        recurse && directory && !is_symlink && availability != "placeholder" && !opaque;
    if !recurse
        && directory
        && !is_symlink
        && availability != "placeholder"
        && !opaque
        && coverage.visible_entry_path(&path)
    {
        let prior = doc_env.non_recursive_prior(path_text)?;
        // New, replaced, or re-materialized directory, even if
        // the notification described only the directory itself.
        descend = prior
            .as_ref()
            .is_none_or(|(kind, old)| kind != "directory" || old != availability);
    }
    if coverage.visible_entry_path(&path) {
        let mut legacy = None;
        let mut content = None;
        let explicit = coverage.scope.content_roots.is_some();
        let resident = resident_content_availability(availability, explicit);
        let content_file = !directory && !is_symlink && coverage.permits_content(&path);
        if content_file
            && let Some(kind) = crate::content::eligible_kind(coverage, &path)
            && (resident || !explicit)
        {
            // Bulk enumeration omits document version metadata. Fetch
            // it here, before the pending batch can acquire a write lock.
            let fetched;
            let meta = match (resident, metadata.as_ref()) {
                (true, Some(meta)) => Some(meta),
                (true, None) => match fs::symlink_metadata(&path) {
                    Ok(meta) => {
                        fetched = meta;
                        Some(&fetched)
                    }
                    Err(error) if confirmed_absent(&error) => None,
                    Err(_) => {
                        stats.entries_unreadable += 1;
                        push_gap(pending, path.clone(), path);
                        out.pushed_gap = true;
                        return Ok(out);
                    }
                },
                _ => None,
            }
            .filter(|meta| {
                meta.is_file()
                    && !platform::is_disallowed_reparse_entry(&path, meta)
                    && resident_content_availability(platform::availability(&path, meta), explicit)
            });
            if !explicit {
                let document = read_document_with_env(coverage, doc_env, &path, meta, kind)?;
                if matches!(document, LegacyDocument::Unreadable) {
                    stats.documents_not_read += 1;
                    stats.entries_unreadable += 1;
                    push_gap(pending, path.clone(), path);
                    out.pushed_gap = true;
                    return Ok(out);
                }
                legacy = Some(Box::new(document));
            } else if meta.is_some() {
                match doc_env.prepare_explicit(coverage, &path, meta, kind)? {
                    Some(observation) => content = Some(observation),
                    None => {
                        stats.entries_unreadable += 1;
                        push_gap(pending, path.clone(), path);
                        out.pushed_gap = true;
                        return Ok(out);
                    }
                }
            }
        }
        // Do not accumulate extracted document bodies in a metadata batch.
        out.flush_document = legacy.is_some();
        let size_bytes = if directory {
            0
        } else if availability != "local" {
            -1
        } else {
            match (&metadata, &symlink_entry) {
                (Some(meta), _) => i64::try_from(meta.len()).unwrap_or(i64::MAX),
                (None, Some((_, resolved))) => {
                    i64::try_from(resolved.metadata.len()).unwrap_or(i64::MAX)
                }
                (None, None) => cached.as_ref().expect("bulk file metadata").size_bytes,
            }
        };
        let mtime = match (&metadata, &symlink_entry) {
            (Some(meta), _) => mtime_seconds(meta),
            (None, Some((_, resolved))) => mtime_seconds(&resolved.metadata),
            (None, None) => cached.as_ref().expect("bulk file metadata").mtime,
        };
        let image = (content_file
            && explicit
            && resident
            && coverage.scope.content_filter.enable_images
            && crate::image_decode::supported_path(&path))
        .then(|| match &metadata {
            Some(meta) => crate::image_search::Observation::Exact(stamp(meta)),
            None => crate::image_search::Observation::Bulk { mtime, size_bytes },
        });
        pending.push(Pending::Item {
            path: path.clone(),
            directory,
            availability,
            mtime,
            size_bytes,
            legacy,
            content,
            image,
        });
    }
    if path == target {
        out.subtree |=
            descend || opaque || is_symlink || !directory || availability == "placeholder";
        *readable_roots += usize::from(
            is_root && (opaque || is_symlink || !directory) && availability != "placeholder",
        );
    }
    if !descend {
        return Ok(out);
    }
    #[cfg(not(windows))]
    debug_assert!(metadata.is_some());
    #[cfg(unix)]
    {
        let meta = metadata.expect("directory metadata was read");
        if !deduper.insert((meta.dev(), meta.ino())) && !is_root {
            return Ok(out);
        }
    }
    #[cfg(windows)]
    {
        let dir_id = match platform::inspect_windows_directory(&path) {
            Ok(Some(id)) => id,
            Ok(None) => return Ok(out),
            Err(_) => {
                stats.entries_unreadable += 1;
                push_gap(pending, path.clone(), path);
                out.pushed_gap = true;
                return Ok(out);
            }
        };
        if !deduper.insert(dir_id) && !is_root {
            return Ok(out);
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = deduper;
    if coverage.external.is_none()
        && let Some(children) = platform::bulk_children_verified(&path, scratch)
    {
        stats.bulk_directories += 1;
        *readable_roots += usize::from(is_root);
        for (name, info) in children {
            let child = path.join(name);
            if matches!(
                info,
                Some(platform::FastInfo {
                    directory: false,
                    ..
                })
            ) {
                out.files.push((child, false, true, info));
            } else {
                out.dirs.push((child, false, true, info));
            }
        }
    } else {
        stats.fallback_directories += 1;
        match platform::children_on_device(
            &path,
            coverage
                .external
                .as_ref()
                .and_then(|boundary| boundary.device()),
        ) {
            Ok(children) => {
                *readable_roots += usize::from(is_root);
                for name in children {
                    out.dirs.push((path.join(name), false, true, None));
                }
            }
            Err(_) => {
                stats.entries_unreadable += 1;
                push_gap(pending, path.clone(), path);
                out.pushed_gap = true;
            }
        }
    }
    Ok(out)
}

fn walk_workers_for(cpus: usize, on_battery: bool, low_power: bool, background: bool) -> usize {
    if low_power {
        return 1;
    }
    if on_battery {
        return cpus.clamp(1, 2);
    }
    #[cfg(windows)]
    let max_workers = if matches!(platform::memory_tier(), platform::MemoryTier::Low) || background
    {
        4
    } else {
        8
    };
    #[cfg(not(windows))]
    let max_workers = if background { 3 } else { 4 };
    cpus.clamp(2, max_workers)
}

fn walk_workers(background: bool) -> usize {
    let cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(2);
    walk_workers_for(
        cpus,
        platform::on_battery_power(),
        platform::low_power_mode(),
        background,
    )
}

struct WorkQueueState {
    tasks: VecDeque<StackTask>,
    active: usize,
    closed: bool,
}

struct WorkQueue {
    state: Mutex<WorkQueueState>,
    cvar: Condvar,
    needs_work: AtomicBool,
}

impl WorkQueue {
    fn new(roots: &[PathBuf]) -> Self {
        let mut tasks = VecDeque::with_capacity(roots.len());
        for root in roots {
            tasks.push_back((root.clone(), true, true, None));
        }
        Self {
            state: Mutex::new(WorkQueueState {
                tasks,
                active: 0,
                closed: false,
            }),
            cvar: Condvar::new(),
            needs_work: AtomicBool::new(false),
        }
    }

    fn pop(&self) -> Option<StackTask> {
        let mut q = self.state.lock().unwrap();
        loop {
            if let Some(task) = q.tasks.pop_front() {
                q.active += 1;
                self.needs_work.store(q.tasks.len() < 8, Ordering::Relaxed);
                return Some(task);
            }
            if q.active == 0 || q.closed {
                q.closed = true;
                self.cvar.notify_all();
                return None;
            }
            self.needs_work.store(true, Ordering::Relaxed);
            q = self.cvar.wait(q).unwrap();
        }
    }

    fn push_dirs(&self, dirs: impl IntoIterator<Item = StackTask>, workers: usize) {
        let mut q = self.state.lock().unwrap();
        if q.closed {
            return;
        }
        q.tasks.extend(dirs);
        self.needs_work
            .store(q.tasks.len() < workers * 2, Ordering::Relaxed);
        self.cvar.notify_all();
    }

    fn finish_task(&self) {
        let mut q = self.state.lock().unwrap();
        q.active = q.active.saturating_sub(1);
        if q.tasks.is_empty() && q.active == 0 {
            q.closed = true;
            self.cvar.notify_all();
        }
    }

    fn abort(&self) {
        let mut q = self.state.lock().unwrap();
        q.closed = true;
        q.tasks.clear();
        self.cvar.notify_all();
    }
}

enum WorkerMsg {
    Batch(Vec<Pending>),
    Done {
        stats: ScanStats,
        readable_roots: usize,
    },
    Failed(anyhow::Error),
}

fn walk_reconcile_parallel(
    walk: &mut Walk<'_>,
    roots: &[PathBuf],
    doc_stamps: Option<&HashMap<String, String>>,
    background: bool,
    stop: Option<&crate::WatchStop>,
) -> Result<()> {
    let workers = walk_workers(background);
    let queue = WorkQueue::new(roots);
    #[cfg(any(unix, windows))]
    let seen_directories = Mutex::new(std::mem::take(&mut walk.seen_directories));
    let shared_entries = AtomicU64::new(walk.entries);
    let (msg_tx, msg_rx) = mpsc::sync_channel::<WorkerMsg>(workers * 4);
    let mut writer_error: Option<anyhow::Error> = None;

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = &queue;
            #[cfg(any(unix, windows))]
            let seen_directories = &seen_directories;
            let shared_entries = &shared_entries;
            let coverage = walk.coverage;
            let progress = walk.progress;
            let msg_tx = msg_tx.clone();
            scope.spawn(move || {
                if background {
                    platform::set_background_thread_priority();
                }
                #[cfg(target_os = "macos")]
                let _io = match platform::NoMaterialization::enter() {
                    Ok(guard) => guard,
                    Err(err) => {
                        queue.abort();
                        let _ = msg_tx.send(WorkerMsg::Failed(err));
                        return;
                    }
                };
                struct ActiveGuard<'q> {
                    queue: &'q WorkQueue,
                    active: bool,
                }
                impl Drop for ActiveGuard<'_> {
                    fn drop(&mut self) {
                        if self.active {
                            self.queue.finish_task();
                            self.active = false;
                        }
                        if std::thread::panicking() {
                            self.queue.abort();
                        }
                    }
                }
                let mut stats = ScanStats::default();
                let mut readable_roots = 0usize;
                let mut scratch = Vec::new();
                let mut local_batch = Vec::with_capacity(WORKER_BATCH);
                let mut lazy_conn = None;
                let mut doc_env = DocumentReadEnv::Parallel {
                    database: &coverage.database,
                    doc_stamps,
                    lazy_conn: &mut lazy_conn,
                };
                #[cfg(any(unix, windows))]
                let mut deduper = DirDeduper::Shared(seen_directories);
                #[cfg(not(any(unix, windows)))]
                let mut deduper = DirDeduper(std::marker::PhantomData);
                let mut local_files: Vec<StackTask> = Vec::new();
                let mut local_dirs: Vec<StackTask> = Vec::new();

                while let Some(root_or_dir) = queue.pop() {
                    if stop.is_some_and(crate::WatchStop::is_stopped) {
                        queue.abort();
                        return;
                    }
                    let _guard = ActiveGuard {
                        queue,
                        active: true,
                    };
                    let (start_path, start_is_root, start_recurse, start_cached) = root_or_dir;
                    if start_is_root {
                        if !coverage.allows(&start_path) {
                            continue;
                        }
                        if let Some(has_gap) = check_ancestors(
                            coverage,
                            &start_path,
                            true,
                            &mut stats,
                            &mut local_batch,
                        ) {
                            if has_gap
                                && msg_tx
                                    .send(WorkerMsg::Batch(std::mem::replace(
                                        &mut local_batch,
                                        Vec::with_capacity(WORKER_BATCH),
                                    )))
                                    .is_err()
                            {
                                queue.abort();
                                return;
                            }
                            continue;
                        }
                    }
                    let root_target = start_path.clone();
                    local_dirs.push((start_path, start_is_root, start_recurse, start_cached));

                    while let Some((path, is_root, recurse, cached)) =
                        local_files.pop().or_else(|| local_dirs.pop())
                    {
                        if stop.is_some_and(crate::WatchStop::is_stopped) {
                            queue.abort();
                            return;
                        }
                        let count = shared_entries.fetch_add(1, Ordering::Relaxed);
                        if let Some(progress) = progress
                            && (count <= 16 || count.is_multiple_of(64))
                        {
                            progress.entries(count);
                        }
                        let target = if is_root { &root_target } else { Path::new("") };
                        let outcome = match visit_entry(
                            coverage,
                            target,
                            path,
                            is_root,
                            recurse,
                            true,
                            cached,
                            &mut doc_env,
                            &mut deduper,
                            &mut scratch,
                            &mut stats,
                            &mut readable_roots,
                            &mut local_batch,
                        ) {
                            Ok(outcome) => outcome,
                            Err(err) => {
                                queue.abort();
                                let _ = msg_tx.send(WorkerMsg::Failed(err));
                                return;
                            }
                        };
                        if outcome.flush_document || local_batch.len() >= WORKER_BATCH {
                            let send_batch = std::mem::replace(
                                &mut local_batch,
                                Vec::with_capacity(WORKER_BATCH),
                            );
                            if msg_tx.send(WorkerMsg::Batch(send_batch)).is_err() {
                                queue.abort();
                                return;
                            }
                        }
                        local_files.extend(outcome.files);
                        if !outcome.dirs.is_empty() {
                            local_dirs.extend(outcome.dirs);
                        }
                        if local_dirs.len() > 1
                            && (queue.needs_work.load(Ordering::Relaxed)
                                || local_dirs.len() >= workers * 4)
                        {
                            let keep = if local_files.is_empty() {
                                (local_dirs.len() / workers).max(1)
                            } else {
                                0
                            };
                            if keep < local_dirs.len() {
                                queue.push_dirs(local_dirs.drain(keep..), workers);
                            }
                        }
                    }
                }
                if !local_batch.is_empty() && msg_tx.send(WorkerMsg::Batch(local_batch)).is_err() {
                    queue.abort();
                    return;
                }
                let _ = msg_tx.send(WorkerMsg::Done {
                    stats,
                    readable_roots,
                });
            });
        }
        drop(msg_tx);

        for msg in msg_rx {
            if stop.is_some_and(crate::WatchStop::is_stopped) {
                queue.abort();
                break;
            }
            match msg {
                WorkerMsg::Batch(items) => {
                    for item in items {
                        let flush_doc = matches!(
                            item,
                            Pending::Item {
                                legacy: Some(_),
                                ..
                            }
                        );
                        walk.pending.push(item);
                        if (flush_doc || walk.pending.len() >= WRITE_BATCH)
                            && let Err(err) = walk.flush()
                        {
                            queue.abort();
                            writer_error = Some(err);
                            break;
                        }
                    }
                    if writer_error.is_some() {
                        break;
                    }
                }
                WorkerMsg::Done {
                    stats,
                    readable_roots,
                } => {
                    walk.stats.skipped += stats.skipped;
                    walk.stats.entries_unreadable += stats.entries_unreadable;
                    walk.stats.bulk_directories += stats.bulk_directories;
                    walk.stats.fallback_directories += stats.fallback_directories;
                    walk.stats.provider_metadata_only += stats.provider_metadata_only;
                    walk.stats.placeholders += stats.placeholders;
                    walk.stats.documents_not_read += stats.documents_not_read;
                    walk.readable_roots += readable_roots;
                }
                WorkerMsg::Failed(err) => {
                    queue.abort();
                    if writer_error.is_none() {
                        writer_error = Some(err);
                    }
                    break;
                }
            }
        }
    });

    walk.entries = shared_entries.load(Ordering::Relaxed);
    #[cfg(any(unix, windows))]
    {
        walk.seen_directories = seen_directories.into_inner().unwrap();
    }
    if let Some(err) = writer_error {
        return Err(err);
    }
    if stop.is_some_and(crate::WatchStop::is_stopped) {
        bail!("scan cancelled");
    }
    Ok(())
}

fn table_has_image_embeddings(conn: &Connection) -> Result<bool> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='image_embedding')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(false);
    }
    Ok(
        conn.query_row("SELECT EXISTS(SELECT 1 FROM image_embedding)", [], |row| {
            row.get(0)
        })?,
    )
}

impl<'a> Walk<'a> {
    fn new(conn: &'a Connection, coverage: &'a Coverage) -> Self {
        Self {
            conn,
            pending: Vec::with_capacity(WRITE_BATCH),
            scratch: Vec::new(),
            coverage,
            stats: ScanStats::default(),
            cold: false,
            need_retire: true,
            has_image_embeddings: table_has_image_embeddings(conn).unwrap_or(false),
            entries: 0,
            progress: None,
            readable_roots: 0,
            changed: false,
            #[cfg(any(unix, windows))]
            seen_directories: HashSet::new(),
            existing: None,
            pinyin: HashMap::new(),
            parent_norm: HashMap::new(),
            unreadable_paths: Vec::new(),
            unreadable_overflow: false,
        }
    }

    /// Return whether the target's entire subtree was checked or must be purged.
    fn visit(&mut self, target: &Path, root: bool, recursive: bool) -> Result<bool> {
        if !self.coverage.allows(target) {
            return Ok(true);
        }
        // Targets may arrive directly, without the normal top-down walk of each
        // parent. Refuse symlink and dataless ancestors before probing a child.
        if let Some(has_gap) = check_ancestors(
            self.coverage,
            target,
            root,
            &mut self.stats,
            &mut self.pending,
        ) {
            if has_gap && self.pending.len() >= WRITE_BATCH {
                self.flush()?;
            }
            return Ok(true);
        }
        let mut stack = vec![(target.to_path_buf(), root, recursive, None)];
        let mut subtree = recursive;
        while let Some(task) = stack.pop() {
            let outcome = self.visit_one(target, task, true)?;
            subtree |= outcome.subtree;
            stack.extend(outcome.dirs);
            stack.extend(outcome.files);
        }
        Ok(subtree)
    }

    fn visit_one(
        &mut self,
        target: &Path,
        (path, is_root, recurse, cached): StackTask,
        include_directories: bool,
    ) -> Result<VisitOutcome> {
        if let Some(progress) = self.progress
            && (self.entries <= 16 || self.entries.is_multiple_of(64))
        {
            progress.entries(self.entries);
        }
        self.entries += 1;
        let mut doc_env = DocumentReadEnv::Conn(self.conn);
        #[cfg(any(unix, windows))]
        let mut deduper = DirDeduper::Local(&mut self.seen_directories);
        #[cfg(not(any(unix, windows)))]
        let mut deduper = DirDeduper(std::marker::PhantomData);
        let outcome = visit_entry(
            self.coverage,
            target,
            path,
            is_root,
            recurse,
            include_directories,
            cached,
            &mut doc_env,
            &mut deduper,
            &mut self.scratch,
            &mut self.stats,
            &mut self.readable_roots,
            &mut self.pending,
        )?;
        if outcome.flush_document || self.pending.len() >= WRITE_BATCH {
            self.flush()?;
        }
        Ok(outcome)
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        prewarm_pinyin(
            &mut self.pinyin,
            self.existing.as_ref(),
            self.cold,
            &pending,
        );
        let tx = Transaction::new_unchecked(self.conn, TransactionBehavior::Immediate)?;
        if self.cold {
            let first_id: i64 =
                tx.query_row("SELECT coalesce(max(id),0) FROM item", [], |row| row.get(0))?;
            {
                let mut insert_stmt = tx.prepare_cached(
                    "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                     VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO NOTHING",
                )?;
                let mut size_stmt = tx.prepare_cached(
                    "INSERT INTO item_size(id,bytes) VALUES(?1,?2)
                     ON CONFLICT(id) DO UPDATE SET bytes=excluded.bytes WHERE item_size.bytes<>excluded.bytes",
                )?;
                let mut mark_unverified: Option<rusqlite::CachedStatement<'_>> = None;
                for entry in &pending {
                    match entry {
                        Pending::Gap { path, retry } => {
                            record_unreadable_path(
                                &mut self.unreadable_paths,
                                &mut self.unreadable_overflow,
                                retry,
                            );
                            if let Some(path) = path.to_str() {
                                let mark = match mark_unverified.as_mut() {
                                    Some(stmt) => stmt,
                                    None => mark_unverified.insert(tx.prepare_cached(
                                        "INSERT OR IGNORE INTO unverified SELECT id FROM item WHERE path=?1 OR (path>=?2 AND path<?3)",
                                    )?),
                                };
                                for (lo, hi) in crate::child_prefix_bounds(path) {
                                    mark.execute(params![path, lo, hi])?;
                                }
                            }
                        }
                        Pending::Item {
                            path,
                            directory,
                            availability,
                            mtime,
                            size_bytes,
                            ..
                        } => {
                            let path_text = path.to_str().expect("checked UTF-8 path");
                            let display = path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(path_text);
                            let kind = if *directory { "directory" } else { "file" };
                            if let Some(id) = insert_item_with_stmt(
                                &tx,
                                &mut insert_stmt,
                                None,
                                &mut self.pinyin,
                                &mut self.parent_norm,
                                &mut self.changed,
                                path_text,
                                display,
                                kind,
                                availability,
                                *mtime,
                            )? {
                                if !*directory && *size_bytes >= 0 {
                                    size_stmt.execute(params![id, *size_bytes])?;
                                }
                                self.stats.items += 1;
                            }
                        }
                    }
                }
            }
            tx.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 SELECT id,name,full,initials,searchable_path FROM item WHERE id>? ORDER BY id",
                [first_id],
            )?;
        } else {
            {
                let mut update_stmt =
                    tx.prepare_cached("UPDATE item SET kind=?,availability=?,mtime=? WHERE id=?")?;
                let mut size_stmt = tx.prepare_cached(
                    "INSERT INTO item_size(id,bytes) VALUES(?1,?2)
                     ON CONFLICT(id) DO UPDATE SET bytes=excluded.bytes WHERE item_size.bytes<>excluded.bytes",
                )?;
                let mut delete_size_stmt =
                    tx.prepare_cached("DELETE FROM item_size WHERE id=?1")?;
                let mut insert_stmt = tx.prepare_cached(
                    "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                     VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO NOTHING",
                )?;
                let mut fts_stmt = tx.prepare_cached(
                    "INSERT INTO name_fts(rowid,name,full,initials,searchable_path) VALUES(?,?,?,?,?)",
                )?;
                let mut select_stmt = self
                    .existing
                    .is_none()
                    .then(|| {
                        tx.prepare_cached(
                            "SELECT id,kind,availability,mtime FROM item WHERE path=?",
                        )
                    })
                    .transpose()?;
                let mut observed_stmt = self
                    .existing
                    .is_none()
                    .then(|| tx.prepare_cached("INSERT OR IGNORE INTO observed VALUES(?)"))
                    .transpose()?;
                let mut mark_unverified: Option<rusqlite::CachedStatement<'_>> = None;

                for entry in &pending {
                    match entry {
                        Pending::Gap { path, retry } => {
                            record_unreadable_path(
                                &mut self.unreadable_paths,
                                &mut self.unreadable_overflow,
                                retry,
                            );
                            if let Some(path) = path.to_str() {
                                let mark = match mark_unverified.as_mut() {
                                    Some(stmt) => stmt,
                                    None => mark_unverified.insert(tx.prepare_cached(
                                        "INSERT OR IGNORE INTO unverified SELECT id FROM item WHERE path=?1 OR (path>=?2 AND path<?3)",
                                    )?),
                                };
                                for (lo, hi) in crate::child_prefix_bounds(path) {
                                    mark.execute(params![path, lo, hi])?;
                                }
                            }
                        }
                        Pending::Item {
                            path,
                            directory,
                            availability,
                            mtime,
                            size_bytes,
                            legacy,
                            content,
                            image,
                        } => {
                            let path_text = path.to_str().expect("checked UTF-8 path");
                            let display = path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(path_text);
                            let kind = if *directory { "directory" } else { "file" };
                            let (id, first) = if let Some(existing) = &mut self.existing {
                                if let Some(row) = existing.get_mut(path_text) {
                                    let kind_enum = ItemKind::from_bool(*directory);
                                    let avail_enum = Avail::from_str(availability);
                                    if row.kind == ItemKind::Other
                                        || row.availability == Avail::Other
                                    {
                                        let (old_kind, old_avail, old_mtime): (String, String, i64) = tx
                                            .prepare_cached(
                                                "SELECT kind,availability,mtime FROM item WHERE id=?",
                                            )?
                                            .query_row([row.id], |r| {
                                                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                                            })?;
                                        if old_kind != kind
                                            || old_avail != *availability
                                            || old_mtime != *mtime
                                        {
                                            self.changed = true;
                                            update_stmt.execute(params![
                                                kind,
                                                availability,
                                                *mtime,
                                                row.id
                                            ])?;
                                        }
                                        row.kind = kind_enum;
                                        row.availability = avail_enum;
                                        row.mtime = *mtime;
                                    } else if row.kind != kind_enum
                                        || row.availability != avail_enum
                                        || row.mtime != *mtime
                                    {
                                        self.changed = true;
                                        update_stmt.execute(params![
                                            kind,
                                            availability,
                                            *mtime,
                                            row.id
                                        ])?;
                                        row.kind = kind_enum;
                                        row.availability = avail_enum;
                                        row.mtime = *mtime;
                                    }
                                    let first = !row.seen;
                                    row.seen = true;
                                    self.stats.items += u64::from(first);
                                    (row.id, first)
                                } else {
                                    let id = insert_item_with_stmt(
                                        &tx,
                                        &mut insert_stmt,
                                        Some(&mut fts_stmt),
                                        &mut self.pinyin,
                                        &mut self.parent_norm,
                                        &mut self.changed,
                                        path_text,
                                        display,
                                        kind,
                                        availability,
                                        *mtime,
                                    )?
                                    .context(
                                        "new index row unexpectedly conflicts with an existing path",
                                    )?;
                                    existing.insert(
                                        path_text.to_owned(),
                                        ExistingEntry {
                                            id,
                                            kind: ItemKind::from_bool(*directory),
                                            availability: Avail::from_str(availability),
                                            mtime: *mtime,
                                            seen: true,
                                        },
                                    );
                                    self.stats.items += 1;
                                    (id, true)
                                }
                            } else {
                                let previous: Option<(i64, String, String, i64)> = select_stmt
                                    .as_mut()
                                    .expect("select stmt prepared")
                                    .query_row([path_text], |r| {
                                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                                    })
                                    .optional()?;
                                let id = if let Some((id, old_kind, old_avail, old_mtime)) =
                                    previous
                                {
                                    if old_kind != kind
                                        || old_avail != *availability
                                        || old_mtime != *mtime
                                    {
                                        self.changed = true;
                                        update_stmt.execute(params![
                                            kind,
                                            availability,
                                            *mtime,
                                            id
                                        ])?;
                                    }
                                    id
                                } else {
                                    insert_item_with_stmt(
                                        &tx,
                                        &mut insert_stmt,
                                        Some(&mut fts_stmt),
                                        &mut self.pinyin,
                                        &mut self.parent_norm,
                                        &mut self.changed,
                                        path_text,
                                        display,
                                        kind,
                                        availability,
                                        *mtime,
                                    )?
                                    .context(
                                        "new index row unexpectedly conflicts with an existing path",
                                    )?
                                };
                                let first = observed_stmt
                                    .as_mut()
                                    .expect("observed stmt prepared")
                                    .execute([id])?
                                    != 0;
                                self.stats.items += u64::from(first);
                                (id, first)
                            };
                            if !*directory && *size_bytes >= 0 {
                                if size_stmt.execute(params![id, *size_bytes])? != 0 {
                                    self.changed = true;
                                }
                            } else if *directory || *availability != "local" {
                                let _ = delete_size_stmt.execute([id])?;
                            }
                            if first {
                                if self.has_image_embeddings
                                    && let Some(observation) = image
                                {
                                    self.changed |=
                                        crate::image_search::observe(&tx, id, observation)?;
                                }
                                if let Some(document) = legacy {
                                    apply_document_in_tx(
                                        &tx,
                                        &mut self.stats,
                                        &mut self.changed,
                                        id,
                                        document,
                                    )?;
                                } else if let Some(observation) = content {
                                    self.changed |= crate::content::observe(&tx, id, observation)?;
                                } else if self.need_retire
                                    && DocumentKind::for_path(path).is_some_and(|kind| {
                                        kind != DocumentKind::Image || self.coverage.scope.image_ocr
                                    })
                                {
                                    self.changed |= crate::content::retire(&tx, id)?;
                                }
                            }
                        }
                    }
                }
            }
        }
        // Lookups may run between flushes. Publish access gaps atomically
        // with observations instead of waiting for finalization to hide them.
        self.changed |= hide_unverified(&tx)? != 0;
        tx.commit()?;
        self.pending = pending;
        self.pending.clear();
        Ok(())
    }
}

fn read_document_with_env(
    coverage: &Coverage,
    doc_env: &DocumentReadEnv<'_>,
    path: &Path,
    metadata: Option<&fs::Metadata>,
    kind: DocumentKind,
) -> Result<LegacyDocument> {
    let version = |meta: &fs::Metadata| document_version(coverage, kind, meta);
    if let Some(meta) = metadata {
        let current = version(meta);
        let previous = doc_env.previous_doc_stamp(path.to_str().expect("checked UTF-8 path"))?;
        if previous
            .as_deref()
            .is_some_and(|prior| document_version_matches(prior, &current))
        {
            return Ok(if can_open_document(path, meta) {
                LegacyDocument::Current
            } else {
                LegacyDocument::Unreadable
            });
        }
        let extracted = extract_document(coverage, path, kind, meta);
        if kind == DocumentKind::Pdf
            && let Some(pdf) = &coverage.pdf
        {
            pdf.verify()?;
        }
        let body = match extracted {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                return Ok(LegacyDocument::Unreadable);
            }
            other => other,
        };
        if let Ok(body) = body
            && !body.body.is_empty()
            && fs::symlink_metadata(path).is_ok_and(|m| {
                m.is_file()
                    && !platform::is_disallowed_reparse_entry(path, &m)
                    && resident_content_availability(platform::availability(path, &m), false)
                    && version(&m) == current
            })
        {
            // The old stamp identified a binary path, not an extraction
            // format. Verify its text once with the current app. Existing
            // vectors are valid only if the exact same text was produced.
            let legacy = previous.is_none()
                || (kind == DocumentKind::Pdf
                    && previous.as_deref().is_some_and(|prior| {
                        coverage
                            .pdf
                            .as_ref()
                            .is_some_and(|pdf| pdf.can_restamp_legacy(prior, &stamp(meta)))
                    }));
            return Ok(LegacyDocument::Extracted {
                stamp: current,
                restamp: legacy,
                text: body,
            });
        }
    }
    Ok(LegacyDocument::Empty)
}

/// Verify access to the same resident document version without reading bytes.
pub(super) fn can_open_document(path: &Path, expected: &fs::Metadata) -> bool {
    check_document_access(path, expected).unwrap_or(false)
}

pub(super) fn check_document_access(path: &Path, expected: &fs::Metadata) -> std::io::Result<bool> {
    Ok(open_resident_document(path, expected)?.is_some())
}

// The caller has authorized this path for content and disabled materialization
// on this thread. Check both the observed entry and the descriptor before access.
#[cfg(unix)]
fn open_resident_document(
    path: &Path,
    expected: &fs::Metadata,
) -> std::io::Result<Option<fs::File>> {
    let resident =
        |m: &fs::Metadata| m.is_file() && platform::availability(path, m) != "placeholder";
    if !resident(expected) {
        return Ok(None);
    }
    let file = platform::open_document_no_follow(path)?;
    let opened = file.metadata()?;
    Ok((resident(&opened) && stamp(&opened) == stamp(expected)).then_some(file))
}

#[cfg(windows)]
fn open_resident_document(
    path: &Path,
    expected: &fs::Metadata,
) -> std::io::Result<Option<fs::File>> {
    let resident =
        |m: &fs::Metadata| m.is_file() && platform::availability(path, m) != "placeholder";
    if !resident(expected) {
        return Ok(None);
    }
    let preflight = fs::symlink_metadata(path)?;
    if !resident(&preflight) || !stamp_matches(&stamp(expected), &stamp(&preflight)) {
        return Ok(None);
    }
    let preflight_id = platform::windows_file_identity(path)?;
    if preflight_id.is_directory()
        || platform::is_disallowed_windows_reparse(
            preflight_id.file_attributes,
            preflight_id.reparse_tag,
        )
        || platform::dataless_win_attributes(preflight_id.file_attributes)
    {
        return Ok(None);
    }
    let file = platform::open_no_recall(path)?;
    let opened = file.metadata()?;
    let opened_id = platform::windows_handle_identity(&file)?;
    let ok = resident(&opened)
        && !opened_id.is_directory()
        && opened_id.volume_serial == preflight_id.volume_serial
        && opened_id.file_id == preflight_id.file_id
        && !platform::is_disallowed_windows_reparse(
            opened_id.file_attributes,
            opened_id.reparse_tag,
        )
        && !platform::dataless_win_attributes(opened_id.file_attributes)
        && stamp_matches(&stamp(expected), &stamp(&opened));
    Ok(ok.then_some(file))
}

#[cfg(not(any(unix, windows)))]
fn open_resident_document(
    path: &Path,
    expected: &fs::Metadata,
) -> std::io::Result<Option<fs::File>> {
    let resident =
        |m: &fs::Metadata| m.is_file() && platform::availability(path, m) != "placeholder";
    if !resident(expected) {
        return Ok(None);
    }
    let file = fs::File::open(path)?;
    let opened = file.metadata()?;
    Ok((resident(&opened) && stamp(&opened) == stamp(expected)).then_some(file))
}

fn read_resident_document(path: &Path, expected: &fs::Metadata, limit: u64) -> Result<Vec<u8>> {
    ensure!(
        expected.is_file()
            && platform::availability(path, expected) != "placeholder"
            && expected.len() <= limit,
        "file exceeded size limit or is not resident"
    );
    platform::read_local_checked(path, limit, Some(&stamp(expected)))
}

pub(super) fn document_version(
    coverage: &Coverage,
    kind: DocumentKind,
    meta: &fs::Metadata,
) -> String {
    let extractor = match kind {
        DocumentKind::Text => "",
        DocumentKind::Docx => "docx-v1",
        DocumentKind::Xlsx => "xlsx-v1",
        DocumentKind::Pptx => "pptx-v1",
        DocumentKind::LegacyDoc => "doc-v1",
        DocumentKind::LegacyXls => "xls-v1",
        DocumentKind::LegacyPpt => "ppt-v1",
        DocumentKind::Rtf => "rtf-v1",
        DocumentKind::Subtitle => "subtitle-v1",
        DocumentKind::Pdf => coverage.pdf.as_ref().map_or("", |pdf| pdf.format.as_str()),
        DocumentKind::Image => "lumen-image-ocr:vision-text-v1",
    };
    format!("{}:{extractor}", stamp(meta))
}

pub(super) fn extract_document(
    coverage: &Coverage,
    path: &Path,
    kind: DocumentKind,
    meta: &fs::Metadata,
) -> Result<crate::content::Extracted> {
    let pdf = (kind == DocumentKind::Pdf)
        .then_some(coverage.pdf.as_ref())
        .flatten();
    let result = kind.extract(path, meta, pdf);
    if let Some(pdf) = pdf {
        pdf.verify()?;
    }
    result
}

pub(crate) fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x309F // Hiragana
        | 0x30A0..=0x30FF // Katakana
        | 0x31F0..=0x31FF // Katakana Phonetic Extensions
        | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xAC00..=0xD7AF // Hangul Syllables
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0x20000..=0x2A6DF // CJK Unified Ideographs Extension B
        | 0x2A700..=0x2B73F // CJK Unified Ideographs Extension C
        | 0x2B740..=0x2B81F // CJK Unified Ideographs Extension D
        | 0x2B820..=0x2CEAF // CJK Unified Ideographs Extension E
        | 0x2CEB0..=0x2EBEF // CJK Unified Ideographs Extension F
        | 0x2F800..=0x2FA1F // CJK Compatibility Ideographs Supplement
        | 0x30000..=0x3134F // CJK Unified Ideographs Extension G
    )
}

pub(crate) fn is_cjk_bigram(term: &str) -> bool {
    let mut chars = term.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(a), Some(b), None) => is_cjk_char(a) && is_cjk_char(b),
        _ => false,
    }
}

pub(crate) fn extract_cjk_bigram_slices(normalized: &str) -> Vec<&str> {
    let mut grams = Vec::new();
    let mut prev: Option<(usize, char)> = None;
    for (idx, ch) in normalized.char_indices() {
        if is_cjk_char(ch) {
            if let Some((prev_idx, _)) = prev {
                grams.push(&normalized[prev_idx..idx + ch.len_utf8()]);
            }
            prev = Some((idx, ch));
        } else {
            prev = None;
        }
    }
    grams.sort_unstable();
    grams.dedup();
    grams
}

#[allow(dead_code)]
pub(crate) fn extract_cjk_bigrams(normalized: &str) -> Vec<String> {
    extract_cjk_bigram_slices(normalized)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn write_cjk_bigrams(tx: &Connection, id: i64, normalized: &str) -> Result<()> {
    let grams = extract_cjk_bigram_slices(normalized);
    if grams.is_empty() {
        return Ok(());
    }
    let mut stmt =
        tx.prepare_cached("INSERT OR IGNORE INTO content_cjk_bigram(gram, doc_id) VALUES(?1, ?2)")?;
    for gram in grams {
        stmt.execute(params![gram, id])?;
    }
    Ok(())
}

/// Incrementally backfill `content_cjk_bigram` for legacy databases in bounded
/// batches ordered by `document.id > cursor`. Returns `Ok(true)` once backfill
/// is complete (`info.cjk_bigram_ready = '1'`), or `Ok(false)` when more batches
/// remain.
pub fn backfill_cjk_bigrams_batch(conn: &Connection, batch_size: usize) -> Result<bool> {
    if crate::cjk_bigram_ready(conn)? {
        return Ok(true);
    }
    crate::ensure_cjk_bigram_schema(conn)?;
    if crate::cjk_bigram_ready(conn)? {
        return Ok(true);
    }
    let batch_size = batch_size.max(1);
    let cursor: i64 = conn
        .query_row(
            "SELECT value FROM info WHERE key='cjk_bigram_backfill_cursor'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let mut stmt = conn.prepare_cached(
        "SELECT id, normalized FROM document WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
    )?;
    let rows: Vec<(i64, String)> = stmt
        .query_map(params![cursor, (batch_size + 1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let has_more = rows.len() > batch_size;
    let take_len = rows.len().min(batch_size);
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let db = tx.as_deref().unwrap_or(conn);
    let mut last_id = cursor;
    for (doc_id, normalized) in &rows[..take_len] {
        write_cjk_bigrams(db, *doc_id, normalized)?;
        last_id = *doc_id;
    }
    if has_more {
        db.execute(
            "INSERT INTO info(key,value) VALUES('cjk_bigram_backfill_cursor',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [last_id.to_string()],
        )?;
    } else {
        db.execute(
            "DELETE FROM info WHERE key='cjk_bigram_backfill_cursor'",
            [],
        )?;
        db.execute(
            "INSERT INTO info(key,value) VALUES('cjk_bigram_ready','1')
             ON CONFLICT(key) DO UPDATE SET value='1'",
            [],
        )?;
    }
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(!has_more)
}

pub(super) fn remove_document(conn: &Connection, id: i64) -> Result<bool> {
    let old_normalized: Option<String> = conn
        .prepare_cached("SELECT normalized FROM document WHERE id=?")?
        .query_row([id], |r| r.get(0))
        .optional()?;
    let Some(old_normalized) = old_normalized else {
        return Ok(false);
    };
    // External-content FTS5 requires deleting the indexed entry BEFORE removing
    // the backing row from `document`.
    conn.prepare_cached(
        "INSERT INTO content_fts(content_fts, rowid, normalized) VALUES('delete', ?, ?)",
    )?
    .execute(params![id, old_normalized])?;
    conn.prepare_cached("DELETE FROM document WHERE id=?")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM content_cjk_bigram WHERE doc_id=?")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM document_state WHERE id=?")?
        .execute([id])?;
    Ok(true)
}

pub(super) fn save_document_with_normalized(
    tx: &Connection,
    id: i64,
    stamp: &str,
    text: &crate::content::Extracted,
    normalized: &str,
) -> Result<bool> {
    remove_document(tx, id)?;
    tx.prepare_cached("INSERT INTO document VALUES(?,?,?)")?
        .execute(params![id, text.body, normalized])?;
    tx.prepare_cached("INSERT INTO content_fts(rowid,normalized) VALUES(?,?)")?
        .execute(params![id, normalized])?;
    write_cjk_bigrams(tx, id, normalized)?;
    store_document_state(tx, id, stamp, &text.pages)?;
    Ok(true)
}

pub(super) fn save_document(
    conn: &Connection,
    id: i64,
    version: &str,
    extracted: &crate::content::Extracted,
) -> Result<bool> {
    save_document_with_normalized(conn, id, version, extracted, &norm(&extracted.body))
}

fn store_document_state(
    conn: &Connection,
    id: i64,
    version: &str,
    pages: &[crate::content::PageSpan],
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO document_state VALUES(?,?) ON CONFLICT(id) DO UPDATE SET stamp=excluded.stamp",
    )?
    .execute(params![id, version])?;
    for page in pages {
        conn.prepare_cached("INSERT OR REPLACE INTO pdf_page VALUES(?,?,?,?)")?
            .execute(params![id, page.number, page.start as i64, page.end as i64])?;
    }
    Ok(())
}

fn confirmed_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn metadata_dev(meta: &fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        Some(meta.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn win_filetime_to_unix(filetime_100ns: u64) -> (i64, u32) {
    const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;
    const TICKS_PER_SEC: u64 = 10_000_000;
    let secs = (filetime_100ns / TICKS_PER_SEC) as i64 - WINDOWS_TO_UNIX_EPOCH_SECS;
    let nanos = ((filetime_100ns % TICKS_PER_SEC) * 100) as u32;
    (secs, nanos)
}

fn mtime_seconds(meta: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        meta.mtime()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        win_filetime_to_unix(meta.last_write_time()).0
    }
    #[cfg(not(any(unix, windows)))]
    {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64)
    }
}

#[cfg(unix)]
pub(crate) fn stamp(meta: &fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
    )
}

#[cfg(windows)]
pub(crate) fn stamp(meta: &fs::Metadata) -> String {
    use std::os::windows::fs::MetadataExt;
    let (mtime, mtime_nsec) = win_filetime_to_unix(meta.last_write_time());
    format!(
        "0:{}:{}:{}:{}",
        meta.file_attributes(),
        meta.len(),
        mtime,
        mtime_nsec,
    )
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn stamp(meta: &fs::Metadata) -> String {
    let (mtime, mtime_nsec) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs() as i64, d.subsec_nanos()));
    format!("0:0:{}:{}:{}", meta.len(), mtime, mtime_nsec)
}

/// Extract the validated 5-field `dev:ino:size:mtime:mtime_nsec` prefix from
/// either a 5-field stamp or a legacy 7-field stamp (with optional suffix).
pub(crate) fn stamp_prefix(stamp: &str) -> Option<&str> {
    let prefix = match stamp.match_indices(':').nth(4) {
        Some((end, _)) => &stamp[..end],
        None => stamp,
    };
    let mut count = 0;
    for part in prefix.split(':') {
        if part.parse::<i128>().is_err() {
            return None;
        }
        count += 1;
    }
    (count == 5).then_some(prefix)
}

/// Compare two metadata stamps by their first five `:`-separated fields
/// (`dev:ino:size:mtime:mtime_nsec`), ignoring `ctime`/`ctime_nsec` so legacy
/// 7-field catalog rows remain valid without re-extraction.
pub(crate) fn stamp_matches(stored: &str, live: &str) -> bool {
    stamp_prefix(stored)
        .zip(stamp_prefix(live))
        .is_some_and(|(a, b)| a == b)
}

pub(crate) fn split_document_version(version: &str) -> Option<(&str, &str)> {
    let sep5 = version.match_indices(':').nth(4)?.0;
    let prefix = stamp_prefix(&version[..sep5])?;
    let rest = &version[sep5 + 1..];
    if let Some((c1, tail)) = rest.split_once(':')
        && c1.parse::<i128>().is_ok()
    {
        if let Some((c2, extractor)) = tail.split_once(':')
            && c2.parse::<i128>().is_ok()
        {
            return Some((prefix, extractor));
        }
        if tail.parse::<i128>().is_ok() {
            return Some((prefix, ""));
        }
    }
    Some((prefix, rest))
}

pub(crate) fn document_version_matches(stored: &str, live: &str) -> bool {
    split_document_version(stored)
        .zip(split_document_version(live))
        .is_some_and(|((s_stamp, s_ext), (l_stamp, l_ext))| s_stamp == l_stamp && s_ext == l_ext)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DocumentKind {
    Text,
    Docx,
    Xlsx,
    Pptx,
    LegacyDoc,
    LegacyXls,
    LegacyPpt,
    Rtf,
    Subtitle,
    Pdf,
    Image,
}

impl DocumentKind {
    pub(super) fn for_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "docx" => Some(Self::Docx),
            "xlsx" => Some(Self::Xlsx),
            "pptx" => Some(Self::Pptx),
            "doc" => Some(Self::LegacyDoc),
            "xls" => Some(Self::LegacyXls),
            "ppt" => Some(Self::LegacyPpt),
            "rtf" => Some(Self::Rtf),
            "srt" | "vtt" => Some(Self::Subtitle),
            "pdf" => Some(Self::Pdf),
            // Source and config files are plain UTF-8 text; ContentFilter
            // decides whether they are eligible.
            ext if crate::PROSE_EXTENSIONS.contains(&ext)
                || crate::CODE_EXTENSIONS.contains(&ext) =>
            {
                Some(Self::Text)
            }
            _ if crate::image_decode::supported_path(path) => Some(Self::Image),
            _ => None,
        }
    }

    fn extract(
        self,
        path: &Path,
        meta: &fs::Metadata,
        pdf: Option<&PdfExtractor>,
    ) -> Result<crate::content::Extracted> {
        let expected_stamp = stamp(meta);
        let read = |limit| {
            ensure!(
                meta.is_file()
                    && platform::availability(path, meta) != "placeholder"
                    && meta.len() <= limit,
                "file exceeded size limit or is not resident"
            );
            platform::read_local_checked(path, limit, Some(&expected_stamp))
        };
        let stream = |limit, parse: fn(&mut platform::CheckedLocalFile) -> Result<String>| {
            ensure!(
                meta.is_file()
                    && platform::availability(path, meta) != "placeholder"
                    && meta.len() <= limit,
                "file exceeded size limit or is not resident"
            );
            let mut file = platform::open_local_checked(path, limit, Some(&expected_stamp))?;
            let text = parse(&mut file)?;
            file.verify_unchanged()?;
            Ok(text)
        };
        let body = match self {
            Self::Text => {
                let limit = crate::filter_policy::max_text_document_bytes(path);
                let bytes = read(limit)?;
                if crate::filter_policy::is_minified_text_blob(path, &bytes) {
                    return Ok(crate::content::Extracted {
                        body: String::new(),
                        pages: Vec::new(),
                    });
                }
                String::from_utf8(bytes)?
            }
            Self::Docx => stream(docx::MAX_ARCHIVE, |f| docx::text_from_reader(f))?,
            Self::Xlsx => stream(docx::MAX_ARCHIVE, |f| docx::xlsx_text_from_reader(f))?,
            Self::Pptx => stream(docx::MAX_PPTX_ARCHIVE, |f| docx::pptx_text_from_reader(f))?,
            Self::LegacyDoc => stream(legacy_office::MAX_LEGACY_OFFICE, |f| {
                legacy_office::doc_text(f)
            })?,
            Self::LegacyXls => stream(legacy_office::MAX_LEGACY_OFFICE, |f| {
                legacy_office::xls_text(f)
            })?,
            Self::LegacyPpt => stream(legacy_office::MAX_LEGACY_OFFICE, |f| {
                legacy_office::ppt_text(f)
            })?,
            Self::Rtf => legacy_office::rtf_text(&read(legacy_office::MAX_RTF)?)?,
            Self::Subtitle => legacy_office::subtitle_text(&read(legacy_office::MAX_SUBTITLE)?)?,
            Self::Pdf => {
                return extract_pdf(read(24 * 1024 * 1024)?, pdf.context("missing PDF helper")?);
            }
            Self::Image => unreachable!("image OCR uses the observed file stamp"),
        };
        Ok(crate::content::Extracted {
            body,
            pages: Vec::new(),
        })
    }
}

#[cfg(all(test, unix))]
thread_local! {
    static TEST_PDF_TIMEOUT: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(Duration::from_secs(15)) };
}

#[cfg(all(test, unix))]
pub(crate) fn with_test_pdf_timeout<R>(timeout: std::time::Duration, f: impl FnOnce() -> R) -> R {
    struct Reset(Duration);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_PDF_TIMEOUT.with(|cell| cell.set(self.0));
        }
    }
    let previous = TEST_PDF_TIMEOUT.with(|cell| cell.replace(timeout));
    let _reset = Reset(previous);
    f()
}

pub(super) fn extract_pdf(
    bytes: Vec<u8>,
    helper: &PdfExtractor,
) -> Result<crate::content::Extracted> {
    let (executable, pages) = match &helper.backend {
        #[cfg(any(windows, test))]
        PdfBackend::BuiltinWindows => return crate::pdf_text::extract(&bytes),
        PdfBackend::Bundled { executable, .. } => (executable, true),
        PdfBackend::Manual { executable } => (executable, false),
    };
    let mut command = Command::new(executable);
    if pages {
        command.arg("--pages-v1");
    }
    let limit = if pages {
        3 * MAX_DOCUMENT
    } else {
        MAX_DOCUMENT
    };
    #[cfg(all(test, unix))]
    let timeout = TEST_PDF_TIMEOUT.with(|cell| cell.get());
    #[cfg(not(all(test, unix)))]
    let timeout = Duration::from_secs(15);
    let text = run_extractor(&mut command, bytes, limit, timeout)?;
    if pages {
        crate::content::parse_pages(&text)
    } else {
        Ok(crate::content::Extracted {
            body: String::from_utf8(text)?,
            pages: Vec::new(),
        })
    }
}

fn run_extractor(
    command: &mut Command,
    bytes: Vec<u8>,
    limit: u64,
    timeout: Duration,
) -> Result<Vec<u8>> {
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
    // Input and output must be serviced concurrently to avoid pipe deadlock.
    let mut input = child.stdin.take().context("extractor input")?;
    let mut output = child
        .stdout
        .take()
        .context("extractor output")?
        .take(limit + 1);
    let writer = std::thread::spawn(move || input.write_all(&bytes));
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        output.read_to_end(&mut text).map(|_| text)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) if reader.is_finished() && writer.is_finished() => break status,
            Ok(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => {
                // Kill the helper group so inherited pipe descriptors also close.
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
                #[cfg(not(unix))]
                let _ = child.kill();
                let _ = child.wait();
                other.context("wait for extractor")?;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "extraction timed out",
                )
                .into());
            }
        }
    };
    let text = reader
        .join()
        .map_err(|_| anyhow::anyhow!("extractor output failed"))??;
    let sent = writer
        .join()
        .map_err(|_| anyhow::anyhow!("extractor input failed"))?;
    // A failed exec can be reported as child exit 127 after spawn returns
    // (e.g. under Linux emulation). Preserve the permission error even if
    // writing stdin then failed with EPIPE, so content remains retryable.
    #[cfg(target_os = "linux")]
    if status.code() == Some(127)
        && fs::metadata(command.get_program()).is_ok_and(|meta| !is_executable_file(&meta))
    {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
    }
    sent?;
    ensure!(
        status.success() && text.len() as u64 <= limit,
        "extraction failed or exceeded text limit"
    );
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("lumen-index-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn paths(conn: &Connection) -> Vec<String> {
        conn.prepare("SELECT path FROM item ORDER BY path")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn dataless_bulk_metadata_cannot_queue_image_ocr() {
        let path = Path::new("/Users/example/Library/CloudStorage/OneDrive-Fixture/image.heic");
        assert!(DocumentKind::for_path(path) == Some(DocumentKind::Image));
        let availability = |flags| platform::classify(path, platform::dataless_flags(flags));
        assert_eq!(availability(0), "provider_metadata_only");
        assert!(resident_content_availability(availability(0), true));
        assert!(resident_content_availability(availability(0), false));
        assert!(!resident_content_availability(
            availability(0x4000_0000),
            true
        )); // Darwin SF_DATALESS
        assert!(!resident_content_availability(
            availability(0x4000_0000),
            false
        )); // Darwin SF_DATALESS
    }

    #[test]
    fn lumen_directory_is_not_an_index_artifact() {
        let fixture = Fixture::new("lumen-directory");
        let root = fixture.0.join("Lumen");
        fs::create_dir(&root).unwrap();
        let database = root.join("index.db");
        let document = root.join("notes.txt");
        fs::write(&document, "keep this searchable").unwrap();
        fs::create_dir(root.join("other")).unwrap();
        scan(
            &database,
            &Scope {
                roots: vec![root.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let conn = super::super::open_read(&database).unwrap();
        let indexed = paths(&conn);
        assert!(indexed.contains(&document.to_str().unwrap().to_owned()));
        assert!(indexed.contains(&root.join("other").to_str().unwrap().to_owned()));
        assert!(!indexed.contains(&database.to_str().unwrap().to_owned()));
        assert!(!indexed.iter().any(|path| {
            INDEX_SIDECARS
                .iter()
                .any(|suffix| path == &format!("{}{suffix}", database.display()))
        }));
    }

    #[test]
    fn packages_are_opaque_but_explicit_nested_roots_work() {
        let fixture = Fixture::new("packages");
        let root = fixture.0.join("files");
        fs::create_dir(&root).unwrap();
        let extensions = [
            "APP",
            "framework",
            "bundle",
            "xcodeproj",
            "xcworkspace",
            "photoslibrary",
            "musiclibrary",
            "fcpbundle",
            "imovielibrary",
            "playground",
            "xcarchive",
            "dSYM",
            "lproj",
            "kext",
            "plugin",
            "appex",
            "xpc",
        ];
        let database = fixture.0.join("index.db");
        for extension in extensions {
            let package = root.join(format!("Example.{extension}"));
            fs::create_dir(&package).unwrap();
            fs::write(package.join("hidden.txt"), "private implementation").unwrap();
        }
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        scan(&database, &scope).unwrap();
        let conn = super::super::open_read(&database).unwrap();
        let indexed = paths(&conn);
        assert_eq!(indexed.len(), extensions.len() + 1);
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        for extension in extensions {
            let package = root.join(format!("Example.{extension}"));
            assert!(indexed.contains(&package.to_str().unwrap().to_owned()));
            assert!(!coverage.contains(&package.join("hidden.txt")));
        }
        // An explicitly selected package is still indexed as one opaque entry,
        // not mistaken for an unreadable root just because it is not enumerated.
        let package_database = fixture.0.join("package.db");
        scan(
            &package_database,
            &Scope {
                roots: vec![root.join("Example.APP")],
                ..Scope::default()
            },
        )
        .unwrap();
        let package_reader = super::super::open_read(&package_database).unwrap();
        assert_eq!(
            paths(&package_reader),
            vec![root.join("Example.APP").to_str().unwrap().to_owned()]
        );
        let nested = root.join("Example.APP").join("Sources");
        fs::create_dir(&nested).unwrap();
        let explicit = nested.join("explicit.txt");
        fs::write(&explicit, "explicit root").unwrap();
        let explicit_scope = Scope {
            roots: vec![root, nested],
            ..Scope::default()
        };
        scan(&database, &explicit_scope).unwrap();
        assert!(paths(&conn).contains(&explicit.to_str().unwrap().to_owned()));
        // Narrowing back removes the now-opaque descendant, including old rows.
        scan(&database, &scope).unwrap();
        assert!(!paths(&conn).contains(&explicit.to_str().unwrap().to_owned()));
    }

    #[test]
    fn legacy_inline_documents_do_not_accumulate_in_a_writer_batch() {
        let fixture = Fixture::new("inline-batches");
        let root = fixture.0.join("files");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("first.txt"), "first searchable document").unwrap();
        fs::write(root.join("second.txt"), "second searchable document").unwrap();
        let database = fixture.0.join("index.db");
        let coverage = Coverage::new(
            database.clone(),
            &Scope {
                roots: vec![root.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        begin(&mut conn).unwrap().commit().unwrap();
        let mut walk = Walk::new(&conn, &coverage);
        walk.visit(&root, true, true).unwrap();
        assert!(conn.is_autocommit());
        assert!(
            walk.pending.is_empty(),
            "each legacy document must flush rather than await a full metadata batch"
        );
        assert_eq!(paths(&conn).len(), 3);
        let documents: i64 = conn
            .query_row("SELECT count(*) FROM document", [], |row| row.get(0))
            .unwrap();
        assert_eq!(documents, 2);
    }

    #[test]
    fn scan_publishes_bounded_batches_without_holding_a_walk_transaction() {
        let fixture = Fixture::new("batches");
        let root = fixture.0.join("files");
        fs::create_dir(&root).unwrap();
        for number in 0..WRITE_BATCH + 1 {
            fs::write(root.join(format!("record-{number}.txt")), "").unwrap();
        }
        let database = fixture.0.join("index.db");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        begin(&mut conn).unwrap().commit().unwrap();
        let mut walk = Walk::new(&conn, &coverage);
        walk.cold = true;
        walk.visit(&root, true, true).unwrap();
        assert!(
            conn.is_autocommit(),
            "filesystem traversal must not retain a writer transaction"
        );
        let reader = super::super::open_read(&database).unwrap();
        assert_eq!(paths(&reader).len(), WRITE_BATCH);
        let searchable: i64 = reader
            .query_row(
                "SELECT count(*) FROM name_fts WHERE name_fts MATCH 'record'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            searchable >= (WRITE_BATCH - 1) as i64,
            "each committed batch must already be searchable"
        );
        assert_eq!(walk.pending.len(), 2);
        walk.flush().unwrap();
        assert_eq!(paths(&reader).len(), WRITE_BATCH + 2);
        assert!(conn.is_autocommit());
        drop(walk);
        drop(_lease);
        drop(conn);
        fs::remove_file(root.join("record-0.txt")).unwrap();
        scan(&database, &scope).unwrap();
        assert_eq!(paths(&reader).len(), WRITE_BATCH + 1);
        assert!(!paths(&reader).contains(&root.join("record-0.txt").to_str().unwrap().to_owned()));
    }

    #[test]
    fn should_auto_vacuum_respects_size_and_reclaimable_thresholds() {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;

        // (a) ~1.9 GB DB with ~47% free -> vacuum.
        assert!(should_auto_vacuum(1_900 * MIB, 900 * MIB));

        // (b) 12 GB DB even with 20% free -> skip to avoid freezing large vector DBs.
        assert!(!should_auto_vacuum(12 * GIB, 12 * GIB / 5));

        // (c) 1 GB DB with 20 MB free -> skip (below 64 MiB and below 15%).
        assert!(!should_auto_vacuum(GIB, 20 * MIB));

        // (d) Exact boundary values: 4 GiB max size, 64 MiB min free, 15% min ratio.
        assert!(!should_auto_vacuum(0, 0));
        assert!(should_auto_vacuum(400 * MIB, 64 * MIB));
        assert!(!should_auto_vacuum(400 * MIB, 64 * MIB - 1));
        assert!(should_auto_vacuum(1_000_000_000, 150_000_000));
        assert!(!should_auto_vacuum(1_000_000_000, 149_999_999));
        // At exactly 4 GiB, ceil(4 GiB * 0.15) = 644_245_095 bytes.
        assert!(should_auto_vacuum(4 * GIB, 644_245_095));
        assert!(!should_auto_vacuum(4 * GIB, 644_245_094));
        assert!(!should_auto_vacuum(4 * GIB + 1, 2 * GIB));
    }

    #[test]
    fn database_page_bytes_reports_live_sqlite_freelist_growth() {
        let fixture = Fixture::new("page-bytes");
        let database = fixture.0.join("index.db");
        let (conn, _lease) = open_write(&database, true).unwrap();
        conn.execute_batch(
            "CREATE TABLE scratch(payload BLOB);
             WITH RECURSIVE cnt(x) AS (
                 SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 128
             )
             INSERT INTO scratch SELECT zeroblob(4096) FROM cnt;",
        )
        .unwrap();
        let (total_before, free_before) = database_page_bytes(&conn).unwrap();
        assert!(total_before >= 128 * 4096);
        assert_eq!(free_before, 0);

        conn.execute_batch("DELETE FROM scratch;").unwrap();
        let (total_after, free_after) = database_page_bytes(&conn).unwrap();
        assert_eq!(total_after, total_before);
        assert!(free_after >= 128 * 4096);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn non_recursive_apply_changes_on_invisible_ancestor_preserves_indexed_subtree() {
        let fixture = Fixture::new("non-recursive-ancestor");
        let database = fixture.0.join("index.db");
        let scope = Scope {
            roots: vec![PathBuf::from("/")],
            ..Scope::default()
        };
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        restrict_scope(&mut conn, &coverage).unwrap();
        let seeded = [
            (10_i64, "/Users", "Users", "directory"),
            (11, "/Users/lumen-test/docs", "docs", "directory"),
            (12, "/Users/lumen-test/docs/note.txt", "note.txt", "file"),
            (13, "/System/Applications", "Applications", "directory"),
            (14, "/System/Applications/Fake.app", "Fake.app", "directory"),
        ];
        for (id, path, display, kind) in seeded {
            let lowered = display.to_ascii_lowercase();
            let path_norm = path.to_ascii_lowercase();
            conn.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,?4,'local',?5,'','',?6,100)",
                params![id, path, display, kind, lowered, path_norm],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 VALUES(?1,?2,'','',?3)",
                params![id, lowered, path_norm],
            )
            .unwrap();
        }
        let targets = std::collections::BTreeMap::from([
            (PathBuf::from("/"), false),
            (PathBuf::from("/System"), false),
        ]);
        apply_changes(&mut conn, &coverage, targets).unwrap();
        let indexed = paths(&conn);
        for (_, path, _, _) in seeded {
            assert!(
                indexed.contains(&path.to_owned()),
                "non-recursive change on invisible ancestor wiped {path}"
            );
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn non_recursive_apply_changes_on_replaced_directory_preserves_nested_children() {
        let fixture = Fixture::new("non-recursive-replace");
        let root = fixture.0.join("files");
        let nested = root.join("dir").join("sub");
        fs::create_dir_all(&nested).unwrap();
        let keep = nested.join("keep.txt");
        fs::write(&keep, "keep me").unwrap();
        let database = fixture.0.join("index.db");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        scan(&database, &scope).unwrap();
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        let dir_path = root.join("dir");
        conn.execute(
            "UPDATE item SET availability='placeholder' WHERE path=?1",
            [dir_path.to_str().unwrap()],
        )
        .unwrap();
        let targets = std::collections::BTreeMap::from([(dir_path.clone(), false)]);
        apply_changes(&mut conn, &coverage, targets).unwrap();
        assert!(paths(&conn).contains(&keep.to_str().unwrap().to_owned()));
        let availability: String = conn
            .query_row(
                "SELECT availability FROM item WHERE path=?1",
                [dir_path.to_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(availability, "local");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn one_level_symlinks_allow_cask_style_system_targets_while_blocking_credentials_and_ancestors()
    {
        use std::os::unix::fs::symlink;

        let scope = Scope::default();
        assert!(
            !scope
                .is_sensitive_excluded(Path::new("/opt/homebrew/Caskroom/iterm2/3.5.0/iTerm.app"))
                && !scope.is_traversal_ancestor(Path::new(
                    "/opt/homebrew/Caskroom/iterm2/3.5.0/iTerm.app"
                ))
        );
        assert!(scope.is_sensitive_excluded(Path::new("/Users/example/.ssh/id_rsa")));
        assert!(scope.is_sensitive_excluded(Path::new("/Users/example/.codex/auth.json")));
        assert!(scope.is_traversal_ancestor(Path::new("/Users/example/.codex")));
        assert!(scope.is_traversal_ancestor(Path::new("/Users/example/Library")));

        let fixture = Fixture::new("symlink-targets");
        let root = fixture.0.join("apps");
        let codex = fixture.0.join(".codex");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(codex.join("skills")).unwrap();
        fs::write(codex.join("auth.json"), "{}").unwrap();
        let system_bin = Path::new("/usr/bin/true");
        let system_link = root.join("true-tool");
        if system_bin.exists() {
            symlink(system_bin, &system_link).unwrap();
        }
        let auth_link = root.join("auth-link.json");
        symlink(codex.join("auth.json"), &auth_link).unwrap();
        let ancestor_link = root.join("codex-dir");
        symlink(&codex, &ancestor_link).unwrap();

        let database = fixture.0.join("index.db");
        let walk_scope = Scope {
            roots: vec![root.clone(), codex.join("skills")],
            ..Scope::default()
        };
        scan(&database, &walk_scope).unwrap();
        let conn = rusqlite::Connection::open(&database).unwrap();
        let indexed = paths(&conn);
        if system_bin.exists() {
            assert!(indexed.contains(&system_link.to_str().unwrap().to_owned()));
        }
        assert!(!indexed.contains(&auth_link.to_str().unwrap().to_owned()));
        assert!(!indexed.contains(&ancestor_link.to_str().unwrap().to_owned()));
    }

    #[test]
    fn windows_filetime_and_five_field_stamp_contract() {
        assert_eq!(win_filetime_to_unix(116_444_736_000_000_000), (0, 0));
        assert_eq!(
            win_filetime_to_unix(116_444_736_000_000_000 + 17_000_000_005_000_000),
            (1_700_000_000, 500_000_000)
        );
        assert_eq!(win_filetime_to_unix(0), (-11_644_473_600, 0));

        let stamp_a = "0:32:4096:1700000000:500000000";
        let stamp_b = "0:32:4096:1700000000:500000000:docx-v1";
        assert_eq!(stamp_prefix(stamp_a), Some(stamp_a));
        assert_eq!(stamp_prefix(stamp_b), Some(stamp_a));
        assert!(stamp_matches(stamp_a, stamp_b));
        assert_eq!(split_document_version(stamp_b), Some((stamp_a, "docx-v1")));
        assert!(document_version_matches(stamp_b, stamp_b));
        assert!(!document_version_matches(
            stamp_b,
            "0:36:4096:1700000000:500000000:docx-v1"
        ));
    }

    #[test]
    fn explicit_regular_file_root_counts_as_readable_and_scans_without_rollback() {
        let fixture = Fixture::new("file-root");
        let root_file = fixture.0.join("single.txt");
        fs::write(&root_file, "explicit file root payload").unwrap();
        let database = fixture.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![root_file.clone()],
            documents: true,
            ..Scope::default()
        };
        let stats = scan(&database, &scope).unwrap();
        assert_eq!(stats.entries_visited, 1);

        let conn = Connection::open(&database).unwrap();
        assert_eq!(paths(&conn), vec![root_file.to_str().unwrap().to_owned()]);
        let hits = crate::search(
            &conn,
            "explicit file root payload",
            crate::Mode::Text,
            10,
            None,
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, root_file.to_str().unwrap());

        // Missing regular file root must still fail manual scan rollback guard.
        let missing_scope = Scope {
            roots: vec![fixture.0.join("missing.txt")],
            ..Scope::default()
        };
        assert!(scan(&database, &missing_scope).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apply_changes_keeps_explicit_venv_root_traversable() {
        let fixture = Fixture::new("explicit-venv");
        let venv = fixture.0.join("venv");
        let bin = venv.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let activate = bin.join("activate");
        fs::write(&activate, "export VIRTUAL_ENV").unwrap();
        let database = fixture.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![venv.clone()],
            ..Scope::default()
        };
        scan(&database, &scope).unwrap();
        let coverage = Coverage::new(database.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        assert!(paths(&conn).contains(&activate.to_str().unwrap().to_owned()));

        let added = bin.join("python3");
        fs::write(&added, "").unwrap();
        let targets = std::collections::BTreeMap::from([(venv.clone(), true)]);
        apply_changes(&mut conn, &coverage, targets).unwrap();
        let indexed = paths(&conn);
        assert!(indexed.contains(&activate.to_str().unwrap().to_owned()));
        assert!(indexed.contains(&added.to_str().unwrap().to_owned()));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn mark_stale_purges_descendants_without_matching_similar_prefix_siblings() {
        let fixture = Fixture::new("mark-stale-bounds");
        let database = fixture.0.join("index.db");
        let (mut conn, _lease) = open_write(&database, true).unwrap();
        #[cfg(windows)]
        let (target, child, sibling, observed_keep) = (
            r"C:\Users\alice\dir",
            r"C:\Users\alice\dir\sub\note.txt",
            r"C:\Users\alice\dir2\keep.txt",
            r"C:\Users\alice\dir\still-here.txt",
        );
        #[cfg(not(windows))]
        let (target, child, sibling, observed_keep) = (
            "/Users/alice/dir",
            "/Users/alice/dir/sub/note.txt",
            "/Users/alice/dir2/keep.txt",
            "/Users/alice/dir/still-here.txt",
        );
        for (id, path) in [
            (1_i64, target),
            (2, child),
            (3, sibling),
            (4, observed_keep),
        ] {
            conn.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,'n','file','local','n','','',?2,100)",
                params![id, path],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
                 VALUES(?1,'n','','',?2)",
                params![id, path],
            )
            .unwrap();
        }
        let tx = begin(&mut conn).unwrap();
        tx.execute("INSERT INTO observed VALUES(4)", []).unwrap();
        mark_stale(&tx, Path::new(target), true).unwrap();
        let removed = purge(&tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(removed, 2);
        let mut expected = vec![observed_keep, sibling];
        expected.sort();
        assert_eq!(paths(&conn), expected);
        drop((conn, _lease));
    }

    #[cfg(windows)]
    #[test]
    fn walk_never_descends_windows_directory_reparse_point() {
        let root = crate::absolute(&std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-win-junction-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let watched = root.join("watched");
        let external_target = root.join("external_target");
        fs::create_dir_all(&watched).unwrap();
        fs::create_dir_all(&external_target).unwrap();
        fs::write(watched.join("local.txt"), "local").unwrap();
        fs::write(external_target.join("secret_inside.txt"), "secret").unwrap();

        let junction = watched.join("junction_dir");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().unwrap(),
                external_target.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J must succeed");

        let database = root.join("index.sqlite");
        scan(
            &database,
            &Scope {
                roots: vec![watched.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let conn = Connection::open(&database).unwrap();
        let indexed = paths(&conn);
        assert!(indexed.iter().any(|p| p.ends_with("local.txt")));
        assert!(
            !indexed.iter().any(|p| p.contains("secret_inside.txt")),
            "walk descended into Windows directory junction: {indexed:?}"
        );
        drop(conn);
        let _ = fs::remove_dir(&junction);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parent_norm_cache_matches_full_norm_across_root_nested_and_nfkc_paths() {
        let mut cache = HashMap::new();
        let samples = [
            "/",
            "/Applications",
            "/Users/Alice/Desktop/代谢研究-001.txt",
            "/Users/Alice/Desktop/e\u{301}cole/RE\u{301}SUME\u{301}.PDF",
            "/Users/Alice/Desktop/ＡＢＣ/\u{FB01}le\u{2024}txt",
            "/private/tmp//double/slash.txt",
            "/private/tmp/trailing/",
            r"C:\Users\Alice\Doc.TXT",
            r"C:\RootFile.txt",
            "relative.txt",
        ];
        for raw in samples {
            let path = Path::new(raw);
            let display = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(raw);
            let name_norm = norm(display);
            assert_eq!(
                normalize_path(&mut cache, raw, display, &name_norm),
                norm(raw),
                "normalize_path diverged for {raw:?}"
            );
        }
        // Repeated sibling children must reuse cached prefix identically.
        for i in 0..20 {
            let p = format!("/Users/Alice/Desktop/e\u{301}cole/Report-{i:02}.TXT");
            let display = format!("Report-{i:02}.TXT");
            assert_eq!(
                normalize_path(&mut cache, &p, &display, &norm(&display)),
                norm(&p)
            );
        }
    }

    #[test]
    fn save_document_with_normalized_matches_save_document() {
        let fixture = Fixture::new("save-doc-norm");
        let root = fixture.0.join("files");
        fs::create_dir(&root).unwrap();
        let file = root.join("doc.txt");
        fs::write(&file, "hello").unwrap();
        let database = fixture.0.join("index.db");
        scan(
            &database,
            &Scope {
                roots: vec![root],
                ..Scope::default()
            },
        )
        .unwrap();
        let (conn, _lease) = open_write(&database, true).unwrap();
        let id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?1",
                [file.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        let extracted = crate::content::Extracted {
            body: "RE\u{301}SUME\u{301} Alpha".to_owned(),
            pages: vec![crate::content::PageSpan {
                number: 1,
                start: 0,
                end: 10,
            }],
        };
        let pre_norm = norm(&extracted.body);
        assert!(
            save_document_with_normalized(&conn, id, "1:2:3:4:5:docx-v1", &extracted, &pre_norm)
                .unwrap()
        );
        let (stored_body, stored_norm): (String, String) = conn
            .query_row(
                "SELECT body,normalized FROM document WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_body, extracted.body);
        assert_eq!(stored_norm, pre_norm);
        assert!(save_document(&conn, id, "1:2:3:4:6:docx-v1", &extracted).unwrap());
        let stored_norm_2: String = conn
            .query_row("SELECT normalized FROM document WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored_norm_2, pre_norm);
    }

    #[cfg(unix)]
    #[test]
    fn with_test_pdf_timeout_overrides_and_restores_on_return_and_panic() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(TEST_PDF_TIMEOUT.with(|c| c.get()), Duration::from_secs(15));
        let fixture = Fixture::new("pdf-timeout-tls");
        let helper_path = fixture.0.join("slow-pdf-helper");
        fs::write(&helper_path, "#!/bin/sh\ncat >/dev/null\nsleep 2\n").unwrap();
        fs::set_permissions(&helper_path, fs::Permissions::from_mode(0o755)).unwrap();
        let helper = PdfExtractor::manual(&helper_path);

        let elapsed = with_test_pdf_timeout(Duration::from_millis(80), || {
            assert_eq!(
                TEST_PDF_TIMEOUT.with(|c| c.get()),
                Duration::from_millis(80)
            );
            let started = Instant::now();
            let err = extract_pdf(b"%PDF-1.4\n".to_vec(), &helper)
                .err()
                .expect("slow helper must time out");
            assert_eq!(
                err.downcast_ref::<std::io::Error>().map(|e| e.kind()),
                Some(std::io::ErrorKind::TimedOut)
            );
            started.elapsed()
        });
        assert!(elapsed < Duration::from_secs(1));
        assert_eq!(TEST_PDF_TIMEOUT.with(|c| c.get()), Duration::from_secs(15));

        let panicked = std::panic::catch_unwind(|| {
            with_test_pdf_timeout(Duration::from_millis(25), || {
                panic!("unwind check");
            });
        });
        assert!(panicked.is_err());
        assert_eq!(TEST_PDF_TIMEOUT.with(|c| c.get()), Duration::from_secs(15));
    }

    #[test]
    fn parallel_reconcile_preserves_multi_dir_incremental_changes_and_deletions() {
        let fixture = Fixture::new("parallel-reconcile");
        let root = fixture.0.join("corpus");
        for dir in 0..8 {
            let sub = root.join(format!("dir-{dir:02}"));
            fs::create_dir_all(&sub).unwrap();
            for file in 0..25 {
                let name = if file % 4 == 0 {
                    format!("代谢研究-{dir:02}-{file:02}.txt")
                } else {
                    format!("item-{dir:02}-{file:02}.txt")
                };
                fs::write(sub.join(name), "").unwrap();
            }
        }
        let database = fixture.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        let s1 = scan(&database, &scope).unwrap();
        assert_eq!(s1.items, 1 + 8 + 200);
        assert_eq!(
            s1.bulk_directories,
            if cfg!(any(target_os = "macos", windows)) {
                9
            } else {
                0
            }
        );

        // Delete 4 files, rename 2, create 3, modify mtime on 1 -> rescan (!cold).
        fs::remove_file(root.join("dir-00").join("item-00-01.txt")).unwrap();
        fs::remove_file(root.join("dir-01").join("代谢研究-01-04.txt")).unwrap();
        fs::remove_file(root.join("dir-02").join("item-02-02.txt")).unwrap();
        fs::remove_file(root.join("dir-03").join("item-03-03.txt")).unwrap();
        fs::rename(
            root.join("dir-04").join("item-04-05.txt"),
            root.join("dir-04").join("renamed-04-05.txt"),
        )
        .unwrap();
        fs::rename(
            root.join("dir-05").join("代谢研究-05-08.txt"),
            root.join("dir-05").join("房颤入组-05-08.txt"),
        )
        .unwrap();
        for n in 0..3 {
            fs::write(root.join("dir-06").join(format!("new-{n}.txt")), "").unwrap();
        }
        let touched = root.join("dir-07").join("item-07-01.txt");
        fs::File::options()
            .write(true)
            .open(&touched)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();

        let s2 = scan(&database, &scope).unwrap();
        assert_eq!(s2.items, 1 + 8 + 200 - 4 + 3);
        let conn = super::super::open_read(&database).unwrap();
        let indexed = paths(&conn);
        assert_eq!(indexed.len(), s2.items as usize);
        assert!(
            !indexed.contains(
                &root
                    .join("dir-00")
                    .join("item-00-01.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        assert!(
            !indexed.contains(
                &root
                    .join("dir-04")
                    .join("item-04-05.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        assert!(
            indexed.contains(
                &root
                    .join("dir-04")
                    .join("renamed-04-05.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        assert!(
            indexed.contains(
                &root
                    .join("dir-05")
                    .join("房颤入组-05-08.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        let touched_mtime: i64 = conn
            .query_row(
                "SELECT mtime FROM item WHERE path=?1",
                [touched.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(touched_mtime, 1_700_000_000);
        // Verify pinyin populated accurately on renamed Han file across all platforms.
        let (full, initials): (String, String) = conn
            .query_row(
                "SELECT full,initials FROM item WHERE display='房颤入组-05-08.txt'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(full, "fangchanruzu0508txt");
        assert_eq!(initials, "fcrz00t");

        // Overlapping roots on non-cold rescan must preserve exact distinct item count.
        let overlap_scope = Scope {
            roots: vec![root.clone(), root.join("dir-00")],
            ..Scope::default()
        };
        let s3 = scan(&database, &overlap_scope).unwrap();
        assert_eq!(s3.items, s2.items);
        assert_eq!(paths(&conn).len(), s2.items as usize);
    }

    #[test]
    fn parallel_reconcile_streams_multiple_write_batches_cleanly() {
        let fixture = Fixture::new("parallel-batches");
        let root = fixture.0.join("corpus");
        for dir in 0..10 {
            let sub = root.join(format!("bucket-{dir:02}"));
            fs::create_dir_all(&sub).unwrap();
            for file in 0..(WRITE_BATCH / 10 + 15) {
                fs::write(sub.join(format!("entry-{dir:02}-{file:04}.txt")), "").unwrap();
            }
        }
        let expected_total = 1 + 10 + 10 * (WRITE_BATCH / 10 + 15);
        let database = fixture.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        let s1 = scan(&database, &scope).unwrap();
        assert_eq!(s1.items as usize, expected_total);

        let conn = super::super::open_read(&database).unwrap();
        assert_eq!(paths(&conn).len(), expected_total);
        drop(conn);

        // Second full reconcile with 1 deletion and 1 creation exercises multi-batch !cold fast path.
        fs::remove_file(root.join("bucket-00").join("entry-00-0000.txt")).unwrap();
        fs::write(root.join("bucket-09").join("added.txt"), "").unwrap();
        let s2 = scan(&database, &scope).unwrap();
        assert_eq!(s2.items as usize, expected_total);
        let conn = super::super::open_read(&database).unwrap();
        let indexed = paths(&conn);
        assert_eq!(indexed.len(), expected_total);
        assert!(
            !indexed.contains(
                &root
                    .join("bucket-00")
                    .join("entry-00-0000.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        assert!(
            indexed.contains(
                &root
                    .join("bucket-09")
                    .join("added.txt")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_open_resident_document_allows_local_and_rejects_stale_stamp() {
        let fixture = Fixture::new("open-resident-doc");
        let file = fixture.0.join("doc.txt");
        fs::write(&file, b"initial content").unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        let opened = open_resident_document(&file, &meta).unwrap();
        assert!(opened.is_some());
        drop(opened);

        fs::write(&file, b"modified longer content").unwrap();
        assert!(open_resident_document(&file, &meta).unwrap().is_none());
    }

    #[test]
    fn external_volume_default_denies_preserve_windows_dev_folders() {
        let win_denies = external_volume_default_denies(Path::new(r"D:\"), true);
        assert!(
            !win_denies.contains(&Path::new(r"D:\").join("dev")),
            "Windows external drives must never deny D:\\dev: {win_denies:?}"
        );
        assert!(win_denies.contains(&Path::new(r"D:\").join("Windows")));
        assert!(win_denies.contains(&Path::new(r"D:\").join("$Recycle.Bin")));

        let mac_denies = external_volume_default_denies(Path::new("/Volumes/Ext"), false);
        assert!(mac_denies.contains(&Path::new("/Volumes/Ext/dev").to_path_buf()));
    }

    #[test]
    fn filename_filter_excludes_sidecars_preserves_matching_root_handles_symlinks_and_diagnose() {
        let fixture = Fixture::new("filename-filter-full");
        // Scan root itself is named `build` to verify `deny_folders: ["build"]` does NOT wipe the root!
        let root = fixture.0.join("build");
        let meta_dir = root.join("assets.meta");
        let gen_cache = root.join("generated-cache");
        let nested_build = root.join("sub").join("build");
        fs::create_dir_all(&meta_dir).unwrap();
        fs::create_dir_all(&gen_cache).unwrap();
        fs::create_dir_all(&nested_build).unwrap();

        let hero = root.join("hero.png");
        let hero_meta = root.join("hero.png.meta");
        let data_bytes = root.join("data.bytes");
        let data_byte = root.join("data.byte");
        let in_meta_dir = meta_dir.join("nested.txt");
        let in_gen_cache = gen_cache.join("dump.txt");
        let in_nested_build = nested_build.join("ignored.txt");

        fs::write(&hero, b"png").unwrap();
        fs::write(&hero_meta, b"guid: 123").unwrap();
        fs::write(&data_bytes, b"bytes").unwrap();
        fs::write(&data_byte, b"byte").unwrap();
        fs::write(&in_meta_dir, b"dir ending in .meta stays indexed").unwrap();
        fs::write(&in_gen_cache, b"generated cache").unwrap();
        fs::write(&in_nested_build, b"nested build").unwrap();

        #[cfg(unix)]
        let symlink_to_meta = {
            let link = root.join("alias.txt");
            std::os::unix::fs::symlink(&hero_meta, &link).unwrap();
            link
        };
        #[cfg(unix)]
        let symlink_to_cache = {
            let link = root.join("cache-link.txt");
            std::os::unix::fs::symlink(&in_gen_cache, &link).unwrap();
            link
        };

        let database = fixture.0.join("index.sqlite");
        let base_scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        let has = |list: &[String], p: &Path| list.iter().any(|s| s == p.to_str().unwrap());

        // 1. Initial scan without filename_filter indexes everything.
        scan(&database, &base_scope).unwrap();
        let conn = super::super::open_read(&database).unwrap();
        let initial = paths(&conn);
        assert!(has(&initial, &hero_meta));
        assert!(has(&initial, &in_gen_cache));
        assert!(has(&initial, &in_nested_build));
        drop(conn);

        // 2. Scan with noisy/unnormalized filename_filter prunes excluded items, keeps root `build/`
        //    and directory `assets.meta/`, and canonicalizes saved rules.
        let filtered_scope = Scope {
            roots: vec![root.clone()],
            filename_filter: crate::FilenameFilter {
                deny_extensions: vec![" .META ".into(), "meta".into(), "*.byte".into(), "".into()],
                deny_folders: vec![
                    "generated-cache/".into(),
                    "BUILD\\".into(),
                    "  ".into(),
                    "build".into(),
                ],
            },
            ..Scope::default()
        };
        scan(&database, &filtered_scope).unwrap();

        let conn = super::super::open_read(&database).unwrap();
        let saved = super::super::saved_index_scope(&conn).unwrap().unwrap();
        assert_eq!(saved.filename_filter.deny_extensions, vec!["meta", "byte"]);
        assert_eq!(
            saved.filename_filter.deny_folders,
            vec!["generated-cache", "BUILD"]
        );

        let indexed = paths(&conn);
        assert!(
            has(&indexed, &hero),
            "normal file inside scan root named `build` must remain indexed"
        );
        assert!(
            has(&indexed, &data_bytes),
            "`.bytes` must not be matched by `byte`"
        );
        assert!(
            has(&indexed, &in_meta_dir),
            "directory ending in `.meta` must not be excluded by file extension rule"
        );
        assert!(!has(&indexed, &hero_meta));
        assert!(!has(&indexed, &data_byte));
        assert!(!has(&indexed, &in_gen_cache));
        assert!(!has(&indexed, &in_nested_build));
        #[cfg(unix)]
        {
            assert!(
                !has(&indexed, &symlink_to_meta),
                "symlink pointing to excluded extension must be excluded"
            );
            assert!(
                !has(&indexed, &symlink_to_cache),
                "symlink pointing into excluded folder must be excluded"
            );
        }
        drop(conn);

        // 3. Single-file diagnosis accurately reports excluded files vs NotFile for `.meta` directory.
        use crate::diagnose::Reason;
        assert_eq!(
            crate::diagnose::diagnose(&database, &hero).name,
            Reason::Indexed
        );
        assert_eq!(
            crate::diagnose::diagnose(&database, &hero_meta).name,
            Reason::Excluded
        );
        assert_eq!(
            crate::diagnose::diagnose(&database, &in_gen_cache).name,
            Reason::Excluded
        );
        assert_eq!(
            crate::diagnose::diagnose(&database, &meta_dir).name,
            Reason::NotFile,
            "diagnosing a directory ending in `.meta` must report not_file, not excluded"
        );
        #[cfg(unix)]
        assert_eq!(
            crate::diagnose::diagnose(&database, &symlink_to_meta).name,
            Reason::Excluded
        );

        // 4. Clearing filename_filter restores previously excluded files cleanly.
        scan(&database, &base_scope).unwrap();
        let conn = super::super::open_read(&database).unwrap();
        let restored = paths(&conn);
        assert!(has(&restored, &hero_meta));
        assert!(has(&restored, &in_gen_cache));
    }

    #[test]
    fn scan_with_control_cancels_when_watch_stop_is_set() {
        let dir = Fixture::new("scan-cancel");
        let root = dir.0.join("docs");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("note.txt"), "hello").unwrap();
        let database = dir.0.join("index.sqlite");
        let stop = crate::WatchStop::new();
        stop.stop();
        let scope = Scope {
            roots: vec![root],
            ..Scope::default()
        };
        let err = scan_with_control(&database, &scope, None, Some(&stop))
            .expect_err("pre-stopped WatchStop must cancel scan_with_control");
        assert!(err.to_string().contains("cancelled"), "got: {err}");
        assert!(
            !database.exists(),
            "cancelled cold scan must not create or mark an index reconciled"
        );
    }

    struct MockProvider {
        candidates: Vec<MftCandidateEntry>,
        deny_probe: bool,
    }
    impl MftVolumeProvider for MockProvider {
        fn probe_volume(&self, _req: &MftVolumeRequest) -> std::result::Result<(), String> {
            if self.deny_probe {
                Err("mft_access_denied".to_string())
            } else {
                Ok(())
            }
        }
        fn enumerate_volume_batches(
            &self,
            _req: &MftVolumeRequest,
            cancel: &AtomicBool,
            on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> Result<()>,
        ) -> Result<MftEnumOutcome> {
            if cancel.load(Ordering::Acquire) {
                return Ok(MftEnumOutcome::Cancelled);
            }
            on_batch(self.candidates.clone())?;
            Ok(MftEnumOutcome::Completed(MftEnumSummary {
                enumerated: self.candidates.len() as u64,
                skipped_cyclic_or_deep: 0,
                peak_working_set_bytes: 0,
                journal_id: 1,
                baseline_usn: 10,
            }))
        }
    }

    #[test]
    fn mft_finds_hard_links_when_only_the_out_of_scope_name_is_in_the_journal() {
        let dir = Fixture::new("mft-scoped-aliases");
        let root = dir.0.join("corpus");
        let nested = root.join("nested");
        let denied = root.join("denied");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&denied).unwrap();
        let outside = dir.0.join("outside.txt");
        let direct = root.join("direct.txt");
        let visible = nested.join("visible.txt");
        let hidden = denied.join("hidden.txt");
        fs::write(&outside, b"payload").unwrap();
        for alias in [&direct, &visible, &hidden] {
            fs::hard_link(&outside, alias).unwrap();
        }

        // A scoped FSCTL_ENUM_USN_DATA provider may have no leaf row for
        // this FRN: the one representative name belongs to another directory.
        let provider = MockProvider {
            candidates: [&nested, &denied]
                .into_iter()
                .map(|path| {
                    // The MFT provider emits drive-letter paths even when the
                    // caller supplied a verbatim root (e.g. fs::canonicalize).
                    #[cfg(windows)]
                    let path = Path::new(path.to_str().unwrap().trim_start_matches(r"\\?\"));
                    MftCandidateEntry {
                        path: path.to_path_buf(),
                        file_attributes: 0x10,
                        is_directory: true,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    }
                })
                .collect(),
            deny_probe: false,
        };
        let db = dir.0.join("mft.sqlite");
        let coverage = Coverage::new(
            db.clone(),
            &Scope {
                roots: vec![root.clone()],
                deny: vec![denied.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let (mut conn, _lease) = open_write(&db, true).unwrap();
        restrict_scope(&mut conn, &coverage).unwrap();
        let mut previous_id = None;
        for warm in [false, true] {
            if warm {
                fs::remove_file(&direct).unwrap();
            }
            let result = reconcile_mft_roots_tracked(
                &mut conn,
                &coverage,
                std::slice::from_ref(&root),
                b'C',
                &provider,
                Some(1),
                Some(10),
                None,
                None,
            )
            .unwrap();
            assert!(matches!(result, MftVolumeIngestOutcome::Completed { .. }));
            let indexed = paths(&conn);
            let has = |path: &Path| indexed.iter().any(|s| Path::new(s) == path);
            assert!(has(&visible), "missing nested alias: {indexed:?}");
            assert_eq!(has(&direct), !warm);
            assert!(!has(&outside) && !has(&hidden) && !has(&denied));
            let (id, size): (i64, i64) = conn
                .query_row(
                    "SELECT i.id,s.bytes FROM item i JOIN item_size s ON i.id=s.id WHERE i.path=?",
                    [visible.to_str().unwrap()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(size, 7);
            assert_eq!(*previous_id.get_or_insert(id), id);
        }
    }

    #[cfg(windows)]
    #[test]
    fn mft_matches_only_the_same_drive_and_rebases_to_the_configured_prefix() {
        let root = PathBuf::from(r"\\?\C:\Corpus");
        let roots = std::slice::from_ref(&root);
        assert_eq!(
            rebase_to_matching_root(Path::new(r"c:\CORPUS\nested"), roots),
            Some(root.join("nested"))
        );
        for outside in [
            r"D:\Corpus\nested",
            r"C:\CorpusX\nested",
            r"\\server\Corpus\nested",
        ] {
            assert!(rebase_to_matching_root(Path::new(outside), roots).is_none());
        }
        let dos = PathBuf::from(r"C:\Corpus");
        assert_eq!(
            rebase_to_matching_root(&root.join("nested"), std::slice::from_ref(&dos)),
            Some(dos.join("nested"))
        );
    }

    #[test]
    fn mft_ingestion_enforces_coverage_ancestors_hardlinks_real_metadata_acl_and_cancel() {
        let dir = Fixture::new("mft-ingest-core");
        let root = dir.0.join("workspace");
        let denied_dir = root.join("denied");
        let cachedir = root.join("cache");
        let venv_dir = root.join("myvenv");
        let secret_dir = root.join("secret");
        fs::create_dir_all(&denied_dir).unwrap();
        fs::create_dir_all(&cachedir).unwrap();
        fs::create_dir_all(&venv_dir).unwrap();
        fs::create_dir_all(&secret_dir).unwrap();

        let real_file = root.join("report.txt");
        let payload = b"real file payload bytes (exact 41 bytes!)";
        fs::write(&real_file, payload).unwrap();
        let link_file = root.join("report_hardlink.txt");
        fs::hard_link(&real_file, &link_file).unwrap();

        fs::write(denied_dir.join("blocked.txt"), "denied").unwrap();
        fs::write(
            cachedir.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        fs::write(cachedir.join("cached_artifact.txt"), "cache").unwrap();
        fs::write(venv_dir.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        fs::write(venv_dir.join("site_pkg.py"), "print(1)\n").unwrap();
        let secret_file = secret_dir.join("top_secret.txt");
        fs::write(&secret_file, "classified").unwrap();

        #[cfg(unix)]
        let locked_secret = {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&secret_dir, fs::Permissions::from_mode(0o000));
            // Root/CI superuser may still bypass chmod 000; detect whether ACL actually blocks.
            fs::read_dir(&secret_dir).is_err()
        };

        #[cfg(unix)]
        struct RestorePerm(PathBuf);
        #[cfg(unix)]
        impl Drop for RestorePerm {
            fn drop(&mut self) {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            }
        }
        #[cfg(unix)]
        let _restore = RestorePerm(secret_dir.clone());

        let db = dir.0.join("mft.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            deny: vec![denied_dir.clone()],
            ..Scope::default()
        };
        let coverage = Coverage::new(db.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&db, true).unwrap();
        restrict_scope(&mut conn, &coverage).unwrap();

        let candidates = vec![
            MftCandidateEntry {
                path: real_file.clone(),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
            MftCandidateEntry {
                path: link_file.clone(),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
            MftCandidateEntry {
                path: denied_dir.join("blocked.txt"),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
            MftCandidateEntry {
                path: cachedir.join("cached_artifact.txt"),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
            MftCandidateEntry {
                path: venv_dir.join("site_pkg.py"),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
            MftCandidateEntry {
                path: secret_file.clone(),
                file_attributes: 0x20,
                is_directory: false,
                is_cloud_placeholder: false,
                is_reparse_point: false,
            },
        ];

        // 1. Pre-cancelled WatchStop must cancel cleanly.
        let pre_stop = crate::WatchStop::new();
        pre_stop.stop();
        let cancelled = reconcile_mft_roots_tracked(
            &mut conn,
            &coverage,
            std::slice::from_ref(&root),
            b'C',
            &MockProvider {
                candidates: candidates.clone(),
                deny_probe: false,
            },
            Some(1),
            Some(10),
            None,
            Some(&pre_stop),
        )
        .unwrap();
        assert!(matches!(cancelled, MftVolumeIngestOutcome::Cancelled));

        // 2. Probe denial returns Fallback cleanly.
        let fallback = reconcile_mft_roots_tracked(
            &mut conn,
            &coverage,
            std::slice::from_ref(&root),
            b'C',
            &MockProvider {
                candidates: candidates.clone(),
                deny_probe: true,
            },
            Some(1),
            Some(10),
            None,
            None,
        )
        .unwrap();
        assert!(matches!(
            fallback,
            MftVolumeIngestOutcome::Fallback { ref reason } if reason == "mft_access_denied"
        ));

        // 3. Successful ingestion enforces Coverage, CACHEDIR.TAG, Python venv, hardlinks, real size, and ACL.
        let ingested = reconcile_mft_roots_tracked(
            &mut conn,
            &coverage,
            std::slice::from_ref(&root),
            b'C',
            &MockProvider {
                candidates,
                deny_probe: false,
            },
            Some(1),
            Some(10),
            None,
            None,
        )
        .unwrap();
        let MftVolumeIngestOutcome::Completed { outcome, summary } = ingested else {
            panic!("expected MftVolumeIngestOutcome::Completed");
        };
        assert_eq!(outcome.readable_roots, 1);
        assert_eq!(summary.enumerated, 6);
        assert_eq!(summary.journal_id, 1);
        assert_eq!(summary.baseline_usn, 10);

        let received_tel = Arc::new(Mutex::new(Vec::new()));
        let tel_cb = Arc::clone(&received_tel);
        let policy = WindowsInitialIndexPolicy {
            mft_enabled: true,
            provider: None,
            on_telemetry: Some(Arc::new(move |items| {
                *tel_cb.lock().unwrap() = items;
            })),
        };
        policy.emit_telemetry(vec![VolumeInitialScanTelemetry {
            drive: "C:".to_string(),
            requested_engine: "mft".to_string(),
            effective_engine: "mft".to_string(),
            phase: "done".to_string(),
            enumerated: summary.enumerated,
            indexed: outcome.stats.items,
            ..VolumeInitialScanTelemetry::default()
        }]);
        assert_eq!(received_tel.lock().unwrap().len(), 1);

        let indexed = paths(&conn);
        assert!(indexed.contains(&real_file.to_string_lossy().into_owned()));
        assert!(indexed.contains(&link_file.to_string_lossy().into_owned()));
        assert!(
            !indexed.contains(
                &denied_dir
                    .join("blocked.txt")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert!(
            !indexed.contains(
                &cachedir
                    .join("cached_artifact.txt")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert!(!indexed.contains(&venv_dir.join("site_pkg.py").to_string_lossy().into_owned()));

        let stored_size: i64 = conn
            .query_row(
                "SELECT s.bytes FROM item i JOIN item_size s ON i.id=s.id WHERE i.path=?1",
                [real_file.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored_size, payload.len() as i64);

        #[cfg(unix)]
        if locked_secret {
            assert!(
                !indexed.contains(&secret_file.to_string_lossy().into_owned()),
                "ACL-denied child must not be indexed through MFT"
            );
            assert!(
                outcome.stats.entries_unreadable > 0,
                "ACL-denied ancestor must be accounted as unreadable"
            );
        }

        // A warm MFT rebuild retires only stale rows from this volume. A path
        // repeated across batches must retain its ID and count as one item.
        let previous_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?",
                [real_file.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        fs::remove_file(&link_file).unwrap();
        let entry = MftCandidateEntry {
            path: real_file.clone(),
            file_attributes: 0,
            is_directory: false,
            is_cloud_placeholder: false,
            is_reparse_point: false,
        };
        let provider = MockProvider {
            candidates: vec![entry; WORKER_BATCH + 1],
            deny_probe: false,
        };
        let warm = reconcile_mft_roots_tracked(
            &mut conn,
            &coverage,
            std::slice::from_ref(&root),
            b'C',
            &provider,
            Some(1),
            Some(10),
            None,
            None,
        )
        .unwrap();
        let MftVolumeIngestOutcome::Completed { outcome, .. } = warm else {
            panic!("warm rebuild failed")
        };
        assert_eq!(outcome.stats.items, 2); // root and one unique file
        assert!(!paths(&conn).contains(&link_file.to_string_lossy().into_owned()));
        let current_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?",
                [real_file.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(previous_id, current_id);

        // Standard reconcile_roots_tracked also succeeds on the same roots.
        let std_outcome =
            reconcile_roots_tracked(&mut conn, &coverage, std::slice::from_ref(&root), None)
                .unwrap();
        assert_eq!(std_outcome.readable_roots, 1);
        assert!(!std_outcome.unreadable_overflow);
        #[cfg(unix)]
        if locked_secret {
            assert!(std_outcome.unreadable_paths.contains(&secret_dir));
        }
    }

    #[test]
    fn parallel_mft_directory_batches_reconcile_multi_chunk_tree_and_preserve_hardlinks() {
        let dir = Fixture::new("mft-parallel-dirs");
        let root = dir.0.join("corpus");
        fs::create_dir_all(&root).unwrap();
        let outside = dir.0.join("outside-origin.txt");
        fs::write(&outside, "hardlink-from-outside").unwrap();

        let mut dir_candidates = Vec::new();
        // Create > MFT_WORKER_CHUNK_SIZE * 3 directories (out-of-order children before parents
        // included) so multiple worker threads concurrently list directory batches.
        for i in 0..110usize {
            let group = root.join(format!("group-{:03}", i / 10));
            let leaf_dir = group.join(format!("sub-{i:03}"));
            fs::create_dir_all(&leaf_dir).unwrap();
            fs::write(leaf_dir.join(format!("doc-{i}.txt")), format!("body-{i}")).unwrap();
            if i == 73 {
                fs::hard_link(&outside, leaf_dir.join("linked-alias.txt")).unwrap();
            }
            // Push child directory BEFORE parent group on odd indices to exercise
            // concurrent out-of-order ancestor memoization.
            if i % 2 == 1 {
                dir_candidates.push(MftCandidateEntry {
                    path: leaf_dir,
                    file_attributes: 0x10,
                    is_directory: true,
                    is_cloud_placeholder: false,
                    is_reparse_point: false,
                });
                if i % 10 == 1 {
                    dir_candidates.push(MftCandidateEntry {
                        path: group,
                        file_attributes: 0x10,
                        is_directory: true,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    });
                }
            } else {
                if i % 10 == 0 {
                    dir_candidates.push(MftCandidateEntry {
                        path: group,
                        file_attributes: 0x10,
                        is_directory: true,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    });
                }
                dir_candidates.push(MftCandidateEntry {
                    path: leaf_dir,
                    file_attributes: 0x10,
                    is_directory: true,
                    is_cloud_placeholder: false,
                    is_reparse_point: false,
                });
            }
        }

        let db = dir.0.join("mft-parallel.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        let coverage = Coverage::new(db.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&db, true).unwrap();
        restrict_scope(&mut conn, &coverage).unwrap();

        let outcome = reconcile_mft_roots_tracked(
            &mut conn,
            &coverage,
            std::slice::from_ref(&root),
            b'C',
            &MockProvider {
                candidates: dir_candidates,
                deny_probe: false,
            },
            Some(9),
            Some(42),
            None,
            None,
        )
        .unwrap();
        assert!(matches!(outcome, MftVolumeIngestOutcome::Completed { .. }));

        let mft_paths = paths(&conn);
        let alias = root
            .join("group-007")
            .join("sub-073")
            .join("linked-alias.txt");
        assert!(mft_paths.contains(&alias.to_string_lossy().into_owned()));

        // Compare against standard parallel walk: exact same indexed path set!
        let std_db = dir.0.join("std-parallel.sqlite");
        let std_cov = Coverage::new(std_db.clone(), &scope).unwrap();
        let (mut std_conn, _std_lease) = open_write(&std_db, true).unwrap();
        restrict_scope(&mut std_conn, &std_cov).unwrap();
        reconcile_roots_tracked(&mut std_conn, &std_cov, std::slice::from_ref(&root), None)
            .unwrap();
        assert_eq!(mft_paths, paths(&std_conn));
    }

    #[test]
    fn walk_flush_skips_image_observe_when_image_embedding_is_empty_and_invalidates_when_present() {
        let dir = Fixture::new("walk-image-observe-gate");
        let root = dir.0.join("photos");
        fs::create_dir_all(&root).unwrap();
        let img = root.join("sample.png");
        fs::write(&img, b"fake-png-v1").unwrap();

        let db = dir.0.join("img-gate.sqlite");
        let mut scope = Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        };
        scope.content_filter.enable_images = true;
        let coverage = Coverage::new(db.clone(), &scope).unwrap();
        let (mut conn, _lease) = open_write(&db, true).unwrap();
        restrict_scope(&mut conn, &coverage).unwrap();
        crate::image_search::ensure_schema(&conn).unwrap();

        // Install a SQLite trigger that would abort if `DELETE FROM image_embedding` or read
        // observe ran? SQLite triggers don't fire on SELECT, so verify `Walk::new` sets
        // `has_image_embeddings == false` when `image_embedding` has 0 rows, and `true` once
        // an embedding row exists, retiring stale embeddings on image edit!
        assert!(!table_has_image_embeddings(&conn).unwrap());
        let walk_empty = Walk::new(&conn, &coverage);
        assert!(!walk_empty.has_image_embeddings);
        drop(walk_empty);

        reconcile_roots_tracked(&mut conn, &coverage, std::slice::from_ref(&root), None).unwrap();
        let item_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?1",
                [img.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();

        // Seed a stale embedding stamp; next walk sees `has_image_embeddings == true` and retires it.
        conn.execute(
            "INSERT INTO image_embedding(id, model, stamp, vector) VALUES (?1, 'test-model', '0:0:1:1:0', X'0000')",
            [item_id],
        )
        .unwrap();
        assert!(table_has_image_embeddings(&conn).unwrap());
        fs::write(&img, b"fake-png-v2-longer").unwrap();
        reconcile_roots_tracked(&mut conn, &coverage, std::slice::from_ref(&root), None).unwrap();
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM image_embedding", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            remaining, 0,
            "stale image_embedding row must be invalidated when table is non-empty"
        );
    }
}
