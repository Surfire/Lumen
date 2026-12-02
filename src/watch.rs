use super::{ScanProgressReporter, Scope};
use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "macos")]
mod fsevents;
#[cfg(target_os = "macos")]
mod resume;
#[cfg(any(windows, test))]
mod windows;

#[cfg(any(target_os = "macos", windows))]
pub(crate) use engine::checkpoint_before_scan;
#[cfg(target_os = "macos")]
pub(crate) use resume::{can_enumerate, can_read_document};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WatchEvent {
    /// The saved scope is committed. Clients must verify live access per hit.
    Cached,
    /// Startup replay or reconciliation is committed and search clients can connect.
    Ready,
    /// A committed change is available to existing search clients.
    Updated,
}

pub fn watch(
    database: &Path,
    scope: &Scope,
    emit: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    watch_with_progress(database, scope, None, emit)
}

pub fn watch_with_progress(
    database: &Path,
    scope: &Scope,
    progress: Option<&ScanProgressReporter>,
    emit: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    watch_with_launch_progress(database, scope, progress, false, emit)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn watch_with_launch_progress(
    _: &Path,
    _: &Scope,
    _: Option<&ScanProgressReporter>,
    _: bool,
    _: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    anyhow::bail!(
        "live indexing currently requires macOS FSEvents or Windows ReadDirectoryChangesW"
    );
}

#[cfg(any(target_os = "macos", windows))]
mod engine {
    #[cfg(windows)]
    use super::windows as backend;
    use super::{Path, Result, ScanProgressReporter, Scope, WatchEvent};
    #[cfg(target_os = "macos")]
    use super::{fsevents, resume as backend};
    use crate::index::{Coverage, apply_changes, reconcile, restrict_scope, startup_scope};
    use crate::{ScanPhase, ScanStats, absolute, open_write, platform};
    use anyhow::Context;
    use rusqlite::Connection;
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
        fs,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        },
        time::{Duration, Instant},
    };

    pub(super) struct MaintenancePolicy {
        pub(super) periodic: Duration,
        pub(super) recovery_cooldown: Duration,
        pub(super) persistent: bool,
        pub(super) guarded_cache: bool,
    }

    pub(super) const MIN_UPDATE_INTERVAL: Duration = Duration::from_millis(300);
    pub(super) const QUEUE_CAPACITY: usize = 8192;
    const BATCH_SIZE: usize = 512;
    pub(super) const REPLAY_LIMIT: Duration = Duration::from_secs(4);
    const MAX_PERSISTED_RECONCILIATION_AGE: Duration = Duration::from_secs(24 * 60 * 60);
    const BURST_WINDOW: Duration = Duration::from_secs(1);
    pub(super) const BURST_THRESHOLD: usize = 64;
    pub(super) const BURST_QUIET: Duration = Duration::from_secs(3);
    pub(super) const BURST_MAX_HOLD: Duration = Duration::from_secs(10);
    pub(super) const MAX_BURST_PARENTS: usize = 256;

    struct BurstWindow {
        started: Instant,
        last_event: Instant,
        pending: BTreeMap<PathBuf, bool>,
    }

    impl BurstWindow {
        fn deadline(&self) -> Instant {
            (self.last_event + BURST_QUIET).min(self.started + BURST_MAX_HOLD)
        }
    }

    pub(super) struct ParentBurstState {
        recent: VecDeque<Instant>,
        last_seen_seq: u64,
        burst: Option<BurstWindow>,
    }

    /// Coalesces FSEvents write storms per parent directory while leaving
    /// non-bursting directories and `rearm` events completely unbuffered.
    pub(super) struct BurstCoalescer {
        pub(super) parents: HashMap<PathBuf, ParentBurstState>,
        seq: u64,
    }

    impl BurstCoalescer {
        pub(super) fn new() -> Self {
            Self {
                parents: HashMap::new(),
                seq: 0,
            }
        }

        fn clear(&mut self) {
            self.parents.clear();
        }

        pub(super) fn has_pending(&self) -> bool {
            self.parents
                .values()
                .any(|state| state.burst.as_ref().is_some_and(|b| !b.pending.is_empty()))
        }

        pub(super) fn next_deadline(&self) -> Option<Instant> {
            self.parents
                .values()
                .filter_map(|state| state.burst.as_ref().map(BurstWindow::deadline))
                .min()
        }

        pub(super) fn flush_due(&mut self, now: Instant, targets: &mut BTreeMap<PathBuf, bool>) {
            for state in self.parents.values_mut() {
                if state
                    .burst
                    .as_ref()
                    .is_some_and(|burst| now >= burst.deadline())
                    && let Some(burst) = state.burst.take()
                {
                    for (path, subtree) in burst.pending {
                        merge_target(targets, path, subtree);
                    }
                }
            }
        }

        pub(super) fn ingest_batch(
            &mut self,
            batch: &mut Vec<Change>,
            now: Instant,
            targets: &mut BTreeMap<PathBuf, bool>,
        ) {
            for change in batch.iter() {
                let parent = parent_key(&change.path);
                self.observe_parent(parent, now, targets);
            }
            for change in batch.drain(..) {
                let parent = parent_key(&change.path);
                if let Some(burst) = self
                    .parents
                    .get_mut(parent)
                    .and_then(|state| state.burst.as_mut())
                {
                    merge_target(&mut burst.pending, change.path, change.subtree);
                } else {
                    add_target(targets, change);
                }
            }
        }

        fn observe_parent(
            &mut self,
            parent: &Path,
            now: Instant,
            flushed: &mut BTreeMap<PathBuf, bool>,
        ) {
            self.seq = self.seq.wrapping_add(1);
            let seq = self.seq;
            if !self.parents.contains_key(parent) {
                if self.parents.len() >= MAX_BURST_PARENTS
                    && let Some(evict_key) = self
                        .parents
                        .iter()
                        .min_by_key(|(_, state)| (state.burst.is_some(), state.last_seen_seq))
                        .map(|(path, _)| path.clone())
                    && let Some(evicted) = self.parents.remove(&evict_key)
                    && let Some(burst) = evicted.burst
                {
                    for (path, subtree) in burst.pending {
                        merge_target(flushed, path, subtree);
                    }
                }
                self.parents.insert(
                    parent.to_path_buf(),
                    ParentBurstState {
                        recent: VecDeque::new(),
                        last_seen_seq: seq,
                        burst: None,
                    },
                );
            }
            let state = self
                .parents
                .get_mut(parent)
                .expect("parent state inserted above");
            state.last_seen_seq = seq;
            while state
                .recent
                .front()
                .is_some_and(|&ts| now.saturating_duration_since(ts) >= BURST_WINDOW)
            {
                state.recent.pop_front();
            }
            state.recent.push_back(now);
            if state.recent.len() > BURST_THRESHOLD + 1 {
                state.recent.pop_front();
            }
            if let Some(burst) = &mut state.burst {
                burst.last_event = now;
            } else if state.recent.len() > BURST_THRESHOLD {
                state.burst = Some(BurstWindow {
                    started: now,
                    last_event: now,
                    pending: BTreeMap::new(),
                });
            }
        }
    }

    fn parent_key(path: &Path) -> &Path {
        path.parent().unwrap_or(path)
    }

    fn merge_target(targets: &mut BTreeMap<PathBuf, bool>, path: PathBuf, subtree: bool) {
        targets
            .entry(path)
            .and_modify(|existing| *existing |= subtree)
            .or_insert(subtree);
    }

    pub(crate) fn checkpoint_before_scan<'a>(
        conn: &Connection,
        coverage: &'a Coverage,
    ) -> Result<impl FnOnce(&Connection) -> Result<()> + use<'a>> {
        backend::install_invalidation(conn)?;
        let roots = configured_watches(coverage);
        let fence = backend::Journal::open(coverage, &roots)
            .and_then(|journal| Some((journal.current_id()?, journal)));
        Ok(move |conn: &Connection| {
            if let Some((cursor, journal)) = fence
                && journal.unchanged(coverage, &roots)
            {
                journal.save(conn, &coverage.scope, cursor)?;
            }
            Ok(())
        })
    }

    pub fn watch_with_launch_progress(
        database: &Path,
        scope: &Scope,
        progress: Option<&ScanProgressReporter>,
        guarded_cache: bool,
        mut emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        crate::external::check_primary_scope(scope)?;
        #[cfg(target_os = "macos")]
        let _io = platform::NoMaterialization::enter()?;
        let file = absolute(database)?;
        if scope.unspecified() && !file.try_exists()? {
            anyhow::bail!(
                "no saved scope; pass --root or --allow to start an index (use --root / for the startup volume)"
            );
        }
        let (mut conn, _lease) = open_write(&file, true)
            .with_context(|| format!("open watch index {}", file.display()))?;
        let uses_saved_scope = scope.unspecified();
        let mut scope = startup_scope(&conn, scope)?;
        if uses_saved_scope {
            crate::external::retain_local_watch_scope(&mut scope)?;
        }
        crate::external::check_primary_scope(&scope)?;
        let coverage = Arc::new(Coverage::new(file, &scope)?);
        crate::external::check_primary_scope(&coverage.scope)?;
        let unchanged = guarded_cache
            && uses_saved_scope
            && crate::saved_index_scope(&conn)?.as_ref() == Some(&coverage.scope)
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM info WHERE key='scan')",
                [],
                |r| r.get::<_, bool>(0),
            )?;
        restrict_scope(&mut conn, &coverage)
            .context("apply watch scope before filesystem traversal")?;
        if unchanged {
            emit(WatchEvent::Cached).context("emit cached catalog event")?;
        }
        // Periodic checks cover silently lost notifications, non-journaling
        // volumes, and directories we could not read during a previous pass.
        let policy = MaintenancePolicy {
            periodic: Duration::from_secs(6 * 60 * 60),
            recovery_cooldown: Duration::from_secs(30),
            persistent: true,
            guarded_cache,
        };
        backend::install_invalidation(&conn)?;
        maintain(&mut conn, coverage, policy, progress, start_stream, emit)
    }

    struct Subscription<S> {
        sink: Arc<Sink>,
        receiver: Receiver<Event>,
        _stream: S,
        journal: Option<backend::Journal>,
        cursor: u64,
    }

    struct History {
        targets: BTreeMap<PathBuf, bool>,
        cursor: u64,
        overlap: Option<String>,
    }

    impl<S> Subscription<S> {
        fn start(
            conn: &mut Connection,
            coverage: &Arc<Coverage>,
            persistent: bool,
            allow_resume: bool,
            start: &impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        ) -> Result<(Self, bool)> {
            let roots = configured_watches(coverage);
            let journal = persistent
                .then(|| backend::Journal::open(coverage, &roots))
                .flatten();
            if let Some(journal) = journal {
                let previous = if allow_resume {
                    journal.load(conn, &coverage.scope)?
                } else {
                    None
                };
                if let Some(cursor) = previous.or_else(|| journal.current_id()) {
                    let (sink, receiver) = Sink::new(coverage, roots.clone(), true);
                    #[cfg(target_os = "macos")]
                    let start_replay = Some((&journal, cursor));
                    #[cfg(windows)]
                    let start_replay = previous.map(|saved| (&journal, saved));
                    match start(&sink, start_replay) {
                        Ok(stream) => {
                            return Ok((
                                Self {
                                    sink,
                                    receiver,
                                    _stream: stream,
                                    journal: Some(journal),
                                    cursor,
                                },
                                previous.is_some(),
                            ));
                        }
                        Err(error) => {
                            eprintln!("lumen watch: could not open volume journal: {error:#}")
                        }
                    }
                }
            }

            let (sink, receiver) = Sink::new(coverage, roots, false);
            let stream = match start(&sink, None) {
                Ok(stream) => stream,
                Err(error) => {
                    if persistent {
                        backend::invalidate(conn)?;
                        backend::verify_access(conn, Some(&sink.roots))?;
                    }
                    return Err(error);
                }
            };
            Ok((
                Self {
                    sink,
                    receiver,
                    _stream: stream,
                    journal: None,
                    cursor: 0,
                },
                false,
            ))
        }

        fn replay(&self) -> Option<History> {
            let deadline = Instant::now() + REPLAY_LIMIT;
            let mut targets = BTreeMap::new();
            let mut events = BTreeSet::new();
            let mut cursor = self.cursor;
            // Build a bounded set before applying it. Incomplete history,
            // topology changes and queue overflow all require reconciliation.
            for _ in 0..QUEUE_CAPACITY {
                if self.sink.lost.load(Ordering::Acquire) {
                    return None;
                }
                let timeout = deadline.checked_duration_since(Instant::now())?;
                match self.receiver.recv_timeout(timeout).ok()? {
                    Event::Change(change) if !change.rearm && !change.uncertain => {
                        events.insert((change.id, change.path.clone(), change.subtree));
                        add_target(&mut targets, change)
                    }
                    Event::Checkpoint { id, history_done } => {
                        cursor = cursor.max(id);
                        if history_done && !self.sink.lost.load(Ordering::Acquire) {
                            return Some(History {
                                targets,
                                cursor,
                                overlap: backend::replay_overlap(cursor, &events),
                            });
                        }
                    }
                    _ => return None,
                }
            }
            None
        }

        fn save(&mut self, conn: &Connection, cursor: u64) -> Result<()> {
            if let Some(journal) = &self.journal {
                journal.save(conn, &self.sink.coverage.scope, cursor)?;
                self.cursor = cursor;
            }
            Ok(())
        }
    }

    pub(super) fn maintain<S>(
        conn: &mut Connection,
        mut coverage: Arc<Coverage>,
        policy: MaintenancePolicy,
        progress: Option<&ScanProgressReporter>,
        start: impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        mut emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        let MaintenancePolicy {
            periodic,
            recovery_cooldown,
            persistent,
            guarded_cache,
        } = policy;
        let (mut sub, attempt_resume) =
            Subscription::start(conn, &coverage, persistent, true, &start)?;
        let mut resumed = false;
        if attempt_resume
            && let Some(History {
                targets,
                cursor,
                overlap,
            }) = sub.replay()
        {
            let mut had_access_errors = false;
            let target_count = targets.len();
            let mut visited = 0;
            let repeated = cursor == sub.cursor
                && overlap
                    .as_deref()
                    .map(|overlap| backend::already_replayed(conn, overlap))
                    .transpose()?
                    .unwrap_or(false);
            if !targets.is_empty() && !repeated {
                let (stats, _) = apply_changes(conn, &coverage, targets)
                    .context("commit historical filesystem changes")?;
                report_unreadable(&stats);
                had_access_errors = stats.entries_unreadable != 0;
                visited = stats.entries_visited;
            }
            if backend::verify_access(conn, Some(&sub.sink.roots))?
                && !had_access_errors
                && sub
                    .journal
                    .as_ref()
                    .is_some_and(|journal| journal.unchanged(&coverage, &sub.sink.roots))
                && !sub.sink.lost.load(Ordering::Acquire)
            {
                sub.save(conn, cursor)?;
                backend::remember_replay(conn, overlap)?;
                if guarded_cache && progress.is_some() {
                    eprintln!(
                        "lumen watch: recovered {target_count} history targets, visited {visited} entries"
                    );
                }
                if let Some(progress) = progress {
                    // No scanner ran to close the preparing phase. Otherwise
                    // its heartbeat can make a healthy watcher appear busy.
                    progress.phase(ScanPhase::Done, visited, None);
                }
                resumed = true;
            }
        }
        if !resumed {
            if guarded_cache {
                let reason = if attempt_resume {
                    "history incomplete or uncertain"
                } else {
                    "no matching journal checkpoint"
                };
                eprintln!("lumen watch: {reason}; reconciling the configured scope");
            }
            if persistent {
                backend::invalidate(conn)?;
                if attempt_resume {
                    coverage = Arc::new(coverage.refreshed()?);
                    restrict_scope(conn, &coverage).context("apply refreshed watch scope")?;
                    (sub, _) = Subscription::start(conn, &coverage, persistent, false, &start)?;
                }
            }
            if persistent && coverage.scope.documents {
                backend::verify_access(conn, None)?;
            }
            reconcile_startup(conn, &coverage, &mut sub, progress)?;
        } else {
            // Existing catalogs can migrate without forcing a full walk.
            crate::name_fast::install_han_ending(conn);
        }
        emit(WatchEvent::Ready).context("emit watch ready event")?;

        let mut last_reconciled = Instant::now();
        let mut last_emitted = Instant::now();
        // Restarts cannot defer the repair of a silently missed event forever.
        // The age bound is separate from the normal in-session periodic check.
        let mut pending_recovery = persistent
            && resumed
            && crate::index::reconciliation_overdue(conn, MAX_PERSISTED_RECONCILIATION_AGE)?;
        let mut pending_update = false;
        let mut coalescer = BurstCoalescer::new();
        let mut batch = Vec::new();
        let mut pending_cursor = sub.cursor;
        loop {
            let interval = if pending_recovery {
                recovery_cooldown
            } else {
                periodic
            };
            let now = Instant::now();
            let mut wait = interval.saturating_sub(now.saturating_duration_since(last_reconciled));
            if pending_update {
                wait = wait.min(
                    MIN_UPDATE_INTERVAL.saturating_sub(now.saturating_duration_since(last_emitted)),
                );
            }
            if let Some(deadline) = coalescer.next_deadline() {
                wait = wait.min(deadline.saturating_duration_since(now));
            }
            let first = match sub.receiver.recv_timeout(wait) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("filesystem notification queue closed")
                }
            };
            let mut targets = BTreeMap::new();
            let mut rearm = false;
            batch.clear();
            for event in first
                .into_iter()
                .chain(sub.receiver.try_iter().take(BATCH_SIZE - 1))
            {
                match event {
                    Event::Change(change) => {
                        if change.rearm {
                            rearm = true;
                            add_target(&mut targets, change);
                        } else {
                            batch.push(change);
                        }
                    }
                    Event::Checkpoint { id, .. } => pending_cursor = pending_cursor.max(id),
                    Event::Lost => {}
                }
            }
            let now = Instant::now();
            coalescer.flush_due(now, &mut targets);
            if !batch.is_empty() {
                coalescer.ingest_batch(&mut batch, now, &mut targets);
            }
            if sub.sink.lost.swap(false, Ordering::AcqRel) {
                if persistent {
                    backend::invalidate(conn)?;
                }
                if !pending_recovery {
                    eprintln!(
                        "lumen watch: filesystem notifications lost; checking configured roots"
                    );
                }
                pending_recovery = true;
            }
            let full = rearm
                || last_reconciled.elapsed() >= periodic
                || pending_recovery && last_reconciled.elapsed() >= recovery_cooldown;
            if full {
                coalescer.clear();
                if persistent {
                    backend::invalidate(conn)?;
                }
                // Subscribe with a fresh queue before scanning. No cursor from
                // the stream that lost events can advance the new checkpoint.
                coverage = Arc::new(coverage.refreshed()?);
                restrict_scope(conn, &coverage).context("apply refreshed watch scope")?;
                (sub, _) = Subscription::start(conn, &coverage, persistent, false, &start)?;
                reconcile_startup(conn, &coverage, &mut sub, None)?;
                pending_cursor = sub.cursor;
                last_reconciled = Instant::now();
                pending_recovery = false;
                pending_update = true;
            } else {
                if !targets.is_empty() {
                    let (stats, changed) = apply_changes(conn, &coverage, targets)
                        .context("commit filesystem changes to watch index")?;
                    report_unreadable(&stats);
                    pending_recovery |= stats.entries_unreadable != 0;
                    pending_update |= changed;
                }
                if !coalescer.has_pending()
                    && pending_cursor > sub.cursor
                    && !pending_recovery
                    && !sub.sink.lost.load(Ordering::Acquire)
                {
                    sub.save(conn, pending_cursor)?;
                }
            }
            if pending_update && last_emitted.elapsed() >= MIN_UPDATE_INTERVAL {
                emit(WatchEvent::Updated).context("emit watch update event")?;
                last_emitted = Instant::now();
                pending_update = false;
            }
        }
    }

    fn add_target(targets: &mut BTreeMap<PathBuf, bool>, change: Change) {
        merge_target(targets, change.path, change.subtree);
    }

    fn reconcile_startup<S>(
        conn: &mut Connection,
        coverage: &Coverage,
        sub: &mut Subscription<S>,
        progress: Option<&ScanProgressReporter>,
    ) -> Result<()> {
        // A seed is captured before subscribing and scanning. Events that
        // arrive during the walk remain queued and are replayable after a crash.
        let stats = reconcile(conn, coverage, false, progress)
            .context("reconcile configured watch roots")?;
        report_unreadable(&stats);
        if !sub.sink.lost.load(Ordering::Acquire)
            && sub
                .journal
                .as_ref()
                .is_some_and(|journal| journal.unchanged(coverage, &sub.sink.roots))
        {
            sub.save(conn, sub.cursor)?;
        } else {
            sub.journal = None;
        }
        Ok(())
    }

    fn report_unreadable(stats: &ScanStats) {
        if stats.entries_unreadable != 0 {
            eprintln!(
                "lumen watch: {} filesystem entries could not be checked",
                stats.entries_unreadable
            );
        }
    }

    #[cfg(target_os = "macos")]
    type StreamHandle = Option<fsevents::Stream>;
    #[cfg(windows)]
    type StreamHandle = Option<super::windows::Stream>;

    #[cfg(target_os = "macos")]
    fn start_stream(
        sink: &Arc<Sink>,
        replay: Option<(&backend::Journal, u64)>,
    ) -> Result<StreamHandle> {
        if let Some((journal, cursor)) = replay {
            return fsevents::Stream::start(&journal.paths(), sink, Some((journal.device, cursor)))
                .map(Some);
        }
        let roots = sink
            .roots
            .iter()
            .map(|root| existing_directory(root))
            .collect();
        let paths = outermost(roots);
        if paths.is_empty() {
            return Ok(None);
        }
        fsevents::Stream::start(&paths, sink, None).map(Some)
    }

    #[cfg(windows)]
    fn start_stream(
        sink: &Arc<Sink>,
        replay: Option<(&backend::Journal, u64)>,
    ) -> Result<StreamHandle> {
        if let Some((journal, cursor)) = replay {
            let mut stream = super::windows::Stream::start(&journal.paths(), sink)?;
            let stop = stream.stop_flag();
            stream.attach_replay(journal.spawn_replay(cursor, sink, stop));
            return Ok(Some(stream));
        }
        let roots = sink
            .roots
            .iter()
            .map(|root| existing_directory(root))
            .collect();
        let paths = outermost(roots);
        if paths.is_empty() {
            return Ok(None);
        }
        super::windows::Stream::start(&paths, sink).map(Some)
    }

    pub(super) fn configured_watches(coverage: &Coverage) -> Vec<PathBuf> {
        let scope = &coverage.scope;
        let mut paths = BTreeSet::new();
        for root in &scope.roots {
            if scope.allow.is_empty() {
                if coverage.allows(root) {
                    paths.insert(root.clone());
                }
                continue;
            }
            for allow in &scope.allow {
                let path = if path_starts_with(allow, root) {
                    allow
                } else if path_starts_with(root, allow) {
                    root
                } else {
                    continue;
                };
                if coverage.allows(path) {
                    paths.insert(path.clone());
                }
            }
        }
        outermost(paths)
    }

    fn outermost(paths: BTreeSet<PathBuf>) -> Vec<PathBuf> {
        #[cfg(not(windows))]
        {
            paths
                .iter()
                .filter(|path| {
                    !path
                        .ancestors()
                        .skip(1)
                        .any(|parent| paths.contains(parent))
                })
                .cloned()
                .collect()
        }
        #[cfg(windows)]
        {
            let mut kept: Vec<PathBuf> = Vec::new();
            for path in paths {
                if !kept.iter().any(|parent| path_starts_with(&path, parent)) {
                    kept.push(path);
                }
            }
            kept
        }
    }

    #[cfg(windows)]
    fn fallback_volume_root(root: &Path) -> PathBuf {
        if let Some(top) = root.ancestors().last()
            && top.is_absolute()
            && top != Path::new("/")
        {
            return top.to_path_buf();
        }
        crate::default_volume_root()
    }

    fn existing_directory(root: &Path) -> PathBuf {
        let mut parents: Vec<_> = root.ancestors().collect();
        #[cfg(windows)]
        let mut usable = fallback_volume_root(root);
        #[cfg(not(windows))]
        let mut usable = PathBuf::from("/");
        while let Some(path) = parents.pop() {
            if !fs::symlink_metadata(path).is_ok_and(|meta| {
                meta.is_dir() && platform::availability(path, &meta) != "placeholder"
            }) {
                break;
            }
            usable = path.to_path_buf();
        }
        usable
    }

    #[cfg(not(windows))]
    fn path_starts_with(path: &Path, prefix: &Path) -> bool {
        path.starts_with(prefix)
    }

    #[cfg(windows)]
    pub(super) fn path_starts_with(path: &Path, prefix: &Path) -> bool {
        if path.starts_with(prefix) {
            return true;
        }
        let mut actual = path.components();
        prefix.components().all(|expected| {
            actual
                .next()
                .is_some_and(|part| component_eq_ci(part, expected))
        })
    }

    #[cfg(windows)]
    fn component_eq_ci(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
        use std::path::{Component, Prefix};
        if a == b {
            return true;
        }
        match (a, b) {
            (Component::Prefix(pa), Component::Prefix(pb)) => match (pa.kind(), pb.kind()) {
                (
                    Prefix::Disk(da) | Prefix::VerbatimDisk(da),
                    Prefix::Disk(db) | Prefix::VerbatimDisk(db),
                ) => da.eq_ignore_ascii_case(&db),
                (
                    Prefix::UNC(sa, sha) | Prefix::VerbatimUNC(sa, sha),
                    Prefix::UNC(sb, shb) | Prefix::VerbatimUNC(sb, shb),
                ) => os_eq_ci(sa, sb) && os_eq_ci(sha, shb),
                (Prefix::DeviceNS(da), Prefix::DeviceNS(db)) => os_eq_ci(da, db),
                (Prefix::Verbatim(va), Prefix::Verbatim(vb)) => os_eq_ci(va, vb),
                _ => false,
            },
            (Component::Normal(sa), Component::Normal(sb)) => os_eq_ci(sa, sb),
            _ => false,
        }
    }

    #[cfg(windows)]
    fn os_eq_ci(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
        a == b
            || a.to_str().zip(b.to_str()).is_some_and(|(sa, sb)| {
                sa.eq_ignore_ascii_case(sb)
                    || ((!sa.is_ascii() || !sb.is_ascii())
                        && sa.to_lowercase() == sb.to_lowercase())
            })
    }

    #[cfg(windows)]
    fn rebase_path(path: &Path, root: &Path) -> PathBuf {
        let mut rebased = root.to_path_buf();
        for comp in path.components().skip(root.components().count()) {
            rebased.push(comp.as_os_str());
        }
        rebased
    }

    pub(super) struct Change {
        pub(super) id: u64,
        pub(super) path: PathBuf,
        pub(super) subtree: bool,
        pub(super) rearm: bool,
        pub(super) uncertain: bool,
    }

    pub(super) enum Event {
        Change(Change),
        Checkpoint { id: u64, history_done: bool },
        Lost,
    }

    pub(super) struct Sink {
        sender: SyncSender<Event>,
        lost: AtomicBool,
        coverage: Arc<Coverage>,
        pub(super) roots: Vec<PathBuf>,
        checkpointing: bool,
    }

    impl Sink {
        fn new(
            coverage: &Arc<Coverage>,
            roots: Vec<PathBuf>,
            checkpointing: bool,
        ) -> (Arc<Self>, Receiver<Event>) {
            let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
            (
                Arc::new(Self {
                    sender,
                    lost: AtomicBool::new(false),
                    coverage: coverage.clone(),
                    roots,
                    checkpointing,
                }),
                receiver,
            )
        }

        pub(super) fn lost(&self) {
            self.lost.store(true, Ordering::Release);
            // A full queue already wakes the worker. A native loss notice may
            // arrive on an idle stream: queue a sentinel to wake it in that case.
            let _ = self.sender.try_send(Event::Lost);
        }

        #[cfg(windows)]
        pub(super) fn is_lost(&self) -> bool {
            self.lost.load(Ordering::Acquire)
        }

        pub(super) fn checkpoint(&self, id: u64, history_done: bool) {
            if self.checkpointing {
                self.send(Event::Checkpoint { id, history_done });
            }
        }

        pub(super) fn native_change(
            &self,
            path: &Path,
            id: u64,
            subtree: bool,
            rearm: bool,
            uncertain: bool,
        ) -> bool {
            // Device callbacks provide paths relative to the Data volume;
            // host callbacks can instead use its physical mount prefix.
            #[cfg(target_os = "macos")]
            let logical;
            #[cfg(target_os = "macos")]
            let path = if let Ok(rest) = path.strip_prefix("/System/Volumes/Data") {
                logical = Path::new("/").join(rest);
                &logical
            } else if self.checkpointing && !path.is_absolute() {
                logical = Path::new("/").join(path);
                &logical
            } else {
                path
            };
            if !path.is_absolute() {
                self.lost();
                return false;
            }
            let structural = subtree || rearm;
            let below_watch = self.roots.iter().any(|root| path_starts_with(path, root));
            let above_watch =
                structural && self.roots.iter().any(|root| path_starts_with(root, path));
            if !below_watch && !above_watch {
                return false;
            }
            let scan_roots = &self.coverage.scope.roots;
            let matched_scan_root = scan_roots.iter().find(|root| path_starts_with(path, root));
            #[cfg(windows)]
            let rebased;
            #[cfg(windows)]
            let effective_path = if let Some(root) = matched_scan_root {
                if path.starts_with(root) {
                    path
                } else {
                    rebased = rebase_path(path, root);
                    &rebased
                }
            } else {
                path
            };
            #[cfg(not(windows))]
            let effective_path = path;
            if matched_scan_root.is_some() && self.coverage.allows(effective_path) {
                self.change(
                    effective_path,
                    id,
                    subtree,
                    rearm || above_watch && !below_watch,
                    uncertain,
                );
                true
            } else if above_watch {
                let mut sent = false;
                for root in scan_roots {
                    if path_starts_with(root, path) && self.coverage.allows(root) {
                        self.change(root, id, true, true, uncertain);
                        sent = true;
                    }
                }
                sent
            } else {
                false
            }
        }

        pub(super) fn change(
            &self,
            path: &Path,
            id: u64,
            subtree: bool,
            rearm: bool,
            uncertain: bool,
        ) {
            self.send(Event::Change(Change {
                id,
                path: path.into(),
                subtree,
                rearm,
                uncertain,
            }));
        }

        pub(super) fn send(&self, event: Event) {
            if let Err(TrySendError::Full(_)) = self.sender.try_send(event) {
                self.lost.store(true, Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    mod engine_tests {
        use super::*;

        #[test]
        fn existing_directory_falls_back_to_volume_root() {
            #[cfg(windows)]
            {
                assert_eq!(
                    fallback_volume_root(Path::new(r"D:\definitely\missing\dir")),
                    PathBuf::from(r"D:\")
                );
                assert_eq!(
                    existing_directory(Path::new(r"C:\definitely_missing_lumen_root\sub")),
                    PathBuf::from(r"C:\")
                );
            }
            #[cfg(not(windows))]
            {
                assert_eq!(
                    existing_directory(Path::new("/definitely_missing_lumen_root/sub")),
                    PathBuf::from("/")
                );
            }
        }

        #[cfg(windows)]
        #[test]
        fn windows_sink_matches_case_insensitive_drive_and_root() {
            let tmp =
                std::env::temp_dir().join(format!("lumen-win-sink-ci-{}", std::process::id()));
            let _ = fs::remove_dir_all(&tmp);
            fs::create_dir_all(&tmp).unwrap();
            let db = absolute(&tmp.join("index.sqlite")).unwrap();
            let root = PathBuf::from(r"c:\LumenCaseTest\Docs");
            let coverage = Arc::new(
                Coverage::new(
                    db,
                    &Scope {
                        roots: vec![root.clone()],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            let (sink, receiver) = Sink::new(&coverage, vec![root], true);
            assert!(sink.native_change(
                Path::new(r"C:\lumencasetest\docs\Sub\File.txt"),
                42,
                true,
                false,
                false,
            ));
            let ev = receiver.try_recv().unwrap();
            match ev {
                Event::Change(change) => {
                    assert!(change.path.starts_with(&coverage.scope.roots[0]));
                    assert_eq!(change.id, 42);
                    assert!(change.subtree);
                    assert!(!change.rearm);
                }
                _ => panic!("expected change event"),
            }
            let _ = fs::remove_dir_all(&tmp);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    pub(super) use super::engine::Sink;

    #[cfg(test)]
    mod tests {
        use super::super::engine::*;
        use super::super::resume;
        use crate::index::Coverage;
        use crate::{Scope, WatchEvent, absolute, open_write};
        use rusqlite::Connection;
        use std::{
            cell::RefCell,
            collections::BTreeMap,
            ffi::{CStr, OsStr},
            fs,
            os::unix::ffi::OsStrExt,
            path::{Path, PathBuf},
            sync::Arc,
            time::{Duration, Instant},
        };

        struct TestDirectory(PathBuf);

        impl TestDirectory {
            fn new() -> Self {
                let mut template = *b"/tmp/lumen-access-XXXXXX\0";
                let path = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
                assert!(!path.is_null());
                Self(
                    fs::canonicalize(PathBuf::from(OsStr::from_bytes(
                        unsafe { CStr::from_ptr(path) }.to_bytes(),
                    )))
                    .unwrap(),
                )
            }
        }

        impl Drop for TestDirectory {
            fn drop(&mut self) {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(
                    self.0.join("root/private"),
                    fs::Permissions::from_mode(0o700),
                );
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn cached_resume_rechecks_access_without_filesystem_events() {
            use std::os::unix::fs::PermissionsExt;
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let private = root.join("private");
            fs::create_dir_all(&private).unwrap();
            fs::write(private.join("secret.txt"), "private cached document").unwrap();
            let db = absolute(&dir.0.join("index.sqlite")).unwrap();
            let (mut conn, _lease) = open_write(&db, true).unwrap();
            let coverage = Arc::new(
                Coverage::new(
                    db,
                    &Scope {
                        roots: vec![root],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            resume::install_invalidation(&conn).unwrap();
            let policy = || MaintenancePolicy {
                periodic: Duration::from_secs(60),
                recovery_cooldown: Duration::from_millis(80),
                persistent: true,
                guarded_cache: true,
            };
            let start = |sink: &Arc<Sink>, replay: Option<(&resume::Journal, u64)>| {
                if let Some((_, cursor)) = replay {
                    sink.send(Event::Checkpoint {
                        id: cursor,
                        history_done: true,
                    });
                }
                Ok(())
            };
            let ready = |event| {
                assert!(matches!(event, WatchEvent::Ready));
                anyhow::bail!("ready")
            };
            maintain(&mut conn, coverage.clone(), policy(), None, start, ready).unwrap_err();
            assert_eq!(
                crate::search(&conn, "secret", crate::Mode::Name, 20, None)
                    .unwrap()
                    .len(),
                1
            );
            assert!(
                resume::Journal::open(&coverage, &configured_watches(&coverage))
                    .unwrap()
                    .load(&conn, &coverage.scope)
                    .unwrap()
                    .is_some()
            );
            fs::set_permissions(&private, fs::Permissions::from_mode(0o0)).unwrap();
            maintain(&mut conn, coverage, policy(), None, start, ready).unwrap_err();
            assert!(
                crate::search(&conn, "secret", crate::Mode::Name, 20, None)
                    .unwrap()
                    .is_empty()
            );
        }

        #[test]
        fn unreadable_live_entries_schedule_recovery() {
            use std::os::unix::fs::PermissionsExt;
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let private = root.join("private");
            fs::create_dir_all(&private).unwrap();
            fs::write(private.join("secret.txt"), "retained entry").unwrap();
            let db = absolute(&dir.0.join("index.sqlite")).unwrap();
            let (mut conn, _lease) = open_write(&db, true).unwrap();
            let coverage = Arc::new(
                Coverage::new(
                    db.clone(),
                    &Scope {
                        roots: vec![root],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            let sink = RefCell::<Option<Arc<Sink>>>::new(None);
            let periodic = Duration::from_secs(5);
            let started = Instant::now();
            let mut updates = 0;
            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic,
                    // Leave time for Updated to restore access before recovery.
                    recovery_cooldown: MIN_UPDATE_INTERVAL * 2,
                    persistent: false,
                    guarded_cache: false,
                },
                None,
                |s, _| {
                    *sink.borrow_mut() = Some(s.clone());
                    Ok(())
                },
                |event| {
                    match event {
                        WatchEvent::Ready => {
                            fs::set_permissions(&private, fs::Permissions::from_mode(0o0))?;
                            sink.borrow()
                                .as_ref()
                                .unwrap()
                                .change(&private, 0, true, false, false);
                        }
                        WatchEvent::Updated => {
                            updates += 1;
                            let reader = crate::open_read(&db)?;
                            let hits =
                                crate::search(&reader, "secret", crate::Mode::Name, 20, None)?;
                            if updates == 1 {
                                assert!(hits.is_empty());
                                fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
                            } else {
                                assert_eq!(hits.len(), 1);
                                assert!(
                                    started.elapsed() < periodic,
                                    "unreadable entries did not accelerate recovery"
                                );
                                anyhow::bail!("recovered");
                            }
                        }
                        WatchEvent::Cached => unreachable!(),
                    }
                    Ok(())
                },
            );
            assert_eq!(result.unwrap_err().root_cause().to_string(), "recovered");
            assert_eq!(updates, 2);
        }

        #[test]
        fn incremental_targets_and_missed_event_recovery() {
            check_recovery(true);
        }

        #[test]
        fn periodic_reconciliation_catches_silent_loss() {
            check_recovery(false);
        }

        fn check_recovery(report_loss: bool) {
            let mut template = *b"/tmp/lumen-recovery-XXXXXX\0";
            // The two recovery cases run in the same process and may start
            // in the same clock tick. Allocate the directory atomically.
            let path = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
            assert!(
                !path.is_null(),
                "mkdtemp: {}",
                std::io::Error::last_os_error()
            );
            let dir = PathBuf::from(OsStr::from_bytes(
                unsafe { CStr::from_ptr(path) }.to_bytes(),
            ));
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(dir.clone());
            let root = dir.join("root");
            fs::create_dir(&root).unwrap();
            let db = absolute(&dir.join("test.sqlite")).unwrap();
            let (mut conn, _lease) = open_write(&db, true).unwrap();
            let coverage = Arc::new(
                Coverage::new(
                    db.clone(),
                    &Scope {
                        roots: vec![root.clone()],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            let target = absolute(&root.join("delivered.txt")).unwrap();
            let missed = absolute(&root.join("missed.txt")).unwrap();
            let sink = RefCell::<Option<Arc<Sink>>>::new(None);
            let periodic = Duration::from_millis(if report_loss { 2500 } else { 500 });
            let policy = MaintenancePolicy {
                periodic,
                recovery_cooldown: Duration::from_millis(80),
                persistent: false,
                guarded_cache: false,
            };
            let mut updates = 0;
            let started = Instant::now();
            let result = maintain(
                &mut conn,
                coverage,
                policy,
                None,
                |s, _| {
                    *sink.borrow_mut() = Some(s.clone());
                    Ok(())
                },
                |event| {
                    let sink = sink.borrow();
                    let sink = sink.as_ref().unwrap();
                    match event {
                        WatchEvent::Cached => {
                            unreachable!("synthetic watcher has no startup client")
                        }
                        WatchEvent::Ready => {
                            fs::write(&target, "this notification is delivered")?;
                            fs::write(&missed, "there is no notification for this path")?;
                            sink.change(&target, 0, false, false, false);
                        }
                        WatchEvent::Updated => {
                            updates += 1;
                            let db = crate::open_read(&db)?;
                            let names = |s| crate::search(&db, s, crate::Mode::Name, 20, None);
                            assert_eq!(names("delivered")?.len(), 1);
                            if updates == 1 {
                                assert!(
                                    names("missed")?.is_empty(),
                                    "file events changed an unaffected path"
                                );
                                if report_loss {
                                    sink.lost();
                                }
                            } else {
                                assert_eq!(names("missed")?.len(), 1);
                                if report_loss {
                                    assert!(
                                        started.elapsed() < periodic,
                                        "lost-event notice did not accelerate reconciliation"
                                    );
                                }
                                anyhow::bail!("test complete");
                            }
                        }
                    }
                    Ok(())
                },
            );
            assert_eq!(
                result.unwrap_err().root_cause().to_string(),
                "test complete"
            );
            assert_eq!(updates, 2);
        }

        fn make_change(path: PathBuf, subtree: bool) -> Change {
            Change {
                id: 0,
                path,
                subtree,
                rearm: false,
                uncertain: false,
            }
        }

        #[test]
        fn burst_coalescer_passes_normal_edits_and_holds_over_threshold() {
            let mut coalescer = BurstCoalescer::new();
            let t0 = Instant::now();

            // Exactly 64 events in 1s must pass through without burst holdback.
            let mut normal_batch: Vec<Change> = (0..BURST_THRESHOLD)
                .map(|i| make_change(PathBuf::from(format!("/tmp/normal/f{i}.txt")), false))
                .collect();
            let mut targets = BTreeMap::new();
            coalescer.ingest_batch(&mut normal_batch, t0, &mut targets);
            assert_eq!(targets.len(), BURST_THRESHOLD);
            assert!(!coalescer.has_pending());
            assert!(coalescer.next_deadline().is_none());

            // 65+ events under one parent trigger burst holdback while sibling passes immediately.
            let mut storm_batch: Vec<Change> = (0..80)
                .map(|i| {
                    // Duplicate paths and mixed subtree flags should coalesce cleanly.
                    let idx = i % 20;
                    make_change(PathBuf::from(format!("/tmp/storm/f{idx}.txt")), i == 5)
                })
                .collect();
            storm_batch.push(make_change(PathBuf::from("/tmp/sibling/ok.txt"), false));

            let mut immediate = BTreeMap::new();
            coalescer.ingest_batch(&mut storm_batch, t0, &mut immediate);
            assert_eq!(
                immediate.keys().collect::<Vec<_>>(),
                vec![&PathBuf::from("/tmp/sibling/ok.txt")]
            );
            assert!(coalescer.has_pending());
            assert_eq!(coalescer.next_deadline(), Some(t0 + BURST_QUIET));

            // Still held just before quiet deadline.
            let mut before_quiet = BTreeMap::new();
            coalescer.flush_due(
                t0 + BURST_QUIET - Duration::from_millis(1),
                &mut before_quiet,
            );
            assert!(before_quiet.is_empty());
            assert!(coalescer.has_pending());

            // Flushes all 20 coalesced unique targets at quiet deadline, preserving subtree=true.
            let mut flushed = BTreeMap::new();
            coalescer.flush_due(t0 + BURST_QUIET, &mut flushed);
            assert_eq!(flushed.len(), 20);
            assert_eq!(flushed.get(Path::new("/tmp/storm/f5.txt")), Some(&true));
            assert!(!coalescer.has_pending());
            assert!(coalescer.next_deadline().is_none());
        }

        #[test]
        fn burst_coalescer_flushes_at_max_hold_during_sustained_storm() {
            let mut coalescer = BurstCoalescer::new();
            let t0 = Instant::now();
            let mut targets = BTreeMap::new();

            // Initial burst (> 64 events) starts at t0.
            let mut initial: Vec<Change> = (0..70)
                .map(|i| make_change(PathBuf::from(format!("/tmp/build/obj_{i}.o")), false))
                .collect();
            coalescer.ingest_batch(&mut initial, t0, &mut targets);
            assert!(targets.is_empty());
            assert_eq!(coalescer.next_deadline(), Some(t0 + BURST_QUIET));

            // Keep sending events every 2s up to 9s so quiet deadline keeps shifting past 10s,
            // forcing BURST_MAX_HOLD (10s) to bound total holdback.
            for sec in [2_u64, 4, 6, 8, 9] {
                let now = t0 + Duration::from_secs(sec);
                coalescer.flush_due(now, &mut targets);
                assert!(targets.is_empty(), "flushed prematurely at {sec}s");
                let mut tick = vec![make_change(
                    PathBuf::from(format!("/tmp/build/tick_{sec}.o")),
                    false,
                )];
                coalescer.ingest_batch(&mut tick, now, &mut targets);
                assert!(targets.is_empty());
            }
            assert_eq!(coalescer.next_deadline(), Some(t0 + BURST_MAX_HOLD));

            // Just before 10s: still held.
            coalescer.flush_due(t0 + BURST_MAX_HOLD - Duration::from_millis(1), &mut targets);
            assert!(targets.is_empty());

            // At 10s: max-hold forces flush.
            coalescer.flush_due(t0 + BURST_MAX_HOLD, &mut targets);
            assert_eq!(targets.len(), 75);
            assert!(!coalescer.has_pending());
        }

        #[test]
        fn burst_coalescer_bounds_parents_and_evicts_oldest_without_losing_events() {
            let mut coalescer = BurstCoalescer::new();
            let t0 = Instant::now();
            let mut targets = BTreeMap::new();

            // One bursting parent plus 300 distinct non-bursting parents.
            let mut burst: Vec<Change> = (0..70)
                .map(|i| make_change(PathBuf::from(format!("/tmp/hot/item_{i}")), false))
                .collect();
            coalescer.ingest_batch(&mut burst, t0, &mut targets);
            assert!(targets.is_empty());

            for p in 0..300 {
                let mut one = vec![make_change(PathBuf::from(format!("/tmp/dir_{p}/a")), false)];
                coalescer.ingest_batch(&mut one, t0, &mut targets);
            }
            assert_eq!(targets.len(), 300);
            assert!(coalescer.parents.len() <= MAX_BURST_PARENTS);
            assert!(coalescer.has_pending());

            // Now fill with 260 distinct bursting parents: map stays <= 256 and evicted
            // bursting parents flush their pending paths instead of dropping them.
            targets.clear();
            for p in 0..260 {
                let mut batch: Vec<Change> = (0..65)
                    .map(|i| make_change(PathBuf::from(format!("/tmp/storm_{p}/f_{i}")), false))
                    .collect();
                coalescer.ingest_batch(&mut batch, t0, &mut targets);
            }
            assert_eq!(coalescer.parents.len(), MAX_BURST_PARENTS);
            assert!(!targets.is_empty());
            // Flush the remaining 256 bursting parents; total flushed paths across eviction + flush must be exact.
            coalescer.flush_due(t0 + BURST_QUIET, &mut targets);
            assert_eq!(targets.len(), 70 + 260 * 65);
        }

        #[test]
        fn maintain_holds_burst_and_checkpoint_while_flushing_sibling_immediately() {
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let burst_dir = root.join("burst");
            let sibling_dir = root.join("sibling");
            fs::create_dir_all(&burst_dir).unwrap();
            fs::create_dir_all(&sibling_dir).unwrap();

            let db = absolute(&dir.0.join("index.sqlite")).unwrap();
            let (mut conn, _lease) = open_write(&db, true).unwrap();
            let coverage = Arc::new(
                Coverage::new(
                    db.clone(),
                    &Scope {
                        roots: vec![root],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            resume::install_invalidation(&conn).unwrap();

            let saved_checkpoint = |conn: &Connection| -> Option<u64> {
                use rusqlite::OptionalExtension;
                let raw: Option<String> = conn
                    .query_row(
                        "SELECT value FROM info WHERE key='watch_checkpoint_v1'",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .unwrap();
                raw.and_then(|s| {
                    serde_json::from_str::<(serde_json::Value, serde_json::Value, u64)>(&s)
                        .ok()
                        .map(|(_, _, id)| id)
                })
            };

            let sink = RefCell::<Option<Arc<Sink>>>::new(None);
            let mut updates = 0;
            let mut initial_cursor = 0;
            let mut ready_at = Instant::now();
            let sibling_file = absolute(&sibling_dir.join("normal_edit.txt")).unwrap();
            let burst_files: Vec<PathBuf> = (0..80)
                .map(|i| absolute(&burst_dir.join(format!("storm_{i:03}.txt"))).unwrap())
                .collect();

            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(60),
                    recovery_cooldown: Duration::from_secs(30),
                    persistent: true,
                    guarded_cache: false,
                },
                None,
                |s, replay| {
                    *sink.borrow_mut() = Some(s.clone());
                    if let Some((_, cursor)) = replay {
                        s.send(Event::Checkpoint {
                            id: cursor,
                            history_done: true,
                        });
                    }
                    Ok(())
                },
                |event| {
                    match event {
                        WatchEvent::Cached => unreachable!(),
                        WatchEvent::Ready => {
                            let reader = crate::open_read(&db)?;
                            initial_cursor =
                                saved_checkpoint(&reader).expect("initial watch checkpoint");
                            fs::write(&sibling_file, "immediate edit")?;
                            for path in &burst_files {
                                fs::write(path, "storm")?;
                            }
                            let sink = sink.borrow();
                            let sink = sink.as_ref().unwrap();
                            sink.change(&sibling_file, initial_cursor + 1, false, false, false);
                            for (i, path) in burst_files.iter().enumerate() {
                                sink.change(
                                    path,
                                    initial_cursor + 2 + i as u64,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            sink.checkpoint(initial_cursor + 100, false);
                            ready_at = Instant::now();
                        }
                        WatchEvent::Updated => {
                            updates += 1;
                            let reader = crate::open_read(&db)?;
                            if updates == 1 {
                                assert!(
                                    ready_at.elapsed() < BURST_QUIET,
                                    "sibling edit was delayed by burst coalescer: {:?}",
                                    ready_at.elapsed()
                                );
                                assert_eq!(
                                    crate::search(
                                        &reader,
                                        "normal_edit",
                                        crate::Mode::Name,
                                        20,
                                        None
                                    )?
                                    .len(),
                                    1
                                );
                                assert!(
                                    crate::search(&reader, "storm_", crate::Mode::Name, 100, None)?
                                        .is_empty(),
                                    "burst files flushed prematurely"
                                );
                                assert_eq!(
                                    saved_checkpoint(&reader),
                                    Some(initial_cursor),
                                    "checkpoint advanced while BurstCoalescer held unflushed events"
                                );
                            } else {
                                assert!(
                                    ready_at.elapsed()
                                        >= BURST_QUIET.saturating_sub(Duration::from_millis(100)),
                                    "burst flushed before quiet deadline: {:?}",
                                    ready_at.elapsed()
                                );
                                assert_eq!(
                                    crate::search(&reader, "storm_", crate::Mode::Name, 100, None)?
                                        .len(),
                                    80
                                );
                                assert_eq!(
                                    saved_checkpoint(&reader),
                                    Some(initial_cursor + 100),
                                    "checkpoint did not advance after burst flush"
                                );
                                anyhow::bail!("burst test complete");
                            }
                        }
                    }
                    Ok(())
                },
            );
            assert_eq!(
                result.unwrap_err().root_cause().to_string(),
                "burst test complete"
            );
            assert_eq!(updates, 2);
        }

        #[test]
        fn rearm_bypasses_burst_and_clears_buffers_on_full_reconcile() {
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let burst_dir = root.join("burst");
            fs::create_dir_all(&burst_dir).unwrap();

            let db = absolute(&dir.0.join("index.sqlite")).unwrap();
            let (mut conn, _lease) = open_write(&db, true).unwrap();
            let coverage = Arc::new(
                Coverage::new(
                    db.clone(),
                    &Scope {
                        roots: vec![root.clone()],
                        ..Scope::default()
                    },
                )
                .unwrap(),
            );
            let sink = RefCell::<Option<Arc<Sink>>>::new(None);
            let mut ready_at = Instant::now();
            let burst_files: Vec<PathBuf> = (0..70)
                .map(|i| absolute(&burst_dir.join(format!("storm_{i:03}.txt"))).unwrap())
                .collect();
            let rearm_file = absolute(&root.join("rearm_added.txt")).unwrap();

            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(60),
                    recovery_cooldown: Duration::from_secs(30),
                    persistent: false,
                    guarded_cache: false,
                },
                None,
                |s, _| {
                    *sink.borrow_mut() = Some(s.clone());
                    Ok(())
                },
                |event| {
                    match event {
                        WatchEvent::Cached => unreachable!(),
                        WatchEvent::Ready => {
                            for path in &burst_files {
                                fs::write(path, "storm")?;
                            }
                            fs::write(&rearm_file, "rearm")?;
                            let sink = sink.borrow();
                            let sink = sink.as_ref().unwrap();
                            for path in &burst_files {
                                sink.change(path, 0, false, false, false);
                            }
                            // Rearm under the same parent must never be delayed by burst holdback.
                            sink.change(&burst_dir, 0, true, true, false);
                            ready_at = Instant::now();
                        }
                        WatchEvent::Updated => {
                            assert!(
                                ready_at.elapsed() < BURST_QUIET,
                                "rearm was delayed by burst holdback: {:?}",
                                ready_at.elapsed()
                            );
                            let reader = crate::open_read(&db)?;
                            assert_eq!(
                                crate::search(&reader, "rearm_added", crate::Mode::Name, 20, None)?
                                    .len(),
                                1
                            );
                            assert_eq!(
                                crate::search(&reader, "storm_", crate::Mode::Name, 100, None)?
                                    .len(),
                                70
                            );
                            anyhow::bail!("rearm complete");
                        }
                    }
                    Ok(())
                },
            );
            assert_eq!(
                result.unwrap_err().root_cause().to_string(),
                "rearm complete"
            );
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub use engine::watch_with_launch_progress;
