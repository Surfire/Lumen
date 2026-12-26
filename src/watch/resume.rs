use super::fsevents;
use crate::{
    Result, Scope,
    index::{Coverage, resident_content_availability},
    platform,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CStr,
    fs::{self, OpenOptions},
    io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::IntoRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    ptr,
};

const DATA: &str = "/System/Volumes/Data";
const KEY: &str = "watch_checkpoint_v1";
const REPLAY_KEY: &str = "watch_replay_overlap_v1";

/// FullHistory intentionally returns events from before the saved ID. Only
/// deduplicate an exact, previously committed overlap at the same watermark.
pub(super) fn replay_overlap(
    cursor: u64,
    events: &std::collections::BTreeSet<(u64, PathBuf, bool)>,
) -> Option<String> {
    const MAX_REPLAY_BYTES: usize = 512 * 1024;
    if events.is_empty() {
        return None;
    }
    serde_json::to_string(&(cursor, events))
        .ok()
        .filter(|raw| raw.len() <= MAX_REPLAY_BYTES)
}

pub(super) fn already_replayed(conn: &Connection, overlap: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM info WHERE key=?1 AND value=?2)",
        params![REPLAY_KEY, overlap],
        |r| r.get(0),
    )?)
}

pub(super) fn remember_replay(conn: &Connection, overlap: Option<String>) -> Result<()> {
    if let Some(overlap) = overlap {
        conn.execute(
            "INSERT INTO info(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
            params![REPLAY_KEY, overlap],
        )?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    boot: String,
    uuid: String,
    roots: Vec<(PathBuf, u64, u64)>,
    credentials: (libc::uid_t, libc::gid_t, Vec<libc::gid_t>),
    pdf_helper: Option<(u64, u64, u64, i64, i64)>,
}

pub(super) struct Journal {
    identity: Identity,
    relative_paths: Vec<PathBuf>,
    pub(super) device: libc::dev_t,
}

/// Converts absolute logical watch roots into sorted, deduplicated,
/// ancestor-pruned paths relative to `/` (e.g. `["/Applications", "/Users/alice"]`
/// -> `["Applications", "Users/alice"]`, without collapsing to `[""]`).
pub(super) fn relative_watch_paths(roots: &[PathBuf]) -> Option<Vec<PathBuf>> {
    if roots.is_empty() {
        return None;
    }
    let mut candidates = Vec::with_capacity(roots.len());
    for root in roots {
        let stripped = root.strip_prefix("/").ok()?;
        let mut clean = PathBuf::new();
        for comp in stripped.components() {
            match comp {
                std::path::Component::Normal(part) => clean.push(part),
                std::path::Component::CurDir => {}
                _ => return None,
            }
        }
        candidates.push(clean);
    }
    candidates.sort();
    candidates.dedup();
    let mut pruned: Vec<PathBuf> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if !pruned
            .iter()
            .any(|ancestor| candidate.starts_with(ancestor))
        {
            pruned.push(candidate);
        }
    }
    Some(pruned)
}

impl Journal {
    // The startup Data volume backs the logical writable paths. The sealed
    // read-only system volume cannot change in this boot. Other mount layouts
    // still use the existing host watcher and reconciliation.
    pub(super) fn open(coverage: &Coverage, roots: &[PathBuf]) -> Option<Self> {
        let data = fs::symlink_metadata(DATA).ok()?.dev();
        let relative_paths = relative_watch_paths(roots)?;
        if data == 0 || other_mount(coverage, roots)? {
            return None;
        }
        let device = data as libc::dev_t;
        let uuid = fsevents::uuid(device)?;
        let boot = boot_session()?;
        let mut identities = Vec::with_capacity(roots.len());
        for root in roots {
            let relative_root = root.strip_prefix("/").ok()?;
            let meta = fs::symlink_metadata(root).ok()?;
            if !meta.is_dir() || platform::availability(root, &meta) == "placeholder" {
                return None;
            }
            if root != Path::new("/") {
                let physical = fs::symlink_metadata(Path::new(DATA).join(relative_root)).ok()?;
                if (meta.dev(), meta.ino()) != (data, physical.ino()) || physical.dev() != data {
                    return None;
                }
            }
            identities.push((root.clone(), meta.dev(), meta.ino()));
        }
        let mut groups = [0; 128];
        let count = unsafe { libc::getgroups(groups.len() as i32, groups.as_mut_ptr()) };
        if count < 0 {
            return None;
        }
        let mut groups = groups[..count as usize].to_vec();
        groups.sort_unstable();
        let pdf_helper = match &coverage.scope.pdf_helper {
            Some(path) => {
                let file = fs::metadata(path).ok()?;
                Some((
                    file.dev(),
                    file.ino(),
                    file.len(),
                    file.ctime(),
                    file.ctime_nsec(),
                ))
            }
            None => None,
        };
        Some(Self {
            identity: Identity {
                boot,
                uuid,
                roots: identities,
                credentials: (
                    unsafe { libc::geteuid() },
                    unsafe { libc::getegid() },
                    groups,
                ),
                pdf_helper,
            },
            relative_paths,
            device,
        })
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.relative_paths
    }

    pub(super) fn unchanged(&self, coverage: &Coverage, roots: &[PathBuf]) -> bool {
        Self::open(coverage, roots).is_some_and(|current| current.identity == self.identity)
    }

    pub(super) fn current_id(&self) -> Option<u64> {
        fsevents::current_id()
    }

    pub(super) fn load(&self, conn: &Connection, scope: &Scope) -> Result<Option<u64>> {
        let raw: Option<String> = conn
            .query_row("SELECT value FROM info WHERE key=?1", [KEY], |row| {
                row.get(0)
            })
            .optional()?;
        let Some((identity, saved_scope, id)) = raw
            .as_deref()
            .and_then(|raw| serde_json::from_str::<(Identity, Scope, u64)>(raw).ok())
        else {
            return Ok(None);
        };
        Ok((identity == self.identity
            && &saved_scope == scope
            && id != 0
            && self.current_id().is_some_and(|latest| id <= latest))
        .then_some(id))
    }

    pub(super) fn save(&self, conn: &Connection, scope: &Scope, id: u64) -> Result<()> {
        // This statement runs only after the indexed mutations are committed.
        // A crash between those commits repeats work from the older cursor.
        conn.execute(
            "INSERT INTO info(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
            params![KEY, serde_json::to_string(&(&self.identity, scope, id))?],
        )?;
        Ok(())
    }
}

pub(super) fn invalidate(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM info WHERE key IN (?1,?2)",
        params![KEY, REPLAY_KEY],
    )?;
    Ok(())
}

pub(super) fn install_invalidation(conn: &Connection) -> Result<()> {
    // A manual scan, scope change, or an older watcher can update the catalog
    // independently. Invalidate the cursor in the same transaction as that write.
    conn.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS watch_checkpoint_insert AFTER INSERT ON info
         WHEN NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_checkpoint_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_checkpoint_update AFTER UPDATE ON info
         WHEN OLD.key IN('scan','scope') OR NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_checkpoint_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_checkpoint_delete AFTER DELETE ON info
         WHEN OLD.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_checkpoint_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_replay_clear AFTER DELETE ON info
         WHEN OLD.key='watch_checkpoint_v1' BEGIN
           DELETE FROM info WHERE key='watch_replay_overlap_v1';
         END;",
    )?;
    Ok(())
}

fn boot_session() -> Option<String> {
    let mut buffer = [0; 64];
    let mut len = buffer.len();
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 || len == 0 || len > buffer.len() {
        return None;
    }
    CStr::from_bytes_until_nul(&buffer[..len])
        .ok()?
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn other_mount(coverage: &Coverage, roots: &[PathBuf]) -> Option<bool> {
    // Use our own buffer because getmntinfo's shared buffer could be
    // invalidated by another thread calling into the system frameworks.
    let count = unsafe { libc::getfsstat(ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let capacity = usize::try_from(count).ok()?.checked_add(8)?;
    let bytes = capacity
        .checked_mul(size_of::<libc::statfs>())?
        .try_into()
        .ok()?;
    let mut mounts = vec![MaybeUninit::<libc::statfs>::uninit(); capacity];
    let count = unsafe { libc::getfsstat(mounts.as_mut_ptr().cast(), bytes, libc::MNT_NOWAIT) };
    let count = usize::try_from(count).ok()?;
    if count == 0 || count >= capacity {
        return None;
    }
    let mut readonly_root = false;
    for mount in &mounts[..count] {
        let mount = unsafe { mount.assume_init_ref() };
        let path = unsafe { CStr::from_ptr(mount.f_mntonname.as_ptr()) }.to_bytes();
        let path = Path::new(std::ffi::OsStr::from_bytes(path));
        if path == Path::new("/") {
            let kind = unsafe { CStr::from_ptr(mount.f_fstypename.as_ptr()) };
            readonly_root = kind == c"apfs" && mount.f_flags & libc::MNT_RDONLY as u32 != 0;
        } else if path != Path::new(DATA) {
            let logical = path
                .strip_prefix(DATA)
                .ok()
                .map(|suffix| Path::new("/").join(suffix));
            let path = logical.as_deref().unwrap_or(path);
            if roots.iter().any(|root| path.starts_with(root)) && coverage.allows(path) {
                let through_link = logical.is_some()
                    && path.ancestors().any(|part| {
                        fs::symlink_metadata(part).is_ok_and(|m| m.file_type().is_symlink())
                    });
                if !through_link {
                    return Some(true);
                }
            }
        }
    }
    Some(!readonly_root && roots.iter().any(|root| root == Path::new("/")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccessCheck {
    Accessible,
    PermissionDenied,
    Transient,
    Changed,
}

fn is_permission_denied(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::EACCES | libc::EPERM))
}

fn classify_io_error(error: &io::Error) -> AccessCheck {
    if is_permission_denied(error) {
        AccessCheck::PermissionDenied
    } else if matches!(
        error.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)
    ) {
        AccessCheck::Changed
    } else {
        // Treat EAGAIN, EBUSY, EINTR, EIO, ETIMEDOUT, ESTALE, and File Provider
        // hiccups as transient so they never wipe indexed subtrees to unverified.
        AccessCheck::Transient
    }
}

pub(crate) fn can_enumerate(path: &Path) -> bool {
    open_directory(path).is_ok()
}

fn check_directory(path: &Path, allow_one_level_symlink: bool) -> AccessCheck {
    match open_directory(path) {
        Ok(()) => AccessCheck::Accessible,
        Err(error) if allow_one_level_symlink && error.raw_os_error() == Some(libc::ELOOP) => {
            if crate::index::resolve_one_level_symlink(path)
                .is_some_and(|resolved| resolved.metadata.is_dir())
            {
                AccessCheck::Accessible
            } else {
                AccessCheck::Changed
            }
        }
        Err(error) => classify_io_error(&error),
    }
}

fn open_directory(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)?;
    if platform::availability(path, &file.metadata()?) == "placeholder" {
        return Err(io::Error::from_raw_os_error(libc::ENOENT));
    }
    let fd = file.into_raw_fd();
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        let error = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(error);
    }
    unsafe {
        *libc::__error() = 0;
        let entry = libc::readdir(dir);
        let error = *libc::__error();
        libc::closedir(dir);
        if entry.is_null() && error != 0 {
            Err(io::Error::from_raw_os_error(error))
        } else {
            Ok(())
        }
    }
}

pub(crate) fn can_read_document(path: &Path, stamp: Option<&str>) -> bool {
    check_resident_document(path, stamp) == AccessCheck::Accessible
}

fn check_resident_document(path: &Path, stamp: Option<&str>) -> AccessCheck {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return classify_io_error(&error),
    };
    if !metadata.is_file()
        || !resident_content_availability(platform::availability(path, &metadata), true)
        || !stamp.is_none_or(|expected| {
            crate::index::stamp_matches(expected, &crate::index::stamp(&metadata))
        })
    {
        return AccessCheck::Changed;
    }
    match crate::index::check_document_access(path, &metadata) {
        Ok(true) => AccessCheck::Accessible,
        Ok(false) => AccessCheck::Changed,
        Err(error) => classify_io_error(&error),
    }
}

pub(super) fn verify_access(conn: &mut Connection, roots: Option<&[PathBuf]>) -> Result<bool> {
    verify_access_with(conn, roots, |path, directory, is_root| {
        if directory {
            check_directory(path, !is_root)
        } else {
            check_resident_document(path, None)
        }
    })
}

fn verify_access_with(
    conn: &mut Connection,
    roots: Option<&[PathBuf]>,
    mut check: impl FnMut(&Path, bool, bool) -> AccessCheck,
) -> Result<bool> {
    // Directory enumeration controls name visibility in the normal walker.
    // Also verify access to each cached document without reading its bytes.
    // The watcher's no-materialization I/O policy covers both operations.
    // The watcher has already restricted the catalog to this saved scope.
    let mut blocked = Vec::new();
    let mut opened_previously_blocked = false;
    let mut needs_reconcile = false;
    for path in roots.into_iter().flatten() {
        match check(path, true, true) {
            AccessCheck::Accessible | AccessCheck::Transient => {}
            AccessCheck::PermissionDenied => {
                blocked.push(path.to_string_lossy().into_owned());
            }
            AccessCheck::Changed => {
                needs_reconcile = true;
            }
        }
    }
    {
        let mut statement = conn.prepare(
            "SELECT path, 1, availability='unverified' FROM item
               WHERE ?1 AND kind='directory' AND availability<>'placeholder'
             UNION ALL
             SELECT item.path, 0, item.availability='unverified' FROM document JOIN item USING(id)
               WHERE ?1 OR item.availability<>'unverified'",
        )?;
        let mut rows = statement.query([roots.is_some()])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let path = Path::new(&name);
            let directory: bool = row.get(1)?;
            let previously_blocked: bool = row.get(2)?;
            match check(path, directory, false) {
                AccessCheck::Accessible => {
                    opened_previously_blocked |= previously_blocked;
                }
                AccessCheck::PermissionDenied => {
                    if !previously_blocked {
                        blocked.push(name);
                    }
                }
                AccessCheck::Transient => {
                    // Transient I/O / File Provider errors must not mark subtrees unverified.
                }
                AccessCheck::Changed => {
                    if !previously_blocked {
                        needs_reconcile = true;
                    }
                }
            }
        }
    }
    if blocked.is_empty() {
        return Ok(!opened_previously_blocked && !needs_reconcile);
    }
    blocked.sort_unstable();
    let mut covered: Option<&str> = None;
    let tx = conn.transaction()?;
    for path in &blocked {
        if covered.is_some_and(|parent| Path::new(path).starts_with(parent)) {
            continue;
        }
        // Use the same slash-delimited subtree bounds as the indexer. Keep
        // hidden bodies and their stamps so a later scan can reuse unchanged
        // text, but only after it verifies live read access.
        let path_without_slash = path.trim_end_matches('/');
        let start = format!("{path_without_slash}/");
        let end = format!("{path_without_slash}0");
        tx.execute(
            "UPDATE item SET availability='unverified'
             WHERE availability <> 'unverified' AND (path=?1 OR (path>=?2 AND path<?3))",
            params![path, start, end],
        )?;
        covered = Some(path);
    }
    invalidate(&tx)?;
    tx.commit()?;
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_io_errors_do_not_mark_subtrees_unverified() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE item(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, availability TEXT NOT NULL);
             CREATE TABLE document(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE info(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO item VALUES
               (1, '/root', 'directory', 'local'),
               (2, '/root/cloud', 'directory', 'provider_metadata_only'),
               (3, '/root/cloud/doc.md', 'file', 'provider_metadata_only');
             INSERT INTO document VALUES (3, 'hello');
             INSERT INTO info VALUES ('watch_checkpoint_v1', 'saved');",
        )
        .unwrap();
        let roots = [PathBuf::from("/root")];

        for errno in [libc::EAGAIN, libc::EBUSY, libc::EINTR, libc::EIO] {
            let err = io::Error::from_raw_os_error(errno);
            assert_eq!(classify_io_error(&err), AccessCheck::Transient);
            let ok = verify_access_with(&mut conn, Some(&roots), |path, _, _| {
                if path.starts_with("/root/cloud") {
                    classify_io_error(&err)
                } else {
                    AccessCheck::Accessible
                }
            })
            .unwrap();
            assert!(ok, "transient errno {errno} should keep cached resume");
            let unverified: i64 = conn
                .query_row(
                    "SELECT count(*) FROM item WHERE availability='unverified'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(unverified, 0, "transient errno {errno} marked unverified");
        }

        for errno in [libc::EACCES, libc::EPERM] {
            let err = io::Error::from_raw_os_error(errno);
            assert_eq!(classify_io_error(&err), AccessCheck::PermissionDenied);
        }
        let ok = verify_access_with(&mut conn, Some(&roots), |path, _, _| {
            if path == Path::new("/root/cloud") {
                classify_io_error(&io::Error::from_raw_os_error(libc::EACCES))
            } else {
                AccessCheck::Accessible
            }
        })
        .unwrap();
        assert!(!ok);
        let unverified: i64 = conn
            .query_row(
                "SELECT count(*) FROM item WHERE availability='unverified'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unverified, 2);
    }

    #[test]
    fn multi_root_relative_watch_paths_do_not_collapse_and_prune_ancestors() {
        let multi = relative_watch_paths(&[
            PathBuf::from("/Applications"),
            PathBuf::from("/Users/alice"),
        ])
        .unwrap();
        assert_eq!(
            multi,
            vec![PathBuf::from("Applications"), PathBuf::from("Users/alice")],
            "disjoint roots must not collapse to whole-volume empty relative path"
        );

        let overlapping = relative_watch_paths(&[
            PathBuf::from("/Users/alice/Documents"),
            PathBuf::from("/Users/alice"),
            PathBuf::from("/Users/alice/Documents/Sub"),
            PathBuf::from("/Users/alice"),
        ])
        .unwrap();
        assert_eq!(overlapping, vec![PathBuf::from("Users/alice")]);

        // Component-boundary safety: `/Users/alice` is not an ancestor of `/Users/alice-work`.
        let sibling_prefix = relative_watch_paths(&[
            PathBuf::from("/Users/alice-work"),
            PathBuf::from("/Users/alice"),
        ])
        .unwrap();
        assert_eq!(
            sibling_prefix,
            vec![
                PathBuf::from("Users/alice"),
                PathBuf::from("Users/alice-work"),
            ]
        );

        // Explicit `/` root legitimately subsumes subpaths to `[""]`.
        let volume_root =
            relative_watch_paths(&[PathBuf::from("/Users/alice"), PathBuf::from("/")]).unwrap();
        assert_eq!(volume_root, vec![PathBuf::new()]);

        assert!(relative_watch_paths(&[]).is_none());
        assert!(relative_watch_paths(&[PathBuf::from("relative/path")]).is_none());
    }

    #[test]
    fn journal_open_retains_multi_root_paths_and_loads_legacy_checkpoint() {
        let base = std::env::temp_dir().join(format!(
            "lumen-journal-multi-root-{}-{}",
            std::process::id(),
            fsevents::current_id().unwrap_or(0)
        ));
        let root_a = base.join("apps");
        let root_b = base.join("home");
        fs::create_dir_all(&root_a).unwrap();
        fs::create_dir_all(&root_b).unwrap();
        let root_a = fs::canonicalize(&root_a).unwrap();
        let root_b = fs::canonicalize(&root_b).unwrap();
        let db = fs::canonicalize(&base).unwrap().join("index.sqlite");
        let scope = Scope {
            roots: vec![root_a.clone(), root_b.clone()],
            ..Scope::default()
        };
        let coverage = Coverage::new(db, &scope).unwrap();
        let roots = vec![root_a.clone(), root_b.clone()];

        if let Some(journal) = Journal::open(&coverage, &roots) {
            assert_eq!(journal.paths().len(), 2);
            assert!(
                journal.paths().iter().all(|p| !p.as_os_str().is_empty()),
                "multi-root journal paths must not collapse to empty string: {:?}",
                journal.paths()
            );
            assert_eq!(
                journal.paths(),
                &[
                    root_a.strip_prefix("/").unwrap().to_path_buf(),
                    root_b.strip_prefix("/").unwrap().to_path_buf(),
                ]
            );

            // Verify backwards-compatible `(Identity, Scope, u64)` checkpoint deserialization.
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE info(key TEXT PRIMARY KEY, value TEXT NOT NULL);")
                .unwrap();
            let cur = journal.current_id().unwrap();
            let legacy_json =
                serde_json::to_string(&(&journal.identity, &coverage.scope, cur)).unwrap();
            conn.execute(
                "INSERT INTO info(key, value) VALUES (?1, ?2)",
                params![KEY, legacy_json],
            )
            .unwrap();
            assert_eq!(journal.load(&conn, &coverage.scope).unwrap(), Some(cur));
        }
        let _ = fs::remove_dir_all(&base);
    }
}
